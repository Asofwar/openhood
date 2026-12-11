//! Ray casts through the records of the TS3W spatial index (`0x680F80`),
//! the core of the line-of-sight test `World_CanSeeObjectImpl`.
#![cfg_attr(not(test), allow(dead_code))]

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
}
