//! Select the native tool and dispatch input captured by the managed viewport.
//! Copy the selection under MANAGER, then perform external work unlocked.
//! Callbacks may replace a tool, including by a tool with identical keys.

mod cursor;
mod pointer;

use super::{events, running, tool_edit, MANAGER};
use crate::catalog_products::lists;
use crate::saved_native_reader::lot_state::hand;
use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(test)]
pub(crate) use pointer::hold;
pub(crate) use pointer::{mouse, preview_target};

pub(crate) const EMPTY: Tgi = Tgi {
    type_id: 0,
    instance: 0,
    group: 0,
};
const DOWN: u32 = 0x5ece_0000;
const UP: u32 = 0x5ece_0001;

struct Choice {
    id: u32,
    keys: [Tgi; 3],
    xml: Option<Vec<u16>>,
    flags: u32,
    preset_id: Option<u32>,
}

impl Choice {
    fn valid(&self) -> bool {
        matches!(self.id, 0..=4 | 6..=9 | 11..=31 | 50)
    }

    fn reusable(&self, next: &Self) -> bool {
        self.id == next.id
            && !matches!(self.id, 4 | 19 | 20 | 28 | 29)
            && self.keys == next.keys
            && self.xml == next.xml
            && self.preset_id == next.preset_id
    }

    fn from_product(id: u32, key: Tgi, preset: u32) -> Self {
        let mut keys = [key, EMPTY, EMPTY];
        let mut xml = None;
        if matches!(id, 1 | 2) {
            if let Some((material, text)) = crate::design::swap::preset(4 - id, key, preset) {
                keys = material;
                xml = text;
            }
        } else if preset != 0 && matches!(id, 4 | 8 | 16 | 17 | 19 | 20) {
            let owner = if id == 19 {
                lists::fireplace_object(key).unwrap_or(key)
            } else {
                key
            };
            xml = crate::design_presets::xml_for(owner, preset);
        }
        Self {
            id,
            keys,
            xml,
            flags: 0,
            preset_id: Some(preset),
        }
    }

    fn object_key(&self) -> Option<Tgi> {
        let key = self.keys[0];
        if self.id == 19 {
            return lists::fireplace_object(key);
        }
        (matches!(self.id, 4 | 20 | 28) && key != EMPTY).then_some(key)
    }
}

#[derive(Clone, Copy, Default)]
struct Brush {
    width: Option<f32>,
    softness: Option<f32>,
}

#[derive(Default)]
pub(super) struct Settings {
    // The three tools have separate remembered brush parameters.
    brushes: [Brush; 3],
    stairs_width: Option<u32>,
    auto_railing: bool,
    floor_turn: i32,
    single_sector: bool,
    trigger: Option<(u32, Instant)>,
}

impl Settings {
    pub(super) fn cancel_repeat(&mut self) {
        self.trigger = None;
    }

    fn key_down(&mut self, code: u32, now: Instant) {
        self.trigger = matches!(code, 0x0255_1000 | 0x0255_1001)
            .then(|| (code, now + Duration::from_millis(1500)));
    }

    fn repeat(&mut self, now: Instant) -> Option<u32> {
        let (code, due) = self.trigger.as_mut()?;
        if now < *due {
            return None;
        }
        // A delayed simulation pass consumes at most one command.
        *due = now + Duration::from_millis(500);
        Some(*code)
    }

    fn stairs_key(&mut self, code: u32) {
        let width = self.stairs_width.unwrap_or(1);
        match code {
            0x0255_2000 => self.stairs_width = Some(width.saturating_add(1).min(20)),
            0x0255_2001 => self.stairs_width = Some(width.saturating_sub(1).max(1)),
            0x0255_2002 => self.auto_railing = !self.auto_railing,
            _ => {}
        }
    }
}

/// The simulation pass observes key repeats even when no pointer events
/// arrive. Managed callbacks may immediately replace the active selection.
pub(crate) fn advance() {
    events::advance();
    let code = MANAGER
        .lock()
        .ok()
        .and_then(|mut m| m.as_mut()?.settings.repeat(Instant::now()));
    if let Some(code) = code {
        super::generic_with_product(100 + (code & 1), 0, 0, 0, 0);
    }
    pointer::hold(Instant::now());
}

fn brush_index(id: u32) -> Option<usize> {
    match id {
        15 => Some(0),
        18 => Some(1),
        23 => Some(2),
        _ => None,
    }
}

#[derive(Default)]
struct Capture {
    down: bool,
    origin: Option<pointer::Hit>,
    last: Option<pointer::Hit>,
    path: Vec<[f32; 3]>,
    /// What of the path the paint on the screen has.
    painted: tool_edit::Painted,
    /// When the held brush changes the ground again.
    step: Option<Instant>,
    validity: Option<(u64, bool, bool)>,
    snap: Option<(u64, oh_world::native_objects::NativeTransform)>,
    /// The slot that a key chose, while the pointer stays at this hit.
    slot: Option<(pointer::Hit, oh_world::native_objects::NativeTransform)>,
    /// Where the held object goes, once the pointer has moved with it.
    aim: Option<(u64, tool_edit::Aim)>,
    active: bool,
    modifiers: u32,
}

pub(super) struct Tool {
    choice: Arc<Choice>,
    mode: u32,
    capture: Capture,
    created: Option<u64>,
    selected_world: Option<u64>,
    turn: i32,
    inventory: i32,
    delete_key: bool,
    dimensions: Option<[i32; 2]>,
    /// The mark of a terrain brush on the ground.
    cursor: cursor::Cursor,
}

impl Tool {
    fn busy(&self) -> bool {
        self.capture.active && matches!(self.choice.id, 0 | 3 | 8 | 19 | 25 | 26 | 30)
    }

    fn new(choice: Arc<Choice>) -> Self {
        Self {
            choice,
            mode: 0,
            capture: Capture::default(),
            created: None,
            selected_world: None,
            turn: 0,
            inventory: 0,
            delete_key: true,
            dimensions: None,
            cursor: Default::default(),
        }
    }

    /// The inventory window names the source before each deletion: 1 for the
    /// object it takes and 2 for what stood on that object. The deletion of
    /// the first is refused, so the next sale must not find the source.
    fn take_stowed(&mut self) -> bool {
        let stowed = matches!(self.inventory, 1 | 2);
        if stowed {
            self.inventory = 0;
        }
        stowed
    }

    fn set_mode(&mut self, mode: u32) {
        match self.choice.id {
            0 | 1 | 2 | 8 if self.mode != mode => {
                self.mode = mode;
                self.capture = Capture::default();
            }
            18 => self.mode = mode,
            26 => self.mode = u32::from(mode != 0),
            _ => {}
        }
    }

    pub(super) fn close(self, cancelled: bool) {
        tool_edit::preview::clear();
        tool_edit::ground::clear();
        cursor::remove(self.cursor);
        if self.choice.id == 4 {
            let previous = hand::release();
            if previous != 0 && Some(previous) != self.created {
                events::world(35, previous, 1);
            }
        }
        if let Some(id) = self.created {
            if crate::saved_native_reader::object_manager_id(id) == 0
                && tool_edit::subject(id).is_some()
            {
                events::world(35, id, 1);
                crate::object_factory::destroy(id);
            }
        }
        if cancelled {
            if self.choice.id == 11 {
                events::world(22, 0, 0);
            }
            // This callback's ToolID is a Boolean suppressing the automatic
            // reset to the hand. Ordinary cancellation passes zero.
            events::notify(1, 0, 0);
        }
    }
}

fn with_current<R>(f: impl FnOnce(&mut Tool) -> R) -> Option<R> {
    let mut manager = MANAGER.lock().ok()?;
    Some(f(manager.as_mut()?.active.as_mut()?))
}

fn same<R>(expected: &Arc<Choice>, f: impl FnOnce(&mut Tool) -> R) -> Option<R> {
    with_current(|tool| Arc::ptr_eq(&tool.choice, expected).then(|| f(tool))).flatten()
}

pub(super) fn current_id() -> Option<u32> {
    with_current(|tool| tool.choice.id)
}

pub(super) fn replace(old: u64, new: u64) {
    with_current(|tool| {
        if tool.created == Some(old) {
            tool.created = Some(new);
        }
        if tool.selected_world == Some(old) {
            tool.selected_world = Some(new);
        }
        if let Some((id, _)) = tool.capture.aim.as_mut().filter(|(id, _)| *id == old) {
            *id = new;
        }
        if let Some((id, pose)) = tool.capture.snap.as_mut() {
            if *id == old {
                *id = new;
            }
            if let Some(parent) = pose.parent.as_mut().filter(|link| link.guid == old) {
                parent.guid = new;
            }
        }
        for hit in [&mut tool.capture.origin, &mut tool.capture.last]
            .into_iter()
            .flatten()
        {
            if hit.id == old {
                hit.id = new;
            }
        }
    });
}

pub(crate) fn busy() -> bool {
    with_current(|tool| tool.busy()).unwrap_or(false)
}

pub(crate) fn paint_active() -> bool {
    with_current(|tool| tool.choice.id == 18 && tool.capture.active).unwrap_or(false)
}

pub(crate) fn sculpt_active() -> bool {
    with_current(|tool| matches!(tool.choice.id, 15 | 23) && tool.capture.active).unwrap_or(false)
}

pub(crate) fn set(id: i32, keys: [Tgi; 3], xml: Option<Vec<u16>>, flags: u32) -> bool {
    select(Choice {
        id: id as u32,
        keys,
        xml,
        flags,
        preset_id: None,
    })
}

pub(super) fn product(operation: u32, key: Tgi, preset: u32) {
    let id = if operation == 51 {
        let Some(id) = lists::collection_tool(key) else {
            let reason = anyhow::anyhow!("no tool places the product {key:?}");
            super::trace_idle(operation, &reason);
            return;
        };
        id
    } else {
        operation
    };
    select(Choice::from_product(id, key, preset));
}

fn select(choice: Choice) -> bool {
    let id = choice.id;
    take(choice).unwrap_or_else(|reason| {
        super::trace_idle(id, &reason);
        false
    })
}

/// Returns whether the tool is still the current one after the callbacks. The
/// error names why it could not be taken.
fn take(choice: Choice) -> Result<bool> {
    ensure!(running(), "no tool manager");
    if with_current(|tool| tool.choice.reusable(&choice)) == Some(true) {
        return Ok(true);
    }
    super::close(false);
    ensure!(choice.valid(), "no such tool");
    ensure!(
        matches!(choice.id, 28 | 29) || tool_edit::lot().is_some(),
        "no lot is edited"
    );
    let choice = Arc::new(choice);
    {
        let Ok(mut holder) = MANAGER.lock() else {
            return Ok(false);
        };
        let manager = holder.as_mut().context("no tool manager")?;
        ensure!(
            manager.active.is_none() && manager.close_current.is_none(),
            "another tool did not close"
        );
        let mut tool = Tool::new(choice.clone());
        if choice.id == 2 {
            tool.turn = manager.settings.floor_turn;
        }
        manager.active = Some(tool);
    }
    if let Some(key) = choice.object_key() {
        let created = create(&choice, key);
        if !matches!(created, Ok(true)) {
            if same(&choice, |_| ()).is_some() {
                super::close(false);
            }
            return created;
        }
    }
    if matches!(choice.id, 7 | 21) {
        tool_edit::roof_selection(choice.id, choice.keys[0]);
    }
    Ok(same(&choice, |_| ()).is_some())
}

/// Returns whether the tool is still the current one.
fn create(choice: &Arc<Choice>, key: Tgi) -> Result<bool> {
    let id = crate::object_factory::create_pinned(key, &[]);
    ensure!(id != 0, "the object {key:?} cannot be created");
    if same(choice, |tool| tool.created = Some(id)).is_none() {
        crate::object_factory::destroy(id);
        return Ok(false);
    }
    if let Some(xml) = choice.xml.as_ref().filter(|xml| !xml.is_empty()) {
        crate::design::set_object_preset(id, Some(xml.clone()));
        crate::design::reset_object_texture(id);
    }
    if same(choice, |_| ()).is_none() {
        return Ok(false);
    }
    if choice.id == 4 {
        ensure!(
            hand::hand_attach(id, false),
            "the hand does not take the object {key:?}"
        );
        if choice.flags & 2 != 0 {
            hand::show(false);
        }
        events::pickup(id, events::Pickup::Created, key);
    }
    Ok(true)
}

pub(crate) fn mode(mode: u32) {
    with_current(|tool| tool.set_mode(mode));
    pointer::refresh();
}

pub(crate) fn generic(id: u32, first: f32, _second: f32, a: i32, b: i32) {
    let delete = {
        let Ok(mut holder) = MANAGER.lock() else {
            return;
        };
        let Some(manager) = holder.as_mut() else {
            return;
        };
        let Some(tool) = manager.active.as_mut() else {
            return;
        };
        let active = tool.choice.id;
        match id {
            79_094_647 | 79_094_705 if first.is_finite() => {
                let Some(index) = brush_index(active) else {
                    return;
                };
                let brush = &mut manager.settings.brushes[index];
                if id == 79_094_647 {
                    brush.width = Some(first);
                } else {
                    brush.softness = Some(first);
                }
            }
            82_869_131 if active == 16 && first.is_finite() => {
                manager.settings.stairs_width = Some(first as u32)
            }
            2_928_532_072 if active == 16 => manager.settings.auto_railing = a != 0,
            115_495_534 if matches!(active, 4 | 20) => tool.delete_key = a == 1,
            115_495_535 if matches!(active, 4 | 20) => {}
            863_691_670 if matches!(active, 4 | 20) => tool.inventory = a,
            174_577_942 if active == 31 => tool.dimensions = Some([a, b]),
            _ => return,
        }
        (id == 115_495_535).then(|| tool.choice.clone())
    };
    pointer::refresh();
    if let Some(choice) = delete {
        pointer::delete_held(&choice);
    }
}

fn trigger_mask(code: u32) -> Option<u32> {
    const MASKS: [u32; 7] = [1, 2, 4, 3, 5, 7, 6];
    MASKS.get(code.checked_sub(0x0255_1010)? as usize).copied()
}

fn trigger_selection(code: u32) -> Option<u32> {
    let id = code.checked_sub(0x0255_0000)?;
    matches!(id, 0..=4 | 6 | 8 | 16 | 17 | 19..=21 | 24 | 26..=29 | 31).then_some(id)
}

fn activate_default(id: u32) {
    if current_id() == Some(id) {
        return;
    }
    if !matches!(id, 28 | 29) && tool_edit::lot().is_none() {
        super::close(true);
        return;
    }
    let key = match id {
        4 | 21 | 24 | 26..=29 => EMPTY,
        _ => {
            let Some(key) = lists::tool_default(id) else {
                return;
            };
            key
        }
    };
    select(Choice::from_product(id, key, 0));
}

/// The installed key map that the current tool puts over those of the scripts.
/// Tools that hold an object have it only meanwhile.
pub(crate) fn key_map() -> Option<&'static str> {
    let choice = with_current(|tool| tool.choice.clone())?;
    match choice.id {
        2 => Some("userToolFloorPattern"),
        16 => Some("userToolModularStairs"),
        29 | 31 => Some("userToolActiveHandtool"),
        _ => pointer::held(&choice).map(|_| "userToolActiveHandtool"),
    }
}

/// A key of the tool's own map.
pub(crate) fn key(pressed: bool, code: u32) {
    trigger(if pressed { DOWN } else { UP }, code);
}

#[cfg(test)]
pub(crate) fn turned() -> Option<i32> {
    with_current(|tool| tool.turn)
}

pub(crate) fn trigger(action: u32, code: u32) {
    if !running() {
        return;
    }
    command(action, code);
    pointer::refresh();
}

fn command(action: u32, code: u32) {
    if action == DOWN {
        if let Some(id) = trigger_selection(code) {
            activate_default(id);
        } else if matches!(code, 0x0255_1000 | 0x0255_1001) {
            super::generic_with_product(100 + (code & 1), 0, 0, 0, 0);
        }
    }
    let choice = {
        let Ok(mut holder) = MANAGER.lock() else {
            return;
        };
        let Some(manager) = holder.as_mut() else {
            return;
        };
        match action {
            DOWN => manager.settings.key_down(code, Instant::now()),
            UP => manager.settings.cancel_repeat(),
            0x5ece_0002 => {
                manager.settings.cancel_repeat();
                if let Some(tool) = &mut manager.active {
                    tool.capture.modifiers = 0;
                }
                return;
            }
            _ => return,
        }
        let Some(tool) = manager.active.as_mut() else {
            return;
        };
        let mask = trigger_mask(code);
        if action == UP {
            tool.capture.modifiers &= !mask.unwrap_or(u32::MAX);
            return;
        }
        tool.capture.modifiers |= mask.unwrap_or(0);
        if tool.choice.id == 16 {
            manager.settings.stairs_key(code);
        }
        if tool.choice.id == 2 {
            match code {
                0x0255_2003 | 0x0255_2004 => {
                    let step = if code & 1 != 0 { 2 } else { -2 };
                    tool.turn = (tool.turn + step).rem_euclid(8);
                    manager.settings.floor_turn = tool.turn;
                    return;
                }
                0x0255_2100 => {
                    manager.settings.single_sector = !manager.settings.single_sector;
                    return;
                }
                _ => {}
            }
        }
        tool.choice.clone()
    };
    match code {
        0x0255_1003 => super::close(true),
        0x0255_1004 if matches!(choice.id, 16 | 31) => super::close(true),
        0x0255_1004 if same(&choice, |tool| tool.delete_key) == Some(true) => {
            pointer::delete_held(&choice);
        }
        0x0255_2003 | 0x0255_2004 => pointer::turn(&choice, if code & 1 == 0 { 1 } else { -1 }),
        0x0255_2005..=0x0255_2007 => {
            let done = match code & 0xf {
                5 => pointer::next_slot(&choice),
                key => pointer::raise(&choice, key == 6),
            };
            if let Err(reason) = done {
                super::trace_idle(choice.id, &reason);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn choice(id: u32) -> Choice {
        Choice {
            id,
            keys: [EMPTY; 3],
            xml: None,
            flags: 0,
            preset_id: None,
        }
    }

    #[test]
    fn tool_identity_preserves_null_text_and_forces_new_items() {
        let mut next = choice(15);
        next.flags = 2;
        assert!(choice(15).reusable(&next));
        next.xml = Some(Vec::new());
        assert!(!choice(15).reusable(&next));
        for id in [4, 19, 20, 28, 29] {
            assert!(!choice(id).reusable(&choice(id)));
        }
        for id in [5, 10, 32, 51, u32::MAX] {
            assert!(!choice(id).valid());
        }
    }

    #[test]
    fn mode_change_only_resets_a_capture_for_matching_tools() {
        let mut wall = Tool::new(Arc::new(choice(8)));
        wall.capture.down = true;
        wall.set_mode(0);
        assert!(wall.capture.down);
        wall.set_mode(1);
        assert!(!wall.capture.down);
        let mut paint = Tool::new(Arc::new(choice(18)));
        paint.capture.active = true;
        paint.set_mode(1);
        assert!(paint.capture.active);
    }

    #[test]
    fn a_stowed_object_does_not_make_the_next_sale_free() {
        for (source, stowed, left) in [
            (0, false, 0),
            (1, true, 0),
            (2, true, 0),
            (3, false, 3),
            (4, false, 4),
        ] {
            let mut tool = Tool::new(Arc::new(choice(4)));
            tool.inventory = source;
            assert_eq!(tool.take_stowed(), stowed);
            assert_eq!((tool.take_stowed(), tool.inventory), (false, left));
        }
    }

    #[test]
    fn drag_and_brush_activity_have_different_command_guards() {
        for id in [
            0, 2, 3, 4, 6, 8, 12, 15, 16, 18, 19, 20, 23, 25, 26, 30, 31, 50,
        ] {
            let mut tool = Tool::new(Arc::new(choice(id)));
            assert!(!tool.busy());
            tool.capture.active = true;
            assert_eq!(tool.busy(), matches!(id, 0 | 3 | 8 | 19 | 25 | 26 | 30));
        }
    }

    #[test]
    fn history_key_waits_for_initial_delay_then_repeats_once_per_pass() {
        let mut settings = Settings::default();
        let start = Instant::now();
        let undo = 0x0255_1000;
        settings.key_down(undo, start);
        assert_eq!(settings.repeat(start + Duration::from_millis(1499)), None);
        assert_eq!(
            settings.repeat(start + Duration::from_millis(1500)),
            Some(undo)
        );
        assert_eq!(settings.repeat(start + Duration::from_millis(1999)), None);
        let late = start + Duration::from_secs(8);
        assert_eq!(settings.repeat(late), Some(undo));
        assert_eq!(settings.repeat(late), None);
        settings.cancel_repeat();
        assert_eq!(settings.repeat(late + Duration::from_secs(1)), None);
    }

    #[test]
    fn stair_trigger_adjustments_remember_the_user_setting() {
        let mut settings = Settings::default();
        settings.stairs_key(0x0255_2001);
        assert_eq!(settings.stairs_width, Some(1));
        for _ in 0..25 {
            settings.stairs_key(0x0255_2000);
        }
        assert_eq!(settings.stairs_width, Some(20));
        settings.stairs_key(0x0255_2002);
        assert!(settings.auto_railing);
    }

    #[test]
    fn tool_triggers_and_modifier_combinations_are_disjoint() {
        assert_eq!(trigger_selection(0x0255_001f), Some(31));
        assert_eq!(trigger_selection(0x0255_0005), None);
        assert_eq!(trigger_selection(0x0255_1011), None);
        assert_eq!(trigger_mask(0x0255_1015), Some(7));
        assert_eq!(trigger_mask(0x0255_1016), Some(6));
    }
}
