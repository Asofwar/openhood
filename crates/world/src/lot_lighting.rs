//! Lot room lighting readiness as the TS3W `LotLightingManager` schedules it.
//!
//! See `docs/scriptcore/World.md`, section «Освещение комнат участка».

/// Per-detail values from the tables at `0xFF36A0`..`0xFF36F4`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Detail {
    /// Lightmap texels per lot cell side (`0xFF36AC`).
    pub texels_per_cell: u32,
    /// Doubles the lightmap width (`0xFF36A0`).
    pub double_width: bool,
    /// Second per-detail flag (`0xFF36A4`).
    pub second_flag: bool,
    /// Value from `0xFF36B8`.
    pub b8: u32,
    /// Base of the room light threshold (`0xFF36F4`).
    pub threshold_base: f32,
}

/// The three detail levels a room is solved at, coarsest first.
pub const DETAILS: [Detail; 3] = [
    Detail {
        texels_per_cell: 1,
        double_width: false,
        second_flag: false,
        b8: 1,
        threshold_base: 2.0,
    },
    Detail {
        texels_per_cell: 2,
        double_width: false,
        second_flag: false,
        b8: 1,
        threshold_base: 2.0,
    },
    Detail {
        texels_per_cell: 4,
        double_width: true,
        second_flag: true,
        b8: 2,
        threshold_base: 1.0,
    },
];

/// Pass flags `0x6A8CE0(k)` (`0xFF36C4`) and `0x6A8D00(k)` (`0xFF36D0`),
/// indexed by `detail + 3k`.
const PASS_FLAGS: [[u8; 12]; 2] = [
    [0, 1, 1, 0, 0, 1, 0, 0, 1, 0, 1, 1],
    [0, 1, 1, 0, 0, 1, 0, 0, 0, 0, 1, 1],
];

impl Detail {
    /// Room light threshold `0x6A8E50`: the base times 3/255.
    pub fn light_threshold(self) -> f32 {
        self.threshold_base * f32::from_bits(0x3C40_C0C1)
    }

    /// Lightmap size `0x6A8D60` for a fixed block or a lot of the given cells.
    pub fn texture_size(self, fixed: bool, width: u32, height: u32) -> [u32; 2] {
        let wide = if self.double_width { 2 } else { 1 } * self.texels_per_cell;
        if fixed {
            [wide * 64, self.texels_per_cell * 64]
        } else {
            [
                texture_extent(wide.saturating_mul(width)),
                texture_extent(self.texels_per_cell.saturating_mul(height)),
            ]
        }
    }
}

/// Pass flag `k` of `0x6A8CE0` (`second == false`) or `0x6A8D00`.
pub fn pass_flag(detail: usize, k: usize, second: bool) -> bool {
    PASS_FLAGS[usize::from(second)]
        .get(detail + 3 * k)
        .is_some_and(|flag| *flag != 0)
}

/// `0x6A8C40`: the next power of two from 16, at most 2048.
pub fn texture_extent(value: u32) -> u32 {
    [16, 32, 64, 128, 256, 512, 1024]
        .into_iter()
        .find(|extent| value <= *extent)
        .unwrap_or(2048)
}

/// `0xAE4D80`: whether the renderer accepts a shown level for a lot whose
/// levels run from `lowest` to `highest`.
pub fn accepts_shown_level(level: i32, lowest: i32, highest: i32) -> bool {
    level >= lowest && level <= highest.saturating_add(1)
}

/// Target detail of a room (`0x69E710`).
///
/// `sunny` is the room flag `+0x18`: room 0 or a room in `mSunnyRoomIDs`.
pub fn target_detail(level: i32, shown: i32, sunny: bool, active: bool, global: u32) -> u32 {
    let target = if level > shown || (sunny && level < 0) {
        2
    } else if level < shown && !sunny {
        1
    } else {
        0
    };
    if active && target == 0 {
        global
    } else {
        target
    }
}

/// Whether a lighting room lets detail stage `0x14` finish (`0x69F540(0)`).
///
/// `applied` means its state `+0x104` is no longer 4, the value the
/// constructor `0x6A20D0` gives it.
pub fn room_ready(level: i32, shown: i32, sunny: bool, applied: bool) -> bool {
    level > shown || (sunny && level < 0) || (level < shown && !sunny) || applied
}

/// A lighting solver of one lot level as `0x6A5B50` checks it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Solver {
    /// `+0x81`: the solver created at least one light tile.
    pub has_tiles: bool,
    /// `+0x88`: the solved lot level.
    pub level: i32,
    /// `+0x2A4` and `+0x2FC` are both set.
    pub textures: bool,
}

impl Solver {
    /// `0x6A5B50` for the given readiness of its lighting rooms.
    pub fn ready(self, mut rooms_ready: impl Iterator<Item = bool>) -> bool {
        if !self.has_tiles {
            return true;
        }
        if self.level >= 0 && !self.textures {
            return false;
        }
        rooms_ready.all(|ready| ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooms_above_the_shown_level_and_lower_ordinary_rooms_need_no_solve() {
        assert!(room_ready(1, 0, false, false));
        assert!(room_ready(-1, 0, false, false));
        assert!(room_ready(-1, 0, true, false));
        assert!(!room_ready(0, 0, false, false));
        assert!(!room_ready(0, 0, true, false));
        assert!(!room_ready(0, 1, true, false));
        assert!(room_ready(0, 0, false, true));
    }

    #[test]
    fn target_detail_follows_0x69e710() {
        assert_eq!(target_detail(1, 0, false, false, 0), 2);
        assert_eq!(target_detail(-1, 0, true, false, 0), 2);
        assert_eq!(target_detail(-1, 0, false, false, 0), 1);
        assert_eq!(target_detail(0, 0, false, false, 0), 0);
        assert_eq!(target_detail(0, 1, true, false, 0), 0);
        assert_eq!(target_detail(0, 0, false, true, 2), 2);
        assert_eq!(target_detail(1, 0, false, true, 0), 2);
    }

    #[test]
    fn solvers_without_tiles_are_ready_and_level_solvers_need_textures() {
        let solver = Solver {
            has_tiles: false,
            level: 0,
            textures: false,
        };
        assert!(solver.ready([false].into_iter()));
        let solver = Solver {
            has_tiles: true,
            ..solver
        };
        assert!(!solver.ready([true].into_iter()));
        let basement = Solver {
            level: -1,
            ..solver
        };
        assert!(basement.ready([true].into_iter()));
        assert!(!basement.ready([true, false].into_iter()));
    }

    #[test]
    fn lightmap_sizes_round_to_powers_of_two() {
        assert_eq!(texture_extent(0), 16);
        assert_eq!(texture_extent(17), 32);
        assert_eq!(texture_extent(1024), 1024);
        assert_eq!(texture_extent(1025), 2048);
        assert_eq!(texture_extent(9000), 2048);
        assert_eq!(DETAILS[2].texture_size(true, 0, 0), [512, 256]);
        assert_eq!(DETAILS[1].texture_size(false, 40, 30), [128, 64]);
        assert_eq!(DETAILS[2].texture_size(false, 64, 64), [512, 256]);
        assert_eq!(DETAILS[0].light_threshold(), 2.0 * (3.0 / 255.0));
    }

    #[test]
    fn shown_levels_and_pass_flags() {
        assert!(accepts_shown_level(-1, -1, 2));
        assert!(accepts_shown_level(3, -1, 2));
        assert!(!accepts_shown_level(4, -1, 2));
        assert!(!accepts_shown_level(-2, -1, 2));
        assert!(!pass_flag(0, 0, false));
        assert!(pass_flag(1, 0, false));
        assert!(pass_flag(2, 2, false));
        assert!(!pass_flag(2, 2, true));
        assert!(!pass_flag(0, 4, false));
    }
}
