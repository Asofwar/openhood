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

#[cfg(test)]
mod tests {
    use super::*;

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
