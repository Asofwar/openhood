//! Integer tile search on a lot, including a stationary houseboat deck.

use super::{Search, Unsupported};

pub(super) struct LotSearch {
    offsets: Search,
    pub(super) origin: [i32; 2],
    size: [i32; 2],
    border: i32,
    scale: i32,
    outside: u32,
}

impl LotSearch {
    /// Use the inset anchor for offsets and the original point for distances.
    pub(super) fn new(
        [x, z]: [f32; 2],
        [cx, cz]: [f32; 2],
        size: [u32; 2],
        direction: i32,
        initial: i32,
        scale: i32,
        radius: f32,
    ) -> Result<Self, Unsupported> {
        // The tile coordinates and the step are signed bytes.
        if !size.iter().all(|side| (3..=127).contains(side)) || !(1..=127).contains(&scale) {
            return Err(Unsupported);
        }
        let side = size[0].max(size[1]);
        let size = size.map(|n| n as i32);
        let offsets = Search::new([cx, 0., cz], direction, initial.max(0) & 7, radius, side)?;
        Ok(Self {
            offsets,
            origin: [
                (x as i32).clamp(1, size[0] - 2),
                (z as i32).clamp(1, size[1] - 2),
            ],
            size,
            border: 0,
            scale,
            outside: 0,
        })
    }

    /// The first tile has an extra inset beyond the unplayable outer ring.
    /// Apply the upper limit first: on a four-wide deck the result is 2.
    pub(super) fn on_houseboat(mut self) -> Self {
        self.border = 1;
        for (origin, side) in self.origin.iter_mut().zip(self.size) {
            *origin = (*origin).min(side - 3).max(2);
        }
        self
    }
}

impl Iterator for LotSearch {
    type Item = [i32; 2];

    fn next(&mut self) -> Option<Self::Item> {
        let offsets = &mut self.offsets;
        let [width, depth] = self.size;
        // Only consecutive off-lot attempts count towards this limit.
        while self.outside < offsets.end {
            let [i, j] = offsets.offset(offsets.next).map(|d| d * self.scale);
            offsets.next += 1;
            if offsets.direction >= 0 && (i > width || j > depth) {
                self.outside = offsets.end;
                break;
            }
            let x = self.origin[0] + i;
            let z = self.origin[1] + j;
            if !(self.border..width - self.border).contains(&x)
                || !(self.border..depth - self.border).contains(&z)
            {
                self.outside += 1;
                continue;
            }
            self.outside = 0;
            let dx = x as f32 - offsets.center[0];
            let dz = z as f32 - offsets.center[1];
            let radius = offsets.radius;
            if radius > 1_000_000. || dx * dx + dz * dz <= radius * radius {
                return Some([x, z]);
            }
        }
        None
    }
}

/// Enumerate legal facings in lot coordinates from one random offset.
pub(super) fn facings(base: u32, mask: u32, flags: u32, start: u32) -> impl Iterator<Item = u32> {
    let mask = if mask == 0 { 1 } else { mask };
    (0..8).filter_map(move |trial| {
        let offset = (start + trial) & 7;
        let facing = (base + offset) & 7;
        (mask & (1 << offset) != 0 && (flags & 8 == 0 || facing & 1 == 0)).then_some(facing)
    })
}

pub(super) struct Rooms {
    room: Option<i32>,
    platform: Option<i32>,
}

impl Rooms {
    /// Resolve both same-room constraints at the initial corner.
    pub(super) fn new(
        flags: u32,
        room: i32,
        platform: i32,
        mut anchor: impl FnMut(u32) -> Result<u16, Unsupported>,
    ) -> Result<Option<Self>, Unsupported> {
        let mut selected = Self {
            room: (room >= 0).then_some(room),
            platform: None,
        };
        if flags & 2 != 0 {
            let start = i32::from(anchor(2)? as i16);
            if room >= 0 && room != start {
                return Ok(None);
            }
            selected.room = Some(start);
        }
        if flags & 0x8_0000 != 0 {
            let start = i32::from(anchor(3)? as i16);
            if platform >= 0 && platform != start {
                return Ok(None);
            }
            selected.platform = Some(start);
        }
        Ok(Some(selected))
    }

    /// Test the exact centre only for the requested room definitions.
    pub(super) fn allows(
        &self,
        mut centre: impl FnMut(u32) -> Result<u16, Unsupported>,
    ) -> Result<bool, Unsupported> {
        for (kind, expected) in [(2, self.room), (3, self.platform)] {
            if let Some(id) = expected {
                if id != i32::from(centre(kind)? as i16) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radius_uses_the_corner_and_the_unclamped_fractional_start() {
        let search = |radius| {
            LotSearch::new([0.75, 2.], [0.75, 2.], [6, 5], -1, -1, 1, radius)
                .unwrap()
                .collect::<Vec<_>>()
        };
        assert!(search(0.24).is_empty());
        assert_eq!(search(0.25), [[1, 2]]);
        assert_eq!(search(0.75), [[1, 2], [0, 2]]);
    }

    #[test]
    fn the_anchor_is_inset_but_the_rest_of_the_lot_is_reachable() {
        let mut search = LotSearch::new([6., 0.1], [6., 0.1], [6, 5], -1, -1, 1, f32::MAX).unwrap();
        assert_eq!(search.origin, [4, 1]);
        assert_eq!(
            search.by_ref().take(4).collect::<Vec<_>>(),
            [[4, 1], [5, 1], [5, 0], [4, 0]]
        );
        assert_eq!(search.count(), 26);
    }

    #[test]
    fn a_houseboat_starts_two_cells_in_and_can_use_the_entire_inner_deck() {
        let deck = |start| {
            LotSearch::new(start, start, [6, 4], -1, -1, 1, f32::MAX)
                .unwrap()
                .on_houseboat()
        };
        assert_eq!(deck([6., 4.]).origin, [3, 2]);
        let mut search = deck([0., 0.]);
        assert_eq!(search.origin, [2, 2]);
        assert_eq!(search.next(), Some([2, 2]));
        let mut rest = search.collect::<Vec<_>>();
        rest.sort_unstable();
        assert_eq!(
            rest,
            [[1, 1], [1, 2], [2, 1], [3, 1], [3, 2], [4, 1], [4, 2]]
        );
        // A ray raised at the far edge can still return to the near edge.
        let ray = LotSearch::new([6., 0.], [6., 0.], [6, 4], 0, -1, 1, f32::MAX)
            .unwrap()
            .on_houseboat()
            .collect::<Vec<_>>();
        assert_eq!(ray, [[3, 2], [4, 2], [2, 2], [1, 2]]);
    }

    #[test]
    fn rays_alternate_at_the_requested_step_past_the_shorter_edge() {
        let search = LotSearch::new([2., 2.], [2., 2.], [10, 6], 0, -1, 2, 1_000_001.).unwrap();
        assert_eq!(
            search.collect::<Vec<_>>(),
            [[2, 2], [4, 2], [0, 2], [6, 2], [8, 2]]
        );
        assert!(LotSearch::new([2., 2.], [2., 2.], [10, 6], 0, -1, 0, 10.).is_err());
    }

    #[test]
    fn the_direction_mask_is_relative_but_even_facings_are_absolute() {
        assert_eq!(facings(3, 0, 0, 4).collect::<Vec<_>>(), [3]);
        assert_eq!(facings(3, 0b1011, 0, 2).collect::<Vec<_>>(), [6, 3, 4]);
        assert_eq!(facings(3, 0b1011, 8, 2).collect::<Vec<_>>(), [6, 4]);
        assert_eq!(facings(7, 0xff, 8, 1).collect::<Vec<_>>(), [0, 2, 4, 6]);
    }

    #[test]
    fn same_room_checks_the_anchor_before_visiting_the_candidate_centres() {
        let mut queried = vec![];
        let rooms = Rooms::new(2 | 0x8_0000, 9, -1, |kind| {
            queried.push(kind);
            Ok(if kind == 2 { 9 } else { 17 })
        })
        .unwrap()
        .unwrap();
        assert_eq!(queried, [2, 3]);
        assert!(!rooms
            .allows(|kind| {
                assert_eq!(kind, 2);
                Ok(7)
            })
            .unwrap());
        assert!(!rooms
            .allows(|kind| Ok(if kind == 2 { 9 } else { 18 }))
            .unwrap());
        assert!(rooms
            .allows(|kind| Ok(if kind == 2 { 9 } else { 17 }))
            .unwrap());
        assert!(Rooms::new(2, 8, -1, |_| Ok(9)).unwrap().is_none());
        assert!(Rooms::new(0x8_0000, -1, 8, |_| Ok(9)).unwrap().is_none());
    }

    #[test]
    fn only_the_regular_room_argument_filters_centres_without_a_same_room_flag() {
        let rooms = Rooms::new(0, 3, 10, |_| unreachable!()).unwrap().unwrap();
        assert!(!rooms.allows(|_| Ok(0xffff)).unwrap());
        assert!(rooms
            .allows(|kind| {
                assert_eq!(kind, 2);
                Ok(3)
            })
            .unwrap());
        let rooms = Rooms::new(0, -1, -1, |_| unreachable!()).unwrap().unwrap();
        assert!(rooms.allows(|_| unreachable!()).unwrap());
    }
}
