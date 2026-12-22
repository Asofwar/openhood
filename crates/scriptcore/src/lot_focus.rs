//! Active and focused lots received by the live scene.

/// The two notifications are independent. A zero id clears that selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct LotFocusV1 {
    pub active: u64,
    pub focus: u64,
    pub object_hiding: u32,
}

impl LotFocusV1 {
    /// A focused node can displace the active one only if it is loaded and
    /// object hiding is off. A houseboat can be shown alongside another lot.
    pub fn visible(self, lot: u64, houseboat: bool, focused_houseboat: Option<bool>) -> bool {
        let focused = self.focus != 0 && self.object_hiding == 0 && focused_houseboat.is_some();
        (focused && self.focus == lot)
            || (self.active != 0
                && self.active == lot
                && (!focused || houseboat || focused_houseboat == Some(true)))
    }
}

/// Writes a snapshot and returns 1, or returns 0 before the first notification.
pub type GetLotFocusV1 = unsafe extern "C" fn(*mut LotFocusV1) -> i32;
pub const GET_LOT_FOCUS_SYMBOL_V1: &[u8] = b"openhood_get_lot_focus_v1\0";

/// Nonzero selects the dark ambient base for this lot's indoor rooms.
pub type GetDarkLotV1 = extern "system" fn(u64) -> i8;
pub const DARK_LOT_SYMBOL_V1: &[u8] = b"oh_dark_lot_v1\0";

/// Nonzero if the saved roof mesh is still present and enabled on this lot.
pub type DrawLotRoofV1 = extern "system" fn(u64) -> i8;
/// Resolve the per-lot roof display query in the live host.
pub const DRAW_LOT_ROOF_SYMBOL_V1: &[u8] = b"oh_lot_roof_draw_v1\0";

/// Borrowed arrays for one revision of the current roof mesh. Layers
/// use the zero-based indices from the lot's construction grids.
#[repr(C)]
pub struct RoofBuffersV1 {
    pub count: usize,
    pub ids: *const u32,
    pub rises: *mut f32,
    pub curve: *mut u32,
    pub floor_count: usize,
    /// Rows of [layer, x, z] for sectors of the special flat finish.
    pub floor_tiles: *const [u32; 3],
    /// Bits of the four removed sectors at each tile.
    pub erased: *mut u8,
}

/// Revision zero means the authored mesh, and a rise of -1 means
/// the original piece was removed. An unchanged revision writes nothing.
pub type CopyRoofRisesV1 = unsafe extern "C" fn(u64, u64, *const RoofBuffersV1) -> u64;
pub const COPY_ROOF_RISES_SYMBOL_V1: &[u8] = b"oh_copy_roof_rises_v1\0";

/// How the walls of the active lot are shown, as the last wall view tool set it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallMode {
    Up,
    Down,
    Cutaway,
}

/// What the HUD last asked of the active lot: its wall view tool and the
/// display level returned by `World_LotGetDisplayLevelInfoImpl`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct LiveViewV1 {
    /// The active lot; zero when no lot is active.
    pub lot: u64,
    /// The world's user tool: 300 walls up, 301 walls down, 302 cutaway.
    pub tool: u32,
    /// One when the level fields below hold the lot's display state.
    pub has_levels: u32,
    /// The shown level; above `max` the roof level shows the whole building.
    pub current: i32,
    pub min: i32,
    pub max: i32,
}

/// The level a live lot shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShownLevel {
    /// Every floor and the roof.
    Roof,
    /// A signed lot level and the floors below it.
    Floor(i32),
}

impl LiveViewV1 {
    /// The wall mode of the user tool, if it is one of the wall view tools.
    pub fn wall_mode(self) -> Option<WallMode> {
        match self.tool {
            300 => Some(WallMode::Up),
            301 => Some(WallMode::Down),
            302 => Some(WallMode::Cutaway),
            _ => None,
        }
    }

    /// The shown level of the active lot, if its display state is known.
    pub fn shown_level(self) -> Option<ShownLevel> {
        if self.has_levels != 1 || self.lot == 0 || self.min > self.max {
            return None;
        }
        Some(if self.current > self.max {
            ShownLevel::Roof
        } else {
            ShownLevel::Floor(self.current.max(self.min))
        })
    }
}

/// Writes the active lot's view state and returns 1, or returns 0 when no
/// world is loaded.
pub type GetLiveViewV1 = unsafe extern "C" fn(*mut LiveViewV1) -> i32;
pub const GET_LIVE_VIEW_SYMBOL_V1: &[u8] = b"openhood_get_live_view_v1\0";

/// The active lot while Build, Buy or Blueprint mode edits it, or zero.
pub type GetEditedLotV1 = extern "system" fn() -> u64;
pub const GET_EDITED_LOT_SYMBOL_V1: &[u8] = b"openhood_edited_lot_v1\0";

/// Whether the world is in Build mode, which keeps doors and windows in sight
/// when it lowers walls. Buy and Blueprint modes do not.
pub type BuildModeV1 = extern "system" fn() -> i32;
pub const BUILD_MODE_SYMBOL_V1: &[u8] = b"openhood_build_mode_v1\0";

/// Identifies the answers of [`DoorStaysV1`] for the doors of a lot: they are asked for
/// again when it changes. Zero while every door hides with its lowered wall.
pub type DoorRuleV1 = extern "system" fn(u64) -> u64;
pub const DOOR_RULE_SYMBOL_V1: &[u8] = b"openhood_door_rule_v1\0";

/// Whether a door stays in sight in live mode while its wall is down, or a negative
/// number when that cannot be told now. The answer can come from the scripts: only the
/// thread that runs the steps may ask, between two steps and without a lock, once for
/// each time the wall goes down.
pub type DoorStaysV1 = extern "system" fn(u64) -> i32;
pub const DOOR_STAYS_SYMBOL_V1: &[u8] = b"openhood_door_stays_v1\0";

/// Moves a world point into the stationary frame of a houseboat's lot.
pub type PointOnHouseboatV1 = extern "system" fn(u64, Option<&mut [f32; 3]>);
pub const POINT_ON_HOUSEBOAT_SYMBOL_V1: &[u8] = b"openhood_point_on_houseboat_v1\0";

/// Whether the scripts have frozen the set of detailed lots.
pub type LotsFrozenV1 = extern "system" fn() -> i32;
pub const LOTS_FROZEN_SYMBOL_V1: &[u8] = b"openhood_lots_frozen_v1\0";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_view_decodes_the_wall_tools_and_the_roof_level() {
        let mut view = LiveViewV1 {
            lot: 5,
            tool: 300,
            has_levels: 1,
            current: 2,
            min: -1,
            max: 1,
        };
        assert_eq!(view.wall_mode(), Some(WallMode::Up));
        assert_eq!(view.shown_level(), Some(ShownLevel::Roof));
        view.tool = 301;
        view.current = 1;
        assert_eq!(view.wall_mode(), Some(WallMode::Down));
        assert_eq!(view.shown_level(), Some(ShownLevel::Floor(1)));
        view.tool = 302;
        view.current = -1;
        assert_eq!(view.wall_mode(), Some(WallMode::Cutaway));
        assert_eq!(view.shown_level(), Some(ShownLevel::Floor(-1)));
        // A saved level below the range shows the lowest floor.
        view.current = -3;
        assert_eq!(view.shown_level(), Some(ShownLevel::Floor(-1)));
        view.tool = 303;
        assert_eq!(view.wall_mode(), None);
        view.has_levels = 0;
        assert_eq!(view.shown_level(), None);
        view.has_levels = 1;
        view.lot = 0;
        assert_eq!(view.shown_level(), None);
    }

    #[test]
    fn focus_obeys_the_setting_residency_and_houseboat_exception() {
        let mut state = LotFocusV1 {
            active: 12,
            focus: 13,
            object_hiding: 1,
        };
        assert!(state.visible(12, false, Some(false)));
        assert!(!state.visible(13, false, Some(false)));
        state.object_hiding = 0;
        assert!(state.visible(12, false, None));
        assert!(!state.visible(13, false, None));
        assert!(!state.visible(12, false, Some(false)));
        assert!(state.visible(13, false, Some(false)));
        assert!(!state.visible(14, false, Some(false)));
        assert!(state.visible(12, true, Some(false)));
        assert!(state.visible(12, false, Some(true)));
        state.focus = 12;
        assert!(state.visible(12, false, Some(false)));
        state.focus = 0;
        assert!(state.visible(12, false, None));
        state.active = 0;
        assert!(!state.visible(12, false, None));
    }
}
