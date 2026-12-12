//! Ray casts through the records of the TS3W spatial index (`0x680F80`),
//! the core of the line-of-sight test `World_CanSeeObjectImpl`.
#![cfg_attr(not(test), allow(dead_code))]

mod overlap;

use super::shape_rays;

/// Local shape of an index record and its ray cast (slot 4 of the vtable).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Shape {
    /// Capsule vtable `0xFEFCF0`: `radius` at `+0x60`, `half_height` at `+0x64`.
    Capsule { radius: f32, half_height: f32 },
    /// Box vtable `0xFEFBD4`: half extents at `+0x60`.
    Box { half: [f32; 3] },
}

impl Shape {
    fn cast(self, origin: [f32; 3], direction: [f32; 3]) -> Option<f32> {
        match self {
            Self::Capsule {
                radius,
                half_height,
            } => shape_rays::capsule(origin, direction, radius, half_height),
            Self::Box { half } => shape_rays::cuboid(origin, direction, half),
        }
    }
}

/// One record of the index.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct IndexItem {
    /// World centre of the shape (`+0x10`).
    pub(super) center: [f32; 3],
    /// Rotation from local to world as `x, y, z, w` (`+0x20`).
    pub(super) rotation: [f32; 4],
    /// Squared bounding radius (`+0x30`).
    pub(super) bound_squared: f32,
    /// Kind and state flags (`+0x34`).
    pub(super) flags: u32,
    /// Flags (`+0x2C`) of the record's group and of each parent group.
    pub(super) groups: Vec<u32>,
    pub(super) shape: Shape,
}

/// `0x686B40` widens query kind `0x10`, the line-of-sight kind, to this mask.
pub(super) const LINE_OF_SIGHT_MASK: u32 = 0x8_ffff;
/// Added by `0x686FD0` when only enabled records may be hit.
pub(super) const ENABLED: u32 = 0x1_0000;

/// A record or group passes when its flags keep a bit of the mask below the
/// high half in addition to all of the mask's high bits.
fn admitted(flags: u32, mask: u32) -> bool {
    flags & mask > mask & 0xffff_0000
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[2] * b[2] + a[1] * b[1] + a[0] * b[0]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Rotates a world vector into the record's local frame.
fn to_local(rotation: [f32; 4], vector: [f32; 3]) -> [f32; 3] {
    let axis = [-rotation[0], -rotation[1], -rotation[2]];
    let twice = cross(axis, vector).map(|value| value * 2.0);
    let turn = cross(axis, twice);
    std::array::from_fn(|index| vector[index] + rotation[3] * twice[index] + turn[index])
}

/// Nearest record hit by a ray with a unit direction, as `0x680F80` scans a
/// node: the record's groups and the record itself must pass the mask, the
/// ray's line must pass inside the bounding sphere, and the shape's entry
/// distance must be positive and strictly below the best so far.
pub(super) fn cast(
    origin: [f32; 3],
    direction: [f32; 3],
    mask: u32,
    items: &[IndexItem],
) -> Option<(usize, f32)> {
    let mut best = (None, f32::MAX);
    for (index, item) in items.iter().enumerate() {
        if !item.groups.iter().all(|&group| admitted(group, mask)) || !admitted(item.flags, mask) {
            continue;
        }
        let relative: [f32; 3] = std::array::from_fn(|axis| origin[axis] - item.center[axis]);
        let along = dot(relative, direction);
        let off_line: [f32; 3] =
            std::array::from_fn(|axis| relative[axis] - along * direction[axis]);
        if dot(off_line, off_line) >= item.bound_squared {
            continue;
        }
        let Some(t) = item.shape.cast(
            to_local(item.rotation, relative),
            to_local(item.rotation, direction),
        ) else {
            continue;
        };
        if best.1 > t && t > 0.0 {
            best = (Some(index), t);
        }
    }
    best.0.map(|index| (index, best.1))
}

/// Nearest record on the segment from `eye` to `target`, with the hit point
/// (`0x686FD0`). The direction is normalised and the hit is kept only below
/// the full length. TS3W normalises with `rsqrtps` refined by two Newton
/// steps, which agrees with the exact reciprocal square root to the last
/// bits or so.
pub(super) fn segment(
    eye: [f32; 3],
    target: [f32; 3],
    mask: u32,
    items: &[IndexItem],
) -> Option<(usize, [f32; 3])> {
    let delta: [f32; 3] = std::array::from_fn(|axis| target[axis] - eye[axis]);
    if delta.iter().all(|value| value.abs() <= f32::EPSILON) {
        return None;
    }
    let inverse_length = 1.0 / dot(delta, delta).sqrt();
    let direction = delta.map(|value| value * inverse_length);
    let (index, t) = cast(eye, direction, mask, items)?;
    (t * inverse_length < 1.0).then(|| {
        (
            index,
            std::array::from_fn(|axis| direction[axis] * t + eye[axis]),
        )
    })
}

/// Record met by the sight line, as `0x789DD0` reads it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SightHit {
    pub(super) guid: u64,
    pub(super) point: [f32; 3],
    /// Record flags (`+0x34`): `0x4` wall, `0x10` window side, `0x2` floor.
    pub(super) flags: u32,
    /// The record's shape reports type `0x065BAD16` (slot 1 of its vtable).
    pub(super) floor_shape: bool,
}

/// The sight test met state that OpenHood does not reproduce yet.
#[derive(Debug, PartialEq)]
pub(super) struct Unsupported;

/// World behind a sight test: the index cast and the three ways through.
pub(super) trait SightWorld {
    /// First record between the two points (`0x686FD0` with kind `0x10`).
    fn cast(&mut self, eye: [f32; 3], target: [f32; 3]) -> Result<Option<SightHit>, Unsupported>;
    /// New eye behind a wall that a door lets the line through
    /// (`0xB12360`, `0xB08B20`, `0x784B50`), or `None`.
    fn through_door(
        &mut self,
        hit: &SightHit,
        eye: [f32; 3],
    ) -> Result<Option<[f32; 3]>, Unsupported>;
    /// New eye behind a window (`0xC68990`, `0xC6DE30`, `0xB01770`,
    /// `0xB12360`, `0x784B50`), or `None`.
    fn through_window(
        &mut self,
        hit: &SightHit,
        eye: [f32; 3],
    ) -> Result<Option<[f32; 3]>, Unsupported>;
    /// Floor tile at the point lets the line through (`0x789A80`).
    fn open_floor(&mut self, point: [f32; 3]) -> Result<bool, Unsupported>;
}

/// `0x106C770`: a pass this close to the target counts as seeing it.
const REACHED: f32 = 0.05;
/// `0xFF2A58`: step past a record the line passes through.
const STEP: f32 = 0.04;
/// OpenHood stops a line that keeps passing records; TS3W has no limit.
const MAX_PASSES: usize = 4096;

/// `0x789DD0` with an empty ignore list given by `World_CanSeeObjectImpl`:
/// the line must hit the target itself before its centre. Passing the
/// line through an ignored record, an open floor, and with `pass_through`
/// a door or a window, restarts it just beyond.
pub(super) fn can_see(
    world: &mut impl SightWorld,
    eye: [f32; 3],
    target: u64,
    target_center: [f32; 3],
    ignored: &[u64],
    pass_through: bool,
) -> Result<bool, Unsupported> {
    cast_to_object(world, eye, target, target_center, ignored, pass_through).map(|(seen, _)| seen)
}

/// Route goals also report the record that prevented reaching the target.
pub(super) fn cast_to_object(
    world: &mut impl SightWorld,
    mut eye: [f32; 3],
    target: u64,
    target_center: [f32; 3],
    ignored: &[u64],
    pass_through: bool,
) -> Result<(bool, u64), Unsupported> {
    for _ in 0..MAX_PASSES {
        let Some(hit) = world.cast(eye, target_center)? else {
            return Ok((false, 0));
        };
        if hit.guid == target {
            return Ok((true, 0));
        }
        let step_from_hit = |eye: &mut [f32; 3]| {
            let rest: [f32; 3] = std::array::from_fn(|axis| target_center[axis] - hit.point[axis]);
            let length = dot(rest, rest).sqrt();
            if REACHED > length {
                return true;
            }
            let scale = STEP / length;
            *eye = std::array::from_fn(|axis| scale * rest[axis] + hit.point[axis]);
            false
        };
        if ignored.contains(&hit.guid) {
            if step_from_hit(&mut eye) {
                return Ok((true, 0));
            }
            continue;
        }
        let passage = if pass_through && hit.flags & 0x4 != 0 {
            Some(world.through_door(&hit, eye)?)
        } else if pass_through && hit.flags & 0x10 != 0 {
            Some(world.through_window(&hit, eye)?)
        } else {
            None
        };
        match passage {
            Some(Some(next)) => eye = next,
            Some(None) => return Ok((false, hit.guid)),
            None => {
                if hit.flags & 0x2 == 0 || !hit.floor_shape || !world.open_floor(hit.point)? {
                    return Ok((false, hit.guid));
                }
                if step_from_hit(&mut eye) {
                    return Ok((true, 0));
                }
            }
        }
    }
    Err(Unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(
        center: [f32; 3],
        rotation: [f32; 4],
        bound_squared: f32,
        flags: u32,
        shape: Shape,
    ) -> IndexItem {
        IndexItem {
            center,
            rotation,
            bound_squared,
            flags,
            groups: Vec::new(),
            shape,
        }
    }

    type Ray = ([f32; 3], [f32; 3]);
    type Case = (Ray, Vec<IndexItem>, Option<(usize, f32)>);

    #[test]
    fn node_casts_match_the_original() {
        use std::f32::consts::FRAC_1_SQRT_2;
        // Results of the original node scan on these records, run in an x86
        // emulator with the original capsule and box vtables.
        let cases: Vec<Case> = vec![
            (
                ([5.0, 0.0, 0.0], [-1.0, 0.0, 0.0]),
                vec![item(
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0],
                    1.5625,
                    0x90040,
                    Shape::Capsule {
                        radius: 0.35,
                        half_height: 0.9,
                    },
                )],
                Some((0, 4.6500006)),
            ),
            (
                ([5.0, 0.5, 0.0], [-1.0, 0.0, 0.0]),
                vec![item(
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, FRAC_1_SQRT_2, FRAC_1_SQRT_2],
                    1.5625,
                    0x90040,
                    Shape::Capsule {
                        radius: 0.35,
                        half_height: 0.9,
                    },
                )],
                None,
            ),
            (
                ([0.0, 5.0, 0.8], [0.0, -1.0, 0.0]),
                vec![item(
                    [0.0, 0.0, 0.0],
                    [FRAC_1_SQRT_2, 0.0, 0.0, FRAC_1_SQRT_2],
                    1.5625,
                    0x90040,
                    Shape::Capsule {
                        radius: 0.35,
                        half_height: 0.9,
                    },
                )],
                Some((0, 4.650003)),
            ),
            (
                ([0.0, 5.0, 0.8], [0.0, -1.0, 0.0]),
                vec![item(
                    [0.0, 0.0, 0.0],
                    [-0.70710677, 0.0, 0.0, FRAC_1_SQRT_2],
                    1.5625,
                    0x90040,
                    Shape::Capsule {
                        radius: 0.35,
                        half_height: 0.9,
                    },
                )],
                Some((0, 4.6500006)),
            ),
            (
                ([5.0, 0.0, 0.6], [-1.0, 0.0, 0.0]),
                vec![item(
                    [0.0, 0.0, 0.0],
                    [0.0, FRAC_1_SQRT_2, 0.0, FRAC_1_SQRT_2],
                    1.3125,
                    0x90040,
                    Shape::Box {
                        half: [1.0, 0.5, 0.25],
                    },
                )],
                Some((0, 4.7500005)),
            ),
            (
                ([5.0, 0.0, 0.0], [-1.0, 0.0, 0.0]),
                vec![item(
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0],
                    1.5625,
                    0x10040,
                    Shape::Capsule {
                        radius: 0.35,
                        half_height: 0.9,
                    },
                )],
                None,
            ),
            (
                ([5.0, 0.0, 0.0], [-1.0, 0.0, 0.0]),
                vec![
                    item(
                        [0.0, 0.0, 0.0],
                        [0.0, 0.0, 0.0, 1.0],
                        1.5625,
                        0x90040,
                        Shape::Capsule {
                            radius: 0.35,
                            half_height: 0.9,
                        },
                    ),
                    item(
                        [2.0, 0.0, 0.0],
                        [0.0, 0.0, 0.0, 1.0],
                        1.5625,
                        0x90040,
                        Shape::Capsule {
                            radius: 0.35,
                            half_height: 0.9,
                        },
                    ),
                ],
                Some((1, 2.6499994)),
            ),
            (
                ([5.0, 0.0, 1.3], [-1.0, 0.0, 0.0]),
                vec![item(
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0],
                    1.5625,
                    0x90040,
                    Shape::Capsule {
                        radius: 0.35,
                        half_height: 0.9,
                    },
                )],
                None,
            ),
            (
                ([0.1, 0.0, 0.0], [1.0, 0.0, 0.0]),
                vec![item(
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0],
                    1.5625,
                    0x90040,
                    Shape::Capsule {
                        radius: 0.35,
                        half_height: 0.9,
                    },
                )],
                None,
            ),
            (
                ([-0.9, 5.0, 0.0], [0.0, -1.0, 0.0]),
                vec![item(
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, 0.38268343, 0.9238795],
                    1.5625,
                    0x90040,
                    Shape::Capsule {
                        radius: 0.35,
                        half_height: 0.9,
                    },
                )],
                Some((0, 4.1333547)),
            ),
            (
                ([0.9, 5.0, 0.0], [0.0, -1.0, 0.0]),
                vec![item(
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, 0.38268343, 0.9238795],
                    1.5625,
                    0x90040,
                    Shape::Capsule {
                        radius: 0.35,
                        half_height: 0.9,
                    },
                )],
                Some((0, 5.4061427)),
            ),
            (
                ([3.0, 0.4, 0.2], [-1.0, 0.0, 0.0]),
                vec![item(
                    [0.1, 0.05, -0.1],
                    [0.15529142, 0.20705524, 0.0, 0.9659258],
                    1.3125,
                    0x90040,
                    Shape::Box {
                        half: [1.0, 0.5, 0.25],
                    },
                )],
                Some((0, 2.6620193)),
            ),
            (
                ([0.3, 4.0, 0.2], [0.0, -1.0, 0.0]),
                vec![item(
                    [0.1, 0.05, -0.1],
                    [0.15529142, 0.20705524, 0.0, 0.9659258],
                    1.3125,
                    0x90040,
                    Shape::Box {
                        half: [1.0, 0.5, 0.25],
                    },
                )],
                Some((0, 3.5327365)),
            ),
            (
                ([0.2, 0.1, 3.0], [0.0, 0.0, -1.0]),
                vec![item(
                    [0.1, 0.05, -0.1],
                    [0.15529142, 0.20705524, 0.0, 0.9659258],
                    1.3125,
                    0x90040,
                    Shape::Box {
                        half: [1.0, 0.5, 0.25],
                    },
                )],
                Some((0, 2.8401923)),
            ),
            (
                ([2.0, 2.0, 2.0], [-0.57735, -0.57735, -0.57735]),
                vec![item(
                    [0.1, 0.05, -0.1],
                    [0.15529142, 0.20705524, 0.0, 0.9659258],
                    1.3125,
                    0x90040,
                    Shape::Box {
                        half: [1.0, 0.5, 0.25],
                    },
                )],
                Some((0, 3.1263125)),
            ),
        ];
        for (case, ((origin, direction), items, expected)) in cases.into_iter().enumerate() {
            let actual = cast(origin, direction, LINE_OF_SIGHT_MASK, &items);
            match (actual, expected) {
                (Some((a, t)), Some((e, u))) => {
                    assert_eq!(a, e, "case {case}");
                    assert!((t - u).abs() <= 1e-4, "case {case}: {t} != {u}");
                }
                _ => assert_eq!(actual, expected, "case {case}"),
            }
        }
    }

    #[test]
    fn hidden_groups_hide_their_records() {
        let mut capsule = item(
            [0.0; 3],
            [0.0, 0.0, 0.0, 1.0],
            1.5625,
            0x9_0040,
            Shape::Capsule {
                radius: 0.35,
                half_height: 0.9,
            },
        );
        let ray = ([5.0, 0.0, 0.0], [-1.0, 0.0, 0.0]);
        let mask = LINE_OF_SIGHT_MASK | ENABLED;
        capsule.groups = vec![0x9_ffff];
        assert!(cast(ray.0, ray.1, mask, std::slice::from_ref(&capsule)).is_some());
        capsule.groups = vec![0x9_ffff, 0x8_ffff];
        assert_eq!(cast(ray.0, ray.1, mask, &[capsule]), None);
    }
    struct Scripted {
        hits: Vec<Option<SightHit>>,
        door: Option<[f32; 3]>,
        floor: bool,
        eyes: Vec<[f32; 3]>,
    }

    impl SightWorld for Scripted {
        fn cast(&mut self, eye: [f32; 3], _: [f32; 3]) -> Result<Option<SightHit>, Unsupported> {
            self.eyes.push(eye);
            Ok(self.hits.remove(0))
        }
        fn through_door(
            &mut self,
            _: &SightHit,
            _: [f32; 3],
        ) -> Result<Option<[f32; 3]>, Unsupported> {
            Ok(self.door)
        }
        fn through_window(
            &mut self,
            _: &SightHit,
            _: [f32; 3],
        ) -> Result<Option<[f32; 3]>, Unsupported> {
            Err(Unsupported)
        }
        fn open_floor(&mut self, _: [f32; 3]) -> Result<bool, Unsupported> {
            Ok(self.floor)
        }
    }

    fn hit(guid: u64, point: [f32; 3], flags: u32) -> Option<SightHit> {
        Some(SightHit {
            guid,
            point,
            flags,
            floor_shape: flags & 0x2 != 0,
        })
    }

    fn scripted(hits: Vec<Option<SightHit>>) -> Scripted {
        Scripted {
            hits,
            door: None,
            floor: false,
            eyes: Vec::new(),
        }
    }

    #[test]
    fn a_route_records_only_an_obstacle_that_stops_the_ray() {
        let mut scene = scripted(vec![hit(7, [0.0, 0.0, 1.0], 0), hit(8, [0.0, 0.0, 1.5], 0)]);
        let target = [0., 0., 2.];
        assert_eq!(
            cast_to_object(&mut scene, [0.; 3], 9, target, &[7], false),
            Ok((false, 8))
        );
        assert_eq!(
            cast_to_object(&mut scripted(vec![None]), [0.; 3], 9, target, &[], false),
            Ok((false, 0))
        );
        let mut seen = scripted(vec![hit(9, [0.0, 0.0, 1.0], 0)]);
        assert_eq!(
            cast_to_object(&mut seen, [0.; 3], 9, target, &[], false),
            Ok((true, 0))
        );
    }

    #[test]
    fn the_line_must_reach_the_target_itself() {
        let center = [0.0, 1.0, 0.0];
        let mut world = scripted(vec![hit(7, [1.0, 1.0, 0.0], 0x40)]);
        assert_eq!(
            can_see(&mut world, [5.0, 1.0, 0.0], 7, center, &[], true),
            Ok(true)
        );
        let mut world = scripted(vec![None]);
        assert_eq!(
            can_see(&mut world, [0.0, 1.5, 0.0], 7, center, &[], true),
            Ok(false)
        );
        let mut world = scripted(vec![hit(9, [3.0, 1.0, 0.0], 0x40)]);
        assert_eq!(
            can_see(&mut world, [5.0, 1.0, 0.0], 7, center, &[], true),
            Ok(false)
        );
    }

    #[test]
    fn passes_restart_just_beyond_the_record() {
        let center = [0.0, 1.0, 0.0];
        let mut world = scripted(vec![
            hit(9, [3.0, 1.0, 0.0], 0x40),
            hit(7, [1.0, 1.0, 0.0], 0x40),
        ]);
        assert_eq!(
            can_see(&mut world, [5.0, 1.0, 0.0], 7, center, &[9], false),
            Ok(true)
        );
        assert_eq!(world.eyes[1], [2.96, 1.0, 0.0]);
        let mut world = scripted(vec![hit(9, [0.03, 1.0, 0.0], 0x40)]);
        assert_eq!(
            can_see(&mut world, [5.0, 1.0, 0.0], 7, center, &[9], false),
            Ok(true)
        );

        let floor = || hit(3, [0.0, 2.0, 0.0], 0x2);
        let mut world = scripted(vec![floor(), hit(7, [0.0, 1.5, 0.0], 0x40)]);
        world.floor = true;
        assert_eq!(
            can_see(&mut world, [0.0, 3.0, 0.0], 7, center, &[], false),
            Ok(true)
        );
        let mut world = scripted(vec![floor()]);
        assert_eq!(
            can_see(&mut world, [0.0, 3.0, 0.0], 7, center, &[], false),
            Ok(false)
        );
    }

    #[test]
    fn doors_and_windows_pass_only_when_asked() {
        let center = [0.0, 1.0, 0.0];
        let wall = || hit(4, [3.0, 1.0, 0.0], 0x4);
        let mut world = scripted(vec![wall(), hit(7, [1.0, 1.0, 0.0], 0x40)]);
        world.door = Some([2.5, 1.0, 0.0]);
        assert_eq!(
            can_see(&mut world, [5.0, 1.0, 0.0], 7, center, &[], true),
            Ok(true)
        );
        assert_eq!(world.eyes[1], [2.5, 1.0, 0.0]);
        let mut world = scripted(vec![wall()]);
        world.door = Some([2.5, 1.0, 0.0]);
        assert_eq!(
            can_see(&mut world, [5.0, 1.0, 0.0], 7, center, &[], false),
            Ok(false)
        );
        let mut world = scripted(vec![hit(5, [3.0, 1.0, 0.0], 0x10)]);
        assert_eq!(
            can_see(&mut world, [5.0, 1.0, 0.0], 7, center, &[], true),
            Err(Unsupported)
        );
    }

    #[test]
    fn segments_stop_short_of_the_target() {
        let capsule = item(
            [0.0; 3],
            [0.0, 0.0, 0.0, 1.0],
            1.5625,
            0x9_0040,
            Shape::Capsule {
                radius: 0.35,
                half_height: 0.9,
            },
        );
        let items = [capsule];
        let mask = LINE_OF_SIGHT_MASK | ENABLED;
        let (index, point) = segment([5.0, 0.0, 0.0], [0.0; 3], mask, &items).unwrap();
        assert_eq!(index, 0);
        assert!((point[0] - 0.35).abs() < 1e-5);
        assert_eq!(
            segment([5.0, 0.0, 0.0], [0.4, 0.0, 0.0], mask, &items),
            None
        );
        // A sim's eyes look down at its own centre from inside its capsule.
        assert_eq!(segment([0.0, 0.79, 0.01], [0.0; 3], mask, &items), None);
    }
}
