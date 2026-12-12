//! Physics bodies that objects place in the TS3W spatial index
//! (`0x94E120`), the records most sight lines meet.
#![cfg_attr(not(test), allow(dead_code))]

use super::line_of_sight::{IndexItem, Shape};
use super::{HUMAN_CAPSULE_RADIUS as HUMAN_RADIUS, HUMAN_HALF_HEIGHT};
/// Kind of a Sim's body.
const SIM_KIND: u32 = 0x40;
/// Kind of a model box; objects with a Steering component use `0x20`.
const MODEL_KIND: u32 = 0x10;
const STEERING_MODEL_KIND: u32 = 0x20;
/// Set from bit 0 of the VisualState flags (`0x94DE15`).
const ENABLED: u32 = 0x1_0000;
/// Set from the Physics component's line-of-sight flag (`0x94DDA3`).
const VISIBLE_FOR_LOS: u32 = 0x8_0000;

/// What `0x94E120` builds a body from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum BodySource {
    /// Sim component of a human.
    Human,
    /// Model component bounds read from its VPXY as minimum and maximum.
    Model {
        bounds: [[f32; 3]; 2],
        steering: bool,
    },
    /// Sim component of a non-human species: the species box from the CAS
    /// Species Definitions, as its local centre and half extents.
    Species { centre: [f32; 3], half: [f32; 3] },
}

/// World transform and flags of the object that owns the body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BodyState {
    pub(super) position: [f32; 3],
    /// Rotation as `x, y, z, w`.
    pub(super) rotation: [f32; 4],
    /// VisualState flag bit 0; objects without VisualState count as shown.
    pub(super) shown: bool,
    pub(super) visible_for_los: bool,
}

/// Rotates a local vector by a unit quaternion as `0x94DBA0` does.
fn rotate(rotation: [f32; 4], vector: [f32; 3]) -> [f32; 3] {
    let axis = [rotation[0], rotation[1], rotation[2]];
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let first = cross(axis, vector);
    let twisted: [f32; 3] = std::array::from_fn(|i| first[i] + rotation[3] * vector[i]);
    let second = cross(axis, twisted);
    std::array::from_fn(|i| second[i] * 2.0 + vector[i])
}

/// Unit quaternion `x, y, z, w` of a rotation given by its world axes.
pub(super) fn rotation_from_axes(x: [f32; 3], y: [f32; 3], z: [f32; 3]) -> [f32; 4] {
    // Columns of the rotation are the local axes in world space.
    let (m00, m11, m22) = (x[0], y[1], z[2]);
    let trace = m00 + m11 + m22;
    let quaternion = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [
            (y[2] - z[1]) / s,
            (z[0] - x[2]) / s,
            (x[1] - y[0]) / s,
            s / 4.0,
        ]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [
            s / 4.0,
            (y[0] + x[1]) / s,
            (z[0] + x[2]) / s,
            (y[2] - z[1]) / s,
        ]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [
            (y[0] + x[1]) / s,
            s / 4.0,
            (z[1] + y[2]) / s,
            (z[0] - x[2]) / s,
        ]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [
            (z[0] + x[2]) / s,
            (z[1] + y[2]) / s,
            s / 4.0,
            (x[1] - y[0]) / s,
        ]
    };
    let length = quaternion
        .iter()
        .map(|value| value * value)
        .sum::<f32>()
        .sqrt();
    quaternion.map(|value| value / length)
}

fn squared_length(vector: [f32; 3]) -> f32 {
    vector[2] * vector[2] + vector[1] * vector[1] + vector[0] * vector[0]
}

/// The record TS3W keeps for an object's body, or `None` when the model's
/// box is empty in every axis.
pub(super) fn body(source: BodySource, state: BodyState) -> Option<IndexItem> {
    let (shape, offset, bound_squared, kind) = match source {
        BodySource::Human => {
            let reach = HUMAN_RADIUS + HUMAN_HALF_HEIGHT;
            (
                Shape::Capsule {
                    radius: HUMAN_RADIUS,
                    half_height: HUMAN_HALF_HEIGHT,
                },
                [0.0, HUMAN_HALF_HEIGHT, 0.0],
                reach * reach,
                SIM_KIND,
            )
        }
        BodySource::Model { bounds, steering } => {
            let [low, high] = bounds;
            let size: [f32; 3] = std::array::from_fn(|axis| high[axis] - low[axis]);
            if size.iter().all(|value| value.abs() <= f32::EPSILON) {
                return None;
            }
            let half = size.map(|value| value * 0.5);
            (
                Shape::Box { half },
                std::array::from_fn(|axis| (low[axis] + high[axis]) * 0.5),
                squared_length(half),
                if steering {
                    STEERING_MODEL_KIND
                } else {
                    MODEL_KIND
                },
            )
        }
        BodySource::Species { centre, half } => {
            (Shape::Box { half }, centre, squared_length(half), SIM_KIND)
        }
    };
    let turned = rotate(state.rotation, offset);
    let flags = kind
        | if state.shown { ENABLED } else { 0 }
        | if state.visible_for_los {
            VISIBLE_FOR_LOS
        } else {
            0
        };
    Some(IndexItem {
        center: std::array::from_fn(|axis| turned[axis] + state.position[axis]),
        rotation: state.rotation,
        bound_squared,
        flags,
        groups: Vec::new(),
        shape,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_1_SQRT_2;

    fn state(rotation: [f32; 4]) -> BodyState {
        BodyState {
            position: [10.0, 2.0, 20.0],
            rotation,
            shown: true,
            visible_for_los: true,
        }
    }

    #[test]
    fn humans_stand_in_a_capsule_above_their_feet() {
        let item = body(BodySource::Human, state([0.0, 0.0, 0.0, 1.0])).unwrap();
        assert_eq!(item.center, [10.0, 2.9, 20.0]);
        assert_eq!(item.bound_squared, 1.5625);
        assert_eq!(item.flags, 0x9_0040);
        assert_eq!(
            item.shape,
            Shape::Capsule {
                radius: 0.35,
                half_height: 0.9
            }
        );
    }

    #[test]
    fn species_boxes_turn_their_local_centre_with_the_sim() {
        let source = BodySource::Species {
            centre: [0.0, 0.25, -0.0375],
            half: [0.1, 0.25, 0.2625],
        };
        // Half a turn about Y moves the centre to the other side.
        let item = body(source, state([0.0, 1.0, 0.0, 0.0])).unwrap();
        assert_eq!(item.center, [10.0, 2.25, 20.0 + 0.0375]);
        assert_eq!(item.flags & 0xFF, 0x40);
        assert_eq!(
            item.shape,
            Shape::Box {
                half: [0.1, 0.25, 0.2625]
            }
        );
    }

    #[test]
    fn only_shown_bodies_are_enabled_for_queries_and_sight() {
        // `shown` is the object's `query_visible`: bit 0 of its VisualState,
        // or set when it has no VisualState component.
        let source = BodySource::Model {
            bounds: [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0]],
            steering: false,
        };
        let shown = body(source, state([0.0, 0.0, 0.0, 1.0])).unwrap();
        assert_eq!(shown.flags & ENABLED, ENABLED);
        let hidden = body(
            source,
            BodyState {
                shown: false,
                ..state([0.0, 0.0, 0.0, 1.0])
            },
        )
        .unwrap();
        assert_eq!(hidden.flags & ENABLED, 0);
    }

    #[test]
    fn models_fill_their_turned_bounds() {
        let quarter_turn = [0.0, FRAC_1_SQRT_2, 0.0, FRAC_1_SQRT_2];
        let source = BodySource::Model {
            bounds: [[0.0, 0.0, -0.5], [2.0, 1.0, 0.5]],
            steering: false,
        };
        let item = body(source, state(quarter_turn)).unwrap();
        // A quarter turn about Y carries local +X to world -Z.
        assert!((item.center[0] - 10.0).abs() < 1e-6);
        assert!((item.center[1] - 2.5).abs() < 1e-6);
        assert!((item.center[2] - 19.0).abs() < 1e-6);
        assert_eq!(
            item.shape,
            Shape::Box {
                half: [1.0, 0.5, 0.5]
            }
        );
        assert_eq!(item.bound_squared, 1.5);
        assert_eq!(item.flags, 0x9_0010);

        let mut hidden = state([0.0, 0.0, 0.0, 1.0]);
        hidden.shown = false;
        hidden.visible_for_los = false;
        let steering = BodySource::Model {
            bounds: [[0.0; 3], [1.0; 3]],
            steering: true,
        };
        assert_eq!(body(steering, hidden).unwrap().flags, 0x20);
    }

    #[test]
    fn axes_give_the_quaternion_that_turns_them() {
        let turns = [
            [0.0, 0.0, 0.0, 1.0],
            [0.0, FRAC_1_SQRT_2, 0.0, FRAC_1_SQRT_2],
            [0.0, 1.0, 0.0, 0.0],
            [FRAC_1_SQRT_2, 0.0, 0.0, FRAC_1_SQRT_2],
            [0.5, 0.5, 0.5, 0.5],
            [0.0, 0.0, 1.0, 0.0],
        ];
        for rotation in turns {
            let axes =
                [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|a| rotate(rotation, a));
            let found = rotation_from_axes(axes[0], axes[1], axes[2]);
            let sign = if found[3] * rotation[3] + found[1] * rotation[1] < 0.0 {
                -1.0
            } else {
                1.0
            };
            for (a, b) in found.iter().zip(rotation) {
                assert!((a * sign - b).abs() < 1e-6, "{found:?} != {rotation:?}");
            }
        }
    }

    #[test]
    fn empty_bounds_make_no_body() {
        let source = BodySource::Model {
            bounds: [[0.5; 3], [0.5; 3]],
            steering: false,
        };
        assert_eq!(body(source, state([0.0, 0.0, 0.0, 1.0])), None);
    }
}
