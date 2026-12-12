//! Candidates of a slot array destination (`0x7596E0`).
//!
//! Each listed slot of the target object becomes one candidate at the slot's
//! world position, facing along the slot's Z row. A candidate in a pool of
//! the object's lot (`0xB01390`) is accepted at once; any other one goes
//! through the slot test `0x831530`, which may reject it and name a blocking
//! object. The destination answers true when the shared accepted list is not
//! empty; otherwise it records the last blocker that still has a Transform,
//! and `0x751FF0` reports it. The Russian specification is the "Слотовая
//! цель" section of `docs/scriptcore/RouteSearch.md`.

use crate::route_plan::Unsupported;

use super::{options::RouteOptions, point::RoutePoint, SearchWorld};

/// `RouteOption.BlockedByPeople | BlockedByDynamicFootprints`, passed to `0x831530`.
const SLOT_BLOCKING_OPTIONS: u64 = 0x1004;
/// `0x624150`: path types whose slot goals stand on the world water.
const WATER_PATH_TYPES: [u32; 3] = [0x4100, 0x4200, 0x4300];

/// A slot array destination as the native object holds it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SlotDestination<'a> {
    /// `+0x28`.
    pub(crate) tag: u32,
    /// `+0x2C`.
    pub(crate) weight: f32,
    /// `+0x30..+0x34`: slot name hash and weight of each slot.
    pub(crate) slots: &'a [(u32, f32)],
    /// `+0x40`: passed to the slot test.
    pub(crate) reference: u64,
    /// `+0x48`: the object that owns the slots.
    pub(crate) object: u64,
    /// `+0x50`: passed to `0x76F0A0`.
    pub(crate) slot_type: u32,
    /// `+0x54`: snap the slot points through `0x76F0A0`.
    pub(crate) snap: bool,
}

/// Arguments of the slot test `0x831530`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SlotGoalCheck {
    /// The candidate as built so far (weight, level, slot hash and tag set).
    pub(crate) point: RoutePoint,
    pub(crate) object: u64,
    /// The lot under the object (`0x74BE50`).
    pub(crate) lot: Option<u64>,
    pub(crate) path_type: u32,
    pub(crate) options: RouteOptions,
    /// `0x81C880(0x1004)` of the primary bank.
    pub(crate) blocking: bool,
    /// Destination `+0x40`.
    pub(crate) reference: u64,
}

/// Answer of the slot test: `blocked` sends the candidate to the rejected
/// list; a nonzero `blocker` replaces the recorded blocking object.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SlotGoalVerdict {
    pub(crate) blocked: bool,
    pub(crate) blocker: u64,
}

/// Candidates of one slot array destination.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct SlotCandidates {
    pub(crate) accepted: Vec<RoutePoint>,
    pub(crate) rejected: Vec<RoutePoint>,
    /// The last named blocker, kept only when it exists with a Transform
    /// (`0x74B9B0`); `0x751FF0` reports it when no destination succeeds.
    pub(crate) blocker: Option<u64>,
}

/// `0x959060`: the world matrix of a rotation `q` and position `p`, rows
/// X, Y, Z and translation, built in the native lane order from `s = q·√2`.
pub(crate) fn object_matrix(q: [f32; 4], p: [f32; 4]) -> [[f32; 4]; 4] {
    // `0x1044818`.
    const SQRT_2: f32 = std::f32::consts::SQRT_2;
    let s = q.map(|lane| lane * SQRT_2);
    let a = s.map(|lane| -lane * lane + 0.5);
    // Diagonal sums `a.yzxx + a`: 1 − 2(x² + y²), 1 − 2(y² + z²), 1 − 2(z² + x²).
    let d = [a[1] + a[0], a[2] + a[1], a[0] + a[2]];
    let products = [s[1] * s[0], s[2] * s[1], s[0] * s[2]];
    let turns = [s[3] * s[2], s[3] * s[0], s[3] * s[1]];
    let sum: [f32; 3] = std::array::from_fn(|lane| turns[lane] + products[lane]);
    let difference: [f32; 3] = std::array::from_fn(|lane| products[lane] - turns[lane]);
    [
        [d[1], sum[0], difference[2], 0.0],
        [difference[0], d[2], sum[1], 0.0],
        [sum[2], difference[1], d[0], 0.0],
        [p[0], p[1], p[2], 1.0],
    ]
}

/// A row vector times a matrix, summed as `((y·M1 + x·M0) + z·M2) + w·M3`.
fn transform_row(row: [f32; 4], matrix: &[[f32; 4]; 4]) -> [f32; 4] {
    std::array::from_fn(|lane| {
        row[1] * matrix[1][lane]
            + row[0] * matrix[0][lane]
            + row[2] * matrix[2][lane]
            + row[3] * matrix[3][lane]
    })
}

/// `0x7596E0`: the candidates of a slot array destination.
pub(crate) fn generate<W: SearchWorld>(
    destination: &SlotDestination<'_>,
    path_type: u32,
    options: RouteOptions,
    world: &W,
) -> Result<SlotCandidates, Unsupported> {
    let mut out = SlotCandidates::default();
    let blocking = options.primary(SLOT_BLOCKING_OPTIONS);
    let object = destination.object;
    if destination.slots.is_empty() || !world.object_exists(object) || !world.has_slots(object)? {
        return Ok(out);
    }
    let Some((rotation, position)) = world.object_transform(object) else {
        return Ok(out);
    };
    let matrix = object_matrix(rotation, position);
    // `0x74BE50` of the object position names its lot; the level is unused.
    let lot = world.lot_at(position[0], position[2]);
    let mut blocker = 0;
    for &(slot_hash, slot_weight) in destination.slots {
        // `0x951420`; slots with flag bit 0 are skipped.
        let Some(local) = world.slot_matrix(object, slot_hash)? else {
            continue;
        };
        let facing = transform_row(local[2], &matrix);
        let [x, y, z, _] = transform_row(local[3], &matrix);
        let mut point = [x, y, z, z];
        if destination.snap {
            point = world.snap_slot_point(point, object, destination.slot_type)?;
        }
        if WATER_PATH_TYPES.contains(&(path_type & 0xCF00)) {
            point[1] = world.water_height();
        }
        let candidate = RoutePoint {
            position: point,
            facing,
            weight: slot_weight * destination.weight,
            level: world.point_level(point),
            slot_hash,
            tag: destination.tag,
            reason: 0,
        };
        let in_pool = match lot {
            Some(lot) => world.lot_point_in_pool(lot, point)?,
            None => false,
        };
        if in_pool {
            out.accepted.push(candidate);
            continue;
        }
        let verdict = world.check_slot_goal(&SlotGoalCheck {
            point: candidate,
            object,
            lot,
            path_type,
            options,
            blocking,
            reference: destination.reference,
        })?;
        if !verdict.blocked {
            out.accepted.push(candidate);
            continue;
        }
        if verdict.blocker != 0 {
            blocker = verdict.blocker;
        }
        out.rejected.push(candidate);
    }
    if out.accepted.is_empty()
        && blocker != 0
        && world.object_exists(blocker)
        && world.object_transform(blocker).is_some()
    {
        out.blocker = Some(blocker);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::goal_point::test_world::GoalWorld;
    use super::*;

    const IDENTITY: [[f32; 4]; 4] = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];

    fn slot(x: f32) -> [[f32; 4]; 4] {
        let mut matrix = IDENTITY;
        matrix[3] = [x, 0.5, 0.0, 1.0];
        matrix
    }

    #[test]
    fn the_object_matrix_matches_the_quaternion() {
        assert_eq!(object_matrix([0.0, 0.0, 0.0, 1.0], [1.0, 2.0, 3.0, 0.0]), {
            let mut matrix = IDENTITY;
            matrix[3] = [1.0, 2.0, 3.0, 1.0];
            matrix
        });
        // A quarter turn about +Y maps +X to −Z and +Z to +X.
        let half = std::f32::consts::FRAC_PI_4;
        let matrix = object_matrix([0.0, half.sin(), 0.0, half.cos()], [0.0; 4]);
        let x = transform_row([1.0, 0.0, 0.0, 0.0], &matrix);
        let z = transform_row([0.0, 0.0, 1.0, 0.0], &matrix);
        assert!(x[0].abs() < 1e-6 && (x[2] + 1.0).abs() < 1e-6);
        assert!((z[0] - 1.0).abs() < 1e-6 && z[2].abs() < 1e-6);
    }

    #[test]
    fn slots_are_accepted_in_pools_or_by_the_slot_test() {
        let world = GoalWorld {
            objects: vec![
                (5, [0.0, 0.0, 0.0, 1.0], [10.0, 1.0, 0.0, 0.0]),
                (6, [0.0, 0.0, 0.0, 1.0], [0.0; 4]),
            ],
            slots: vec![(1, slot(1.0)), (2, slot(-1.0)), (3, slot(2.0))],
            pool_beyond: Some(10.5),
            blocked: vec![(2, 6)],
            ..GoalWorld::default()
        };
        let slots = [(1, 2.0), (2, 1.0), (3, 0.5), (4, 1.0)];
        let destination = SlotDestination {
            tag: 3,
            weight: 4.0,
            slots: &slots,
            reference: 0,
            object: 5,
            slot_type: 0,
            snap: false,
        };
        let out = generate(&destination, 0, RouteOptions::default(), &world).unwrap();
        // Slots 1 and 3 lie in the pool beyond x = 10.5; slot 2 is blocked;
        // slot 4 does not exist.
        assert_eq!(*world.checks.borrow(), [2]);
        let accepted: Vec<_> = out
            .accepted
            .iter()
            .map(|point| (point.slot_hash, point.weight, point.position))
            .collect();
        assert_eq!(
            accepted,
            [
                (1, 8.0, [11.0, 1.5, 0.0, 0.0]),
                (3, 2.0, [12.0, 1.5, 0.0, 0.0])
            ]
        );
        assert_eq!(out.rejected.len(), 1);
        assert_eq!(out.rejected[0].tag, 3);
        assert_eq!(out.accepted[0].facing, [0.0, 0.0, 1.0, 0.0]);
        assert_eq!(out.blocker, None);

        // A water path type puts the points on the world water, and with
        // every slot blocked the blocker is recorded.
        let blocked = GoalWorld {
            blocked: vec![(1, 6), (2, 6), (3, 6)],
            pool_beyond: None,
            ..world
        };
        let out = generate(&destination, 0x4100, RouteOptions::default(), &blocked).unwrap();
        assert!(out.accepted.is_empty());
        assert!(out.rejected.iter().all(|point| point.position[1] == -1.5));
        assert_eq!(out.blocker, Some(6));
    }
}
