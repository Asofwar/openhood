//! Visibility of a wall-mounted or explicitly tested slot.

use crate::{
    route_plan::Unsupported,
    route_search::{goal_slot::SlotGoalCheck, radial::normalize, world::SavedSearchWorld},
};

type Point = [f32; 3];
type Hit = Option<(u64, Point)>;

fn direction(from: Point, to: Point) -> Point {
    let [x, y, z, _] = normalize([to[0] - from[0], to[1] - from[1], to[2] - from[2], 0.0]);
    [x, y, z]
}

fn blocker(
    mut start: Point,
    end: Point,
    mut cast: impl FnMut(Point, Point) -> Result<Hit, Unsupported>,
    mut skip: impl FnMut(u64) -> Result<bool, Unsupported>,
) -> Result<Option<u64>, Unsupported> {
    while let Some((owner, hit)) = cast(start, end)? {
        if !skip(owner)? {
            return Ok(Some(owner));
        }
        if hit == end {
            break;
        }
        let before = direction(hit, end);
        let next = std::array::from_fn(|i| hit[i] + 0.01 * before[i]);
        let after = direction(next, end);
        if !(0..3).all(|i| (before[i] - after[i]).abs() <= 1.0 / 65536.0) {
            break;
        }
        // A hit too far from the origin for a centimetre to change its
        // coordinates cannot be skipped safely.
        if start == next {
            return Err(Unsupported);
        }
        start = next;
    }
    Ok(None)
}

impl SavedSearchWorld<'_> {
    pub(super) fn slot_visibility(
        &self,
        check: &SlotGoalCheck,
    ) -> Result<Option<u64>, Unsupported> {
        let Some(mut start) = self.route_body_center(check.object)? else {
            return Ok(None);
        };
        if self
            .catalog(check.object)?
            .is_some_and(|catalog| catalog.secondary_flags & 0x80000 != 0)
        {
            if let Some((_, [x, y, z, _])) = self.transform(check.object)? {
                start = [x, y, z];
            }
        }
        let [x, _, z] = check.point.xyz();
        let mut shell = None;
        blocker(
            start,
            [x, start[1], z],
            |from, to| self.route_first_hit(from, to),
            |hit| {
                if hit == check.object || hit == check.reference {
                    return Ok(true);
                }
                if let Some((owner, skip)) = shell {
                    return Ok(owner == hit && skip);
                }
                let Some(lot) = check.lot else {
                    return Ok(false);
                };
                if hit == 0
                    || self.slot_lot(hit) != Some(lot)
                    || !self
                        .catalog(hit)?
                        .is_some_and(|catalog| catalog.object_flags & 0x0400_0000 != 0)
                {
                    return Ok(false);
                }
                let skip = self.shell_room(lot, hit, [start, check.point.xyz()])?;
                shell = Some((hit, skip));
                Ok(skip)
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_hits_restart_one_centimetre_farther_and_report_the_first_other_hit() {
        let mut hits = [
            (3, [1.0, 2.0, 3.0]),
            (7, [2.0, 2.0, 3.0]),
            (9, [3.0, 2.0, 3.0]),
        ]
        .into_iter();
        let mut starts = Vec::new();
        let result = blocker(
            [0.0, 2.0, 3.0],
            [4.0, 2.0, 3.0],
            |from, to| {
                starts.push(from);
                assert_eq!(to, [4.0, 2.0, 3.0]);
                Ok(hits.next())
            },
            |owner| Ok(matches!(owner, 3 | 7)),
        );
        assert_eq!(
            starts,
            [[0.0, 2.0, 3.0], [1.01, 2.0, 3.0], [2.01, 2.0, 3.0]]
        );
        assert_eq!(result, Ok(Some(9)));
    }

    #[test]
    fn no_second_ray_after_reaching_or_passing_the_slot() {
        for distance in [0.0, 0.005, 0.01] {
            let mut hit = Some((4, [-distance, 0.0, 0.0]));
            let result = blocker(
                [-1.0, 0.0, 0.0],
                [0.0; 3],
                |_, _| Ok(Some(hit.take().expect("unexpected second ray"))),
                |_| Ok(true),
            );
            assert_eq!(result, Ok(None));
        }
    }

    #[test]
    fn bad_cast_or_no_forward_progress_is_unsupported() {
        let start = [1_000_000.0, 0.0, 0.0];
        assert_eq!(
            blocker(start, [0.0; 3], |_, _| Ok(Some((1, start))), |_| Ok(true)),
            Err(Unsupported)
        );
        assert_eq!(
            blocker(start, [0.0; 3], |_, _| Err(Unsupported), |_| Ok(true)),
            Err(Unsupported)
        );
    }
}
