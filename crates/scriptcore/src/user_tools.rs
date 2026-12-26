//! The user tool manager and the tool switches of `ScriptCore.UserToolUtils`.
//!
//! See `docs/scriptcore/UserToolUtils.md` and `docs/scriptcore/UserToolCommands.md`.

pub(crate) mod events;
pub(crate) mod funds;
pub(crate) mod input;
use crate::saved_native_reader::tool_edit;
pub(crate) use crate::saved_native_reader::tool_edit::{submit_finish, submit_roof};
use oh_dbpf::Tgi;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

pub(super) const GENERIC: &str = "UserToolUtils_UserToolGenericImpl";

/// The manager owns the current host tool. The world owns its play mode.
static MANAGER: Mutex<Option<Manager>> = Mutex::new(None);

type CloseTool = extern "system" fn();

#[derive(Default)]
struct Manager {
    close_current: Option<CloseTool>,
    prices: PriceScales,
    active: Option<input::Tool>,
    settings: input::Settings,
    previewing: bool,
}

#[derive(Clone, Copy)]
pub(super) struct PriceScales {
    pub(super) build: f32,
    pub(super) buy: f32,
    pub(super) electronics: f32,
}

impl Default for PriceScales {
    fn default() -> Self {
        Self {
            build: 1.,
            buy: 1.,
            electronics: 1.,
        }
    }
}

pub(super) fn price_scales() -> Option<PriceScales> {
    MANAGER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|manager| manager.prices)
}

#[derive(Clone, Copy)]
pub(crate) enum PriceScale {
    Build,
    Buy,
    Electronics,
}

impl PriceScale {
    fn field(self, prices: &mut PriceScales) -> &mut f32 {
        match self {
            Self::Build => &mut prices.build,
            Self::Buy => &mut prices.buy,
            Self::Electronics => &mut prices.electronics,
        }
    }

    pub(crate) fn get(self) -> f32 {
        *self.field(&mut price_scales().unwrap_or_default())
    }

    pub(crate) fn set(self, value: f32) {
        if let Some(manager) = MANAGER.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            *self.field(&mut manager.prices) = value;
        }
    }
}

/// Global view mode read by the lot renderer.
static VIEW_MODE: AtomicU32 = AtomicU32::new(400);

/// Replacing the manager leaves the world's mode and tool selection intact.
pub(crate) fn init_manager() {
    replace_manager(Some(Manager::default()));
}

pub(crate) fn shutdown_manager() {
    replace_manager(None);
}

fn replace_manager(next: Option<Manager>) {
    let previous = {
        let mut manager = MANAGER.lock().unwrap_or_else(|error| error.into_inner());
        std::mem::replace(&mut *manager, next)
    };
    if let Some(manager) = previous {
        if let Some(tool) = manager.active {
            tool.close(false);
        }
        tool_edit::flush(false);
        if let Some(close) = manager.close_current {
            close();
        }
    }
}

pub(crate) fn running() -> bool {
    MANAGER.lock().is_ok_and(|manager| manager.is_some())
}

pub(crate) fn has_tool() -> bool {
    input::current_id().is_some()
}

pub(crate) fn has_hand() -> bool {
    input::current_id() == Some(4)
}

pub(crate) fn replace_undoable(old: u64, new: u64) {
    if !running() || old == new || old == 0 || new == 0 {
        return;
    }
    input::replace(old, new);
    tool_edit::replace(old, new);
}

pub(crate) fn active_lot_changed() {
    if !running() {
        return;
    }
    if input::current_id().is_some_and(|id| !matches!(id, 28 | 29)) {
        close(true);
    }
    preview(false);
    events::notify(4, 0, 0);
}

fn preview(enabled: bool) -> bool {
    let Ok(mut holder) = MANAGER.lock() else {
        return false;
    };
    let Some(manager) = holder.as_mut() else {
        return false;
    };
    let changed = enabled != manager.previewing;
    manager.previewing = enabled;
    changed
}

pub(crate) fn flush() {
    if running() {
        tool_edit::flush(false);
    }
}

/// Claims the manager's active slot for a host tool. The host keeps the
/// callback alive until close, replacement or shutdown.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_user_tool_open_v1(close: Option<CloseTool>) -> i32 {
    let mut manager = MANAGER.lock().unwrap_or_else(|error| error.into_inner());
    let (Some(manager), Some(close)) = (manager.as_mut(), close) else {
        return 0;
    };
    if manager.close_current.is_some() || manager.active.is_some() {
        return 0;
    }
    manager.close_current = Some(close);
    1
}

/// Clear the active tool before notifying it. Closing can reenter the manager.
pub(crate) fn on_close() {
    close(true);
}

fn close(cancelled: bool) {
    let (current, active) = {
        let mut lock = MANAGER.lock().unwrap_or_else(|error| error.into_inner());
        let Some(manager) = lock.as_mut() else {
            return;
        };
        manager.settings.cancel_repeat();
        (manager.close_current.take(), manager.active.take())
    };
    if let Some(tool) = active {
        tool.close(cancelled);
    }
    if let Some(close) = current {
        close();
    }
}

pub(crate) fn generic_with_product(
    operation: u32,
    instance: u64,
    group: u32,
    type_id: u32,
    preset: u32,
) {
    if !running() {
        return;
    }
    match operation {
        100 | 101 => {
            if !input::busy() {
                tool_edit::change_history(operation == 101);
            }
        }
        102 => tool_edit::flush(true),
        103 => {
            if let Some(lot) = tool_edit::lot() {
                if preview(true) && !tool_edit::realize(lot) {
                    preview(false);
                }
            }
        }
        104 => {
            preview(false);
        }
        502 => tool_edit::report(),
        0..=31 | 50 | 51 => {
            input::product(
                operation,
                Tgi {
                    instance,
                    group,
                    type_id,
                },
                preset,
            );
        }
        _ => generic(operation),
    }
}

/// Play mode, world tool and view mode are independent switches. Only the
/// operation number is used for these branches of UserToolGenericImpl.
pub(crate) fn generic(operation: u32) {
    if MANAGER
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .is_none()
    {
        return;
    }
    match tool_switch(operation) {
        Some(Switch::Mode(mode)) => {
            let previous = tool_edit::play_mode();
            crate::saved_native_reader::set_play_mode(mode);
            if tool_edit::play_mode().is_some_and(|now| now != mode) {
                trace_refusal(operation);
            }
            if previous.is_some_and(|old| old.editor() != mode.editor())
                && tool_edit::play_mode() == Some(mode)
            {
                preview(false);
                if !mode.editor() {
                    close(false);
                }
                tool_edit::flush(false);
                if mode.editor() {
                    events::notify(4, 0, 0);
                }
            }
        }
        Some(Switch::Tool(tool)) => crate::saved_native_reader::set_world_tool(tool),
        Some(Switch::View(mode)) => {
            if crate::saved_native_reader::world_mounted() {
                VIEW_MODE.store(mode, Ordering::Release);
            }
        }
        Some(Switch::EditorLight) | Some(Switch::DisplacedObjects) => {}
        None => {
            trace_refusal(operation);
            crate::saved_native_reader::record_unimplemented(GENERIC);
        }
    }
}

/// The names that the scripts give the tools.
fn tool_name(tool: u32) -> &'static str {
    match tool {
        0 => "Wall",
        1 => "Wallpaper",
        2 => "FloorPattern",
        3 => "DeckFoundation",
        4 => "Object",
        6 => "Roof",
        7 => "RoofPattern",
        8 => "Fence",
        9 => "Household",
        11 => "ObjDesignMode",
        12 => "Sledgehammer",
        13 => "LevelRect",
        14 => "FlattenLot",
        15 => "SculptBrush",
        16 => "ModularStairs",
        17 => "ModularRailings",
        18 => "PaintBrush",
        19 => "Fireplace",
        20 => "Column",
        21 => "AutoRoof",
        22 => "EyeDropper",
        23 => "WaterBrush",
        24 => "BuildBuyDebugTool",
        25 => "WallDrag",
        26 => "Basement",
        27 => "RoofPitch",
        28 => "WorldObject",
        29 => "WorldLotOps",
        30 => "HalfWall",
        31 => "CurvedPool",
        50 => "Sell",
        51 => "Collections",
        _ => "Unknown",
    }
}

fn idle_line(tool: u32, reason: &anyhow::Error) -> String {
    format!(
        "BUILD_FAIL tool={tool} name={} reason={reason:#}",
        tool_name(tool)
    )
}

/// Names a tool that did nothing on a press, or that could not be taken. The
/// scripts hear nothing of it.
fn trace_idle(tool: u32, reason: &anyhow::Error) {
    if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
        eprintln!("{}", idle_line(tool, reason));
    }
    #[cfg(test)]
    IDLE.with_borrow_mut(|lines| lines.push(idle_line(tool, reason)));
}

#[cfg(test)]
thread_local! {
    /// The lines of [`trace_idle`] on this thread.
    pub(crate) static IDLE: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn refusal_line(operation: u32) -> String {
    format!("USER_TOOL_REFUSED entry={GENERIC} operation={operation}")
}

/// Names the refused operation, which the counted entry point does not show.
fn trace_refusal(operation: u32) {
    if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
        eprintln!("{}", refusal_line(operation));
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum PlayMode {
    #[default]
    Live,
    Build,
    Buy,
    AddSim,
    Blueprint,
}

impl PlayMode {
    pub(crate) fn editor(self) -> bool {
        matches!(self, Self::Build | Self::Buy | Self::Blueprint)
    }

    /// An unchanged mode sends no messages. Live and AddSim differ only
    /// in the view notification. Refuse changes that need editor or scene
    /// handlers before committing any part of the transition.
    pub(super) fn select(&mut self, next: Self, has_view: bool) -> bool {
        if *self == next {
            return true;
        }
        if has_view || self.editor() || next.editor() {
            return false;
        }
        *self = next;
        true
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Switch {
    Mode(PlayMode),
    Tool(u32),
    View(u32),
    /// The light of the editor modes: 500 follows the clock, 501 swaps day
    /// and night. The live window always draws noon, so nothing reads it yet.
    EditorLight,
    /// Objects that lose their place to a structure edit: 600 keeps them, 601
    /// may delete them. Edits here never displace an object, so nothing reads
    /// it yet.
    DisplacedObjects,
}

fn tool_switch(operation: u32) -> Option<Switch> {
    match operation {
        200 => Some(Switch::Mode(PlayMode::Live)),
        201 => Some(Switch::Mode(PlayMode::Build)),
        202 => Some(Switch::Mode(PlayMode::Buy)),
        203 => Some(Switch::Mode(PlayMode::AddSim)),
        204 => Some(Switch::Mode(PlayMode::Blueprint)),
        300..=302 => Some(Switch::Tool(operation)),
        400 | 401 => Some(Switch::View(operation)),
        500 | 501 => Some(Switch::EditorLight),
        600 | 601 => Some(Switch::DisplacedObjects),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_native_reader::{can_post_load, SavedNativeReader, TEST_WORLD};

    #[test]
    fn price_changes_are_local_to_one_manager() {
        use PriceScale::*;
        let _guard = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
        shutdown_manager();
        Build.set(8.);
        assert_eq!(Build.get(), 1.);
        init_manager();
        Build.set(-1.5);
        Buy.set(0.25);
        Electronics.set(0.);
        assert_eq!(
            [Build.get(), Buy.get(), Electronics.get()],
            [-1.5, 0.25, 0.]
        );
        on_close();
        assert_eq!(Buy.get(), 0.25);
        init_manager();
        assert_eq!([Build.get(), Buy.get(), Electronics.get()], [1.; 3]);
        shutdown_manager();
        assert!(price_scales().is_none());
    }

    #[test]
    fn live_mode_is_already_active_after_the_tool_and_view_switches() -> anyhow::Result<()> {
        let _guard = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
        shutdown_manager();
        let mounted = SavedNativeReader::mount(
            oh_world::native_objects::NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        generic(201);
        assert!(can_post_load(mounted.handle()));
        init_manager();
        generic(300);
        generic(400);
        generic(200);
        generic(200);
        assert!(can_post_load(mounted.handle()));
        generic(201);
        shutdown_manager();
        assert!(!can_post_load(mounted.handle()));
        Ok(())
    }

    #[test]
    fn on_close_releases_only_the_current_tool_and_keeps_the_manager() {
        let _guard = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
        static CLOSES: AtomicU32 = AtomicU32::new(0);
        extern "system" fn close() {
            CLOSES.fetch_add(1, Ordering::Relaxed);
            on_close();
        }
        shutdown_manager();
        on_close();
        assert_eq!(oh_user_tool_open_v1(Some(close)), 0);
        init_manager();
        on_close();
        assert_eq!(oh_user_tool_open_v1(Some(close)), 1);
        assert_eq!(oh_user_tool_open_v1(Some(close)), 0);
        assert_eq!(CLOSES.load(Ordering::Relaxed), 0);
        on_close();
        on_close();
        assert_eq!(CLOSES.load(Ordering::Relaxed), 1);
        assert_eq!(oh_user_tool_open_v1(Some(close)), 1);
        shutdown_manager();
        assert_eq!(CLOSES.load(Ordering::Relaxed), 2);
        assert_eq!(oh_user_tool_open_v1(Some(close)), 0);
    }

    #[test]
    fn switches_keep_play_mode_separate_from_tool_and_view() {
        use PlayMode::*;
        assert_eq!(PlayMode::default(), Live);
        for (operation, mode) in [
            (200, Live),
            (201, Build),
            (202, Buy),
            (203, AddSim),
            (204, Blueprint),
        ] {
            assert_eq!(tool_switch(operation), Some(Switch::Mode(mode)));
            let mut current = mode;
            assert!(current.select(mode, true));
            assert_eq!(current, mode);
        }
        assert_eq!(tool_switch(199), None);
        assert_eq!(tool_switch(205), None);
        assert_eq!(tool_switch(300), Some(Switch::Tool(300)));
        assert_eq!(tool_switch(302), Some(Switch::Tool(302)));
        assert_eq!(tool_switch(303), None);
        assert_eq!(tool_switch(401), Some(Switch::View(401)));
        assert_eq!(tool_switch(402), None);
        assert_eq!(tool_switch(100), None);
    }

    #[test]
    fn entering_an_editor_mode_sends_only_known_world_switches() -> anyhow::Result<()> {
        let _guard = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
        shutdown_manager();
        let mounted = SavedNativeReader::mount(
            oh_world::native_objects::NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        init_manager();
        for operation in [500, 501, 600, 601] {
            generic_with_product(operation, 0, 0, 0, 0);
            assert!(can_post_load(mounted.handle()), "{operation}");
        }
        generic_with_product(602, 0, 0, 0, 0);
        assert!(!can_post_load(mounted.handle()));
        assert_eq!(
            refusal_line(602),
            "USER_TOOL_REFUSED entry=UserToolUtils_UserToolGenericImpl operation=602"
        );
        shutdown_manager();
        Ok(())
    }

    #[test]
    fn mode_changes_require_all_their_receivers() {
        use PlayMode::*;
        let mut mode = Live;
        assert!(!mode.select(AddSim, true));
        assert_eq!(mode, Live);
        assert!(mode.select(AddSim, false));
        assert_eq!(mode, AddSim);
        for editor in [Build, Buy, Blueprint] {
            assert!(!mode.select(editor, false));
            assert_eq!(mode, AddSim);
            let mut active = editor;
            assert!(!active.select(Live, false));
            assert_eq!(active, editor);
        }
        assert!(mode.select(Live, false));
        assert_eq!(mode, Live);
    }
}
