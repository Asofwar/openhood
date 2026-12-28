//! Fit a sampled pose to the ground under it: a diver along the sea floor, an
//! animal on a hill, and the rider an animal carries.
//!
//! Angles are in radians and positive downhill. See `docs/slope-pose.md`.

use anyhow::{ensure, Result};
use glam::{Mat3, Quat, Vec3};

use crate::{Skeleton, Transform};

/// The slopes at which the bends of a body are authored.
const STEEP: f32 = 30.;
const GENTLE: f32 = 15.;
/// A body bends for slopes from 20 degrees uphill to 30 degrees downhill.
const BEND_LIMITS: [f32; 2] = [-20., 30.];

/// Who stands on the ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body {
    /// A human that dives. It lies along its way.
    Diver,
    /// An animal on four legs.
    Animal,
    /// A human on the back of an animal. It only bends.
    Rider,
}

/// The ground around a body as four heights at the corners of a rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Footing {
    /// The right, up and forward axes of the body in the world.
    pub axes: [[f32; 3]; 3],
    /// Offsets of the front and the back edge along the way of the body.
    pub reach: [f32; 2],
    /// Half the width of the rectangle.
    pub side: f32,
}

impl Footing {
    fn level_axes(&self) -> [Vec3; 3] {
        let [right, up, forward] = self.axes.map(Vec3::from_array);
        [
            right.with_y(0.).normalize_or_zero(),
            Vec3::new(0., up.y, 0.).normalize_or_zero(),
            forward.with_y(0.).normalize_or_zero(),
        ]
    }

    /// World X and Z of the corners, relative to the body.
    pub fn corners(&self) -> [[f32; 2]; 4] {
        let [right, _, forward] = self.level_axes();
        let [front, back] = self.reach;
        [
            (front, self.side),
            (front, -self.side),
            (back, self.side),
            (back, -self.side),
        ]
        .map(|(along, aside)| {
            let point = forward * along + right * aside;
            [point.x, point.z]
        })
    }

    /// The normal of the ground in the world. A corner without a ground makes
    /// it level.
    pub fn normal(&self, heights: Option<[f32; 4]>) -> Vec3 {
        heights
            .and_then(|heights| plane(self.corners(), heights))
            .unwrap_or(Vec3::Y)
    }

    /// The pitch of the ground with this normal against the body. As in the original, the way along the ground shortens
    /// with the slope, so a hill of 30 degrees turns a body by 26.6.
    pub fn pitch(&self, normal: Vec3) -> f32 {
        let [_, _, forward] = self.level_axes();
        let right = normal.cross(forward);
        let along = right.cross(normal);
        let body = Mat3::from_cols_array_2d(&self.axes).inverse();
        downhill(body * normal, body * along)
    }

    /// The pitch of the body itself.
    pub fn own_pitch(&self) -> f32 {
        let level = self.level_axes();
        let level = Mat3::from_cols(level[0], level[1], level[2]).inverse();
        let [_, up, forward] = self.axes.map(|axis| level * Vec3::from_array(axis));
        downhill(up, forward)
    }
}

/// Positive when the way leads down.
fn downhill(up: Vec3, along: Vec3) -> f32 {
    let angle = -along.y.atan2(up.y);
    if angle.is_finite() {
        angle
    } else {
        0.
    }
}

/// The normal of the plane closest in height to the corners.
fn plane(corners: [[f32; 2]; 4], heights: [f32; 4]) -> Option<Vec3> {
    let mean = |values: [f32; 4]| values.iter().sum::<f32>() / 4.;
    let middle = [
        mean(corners.map(|c| c[0])),
        mean(heights),
        mean(corners.map(|c| c[1])),
    ];
    let [mut xx, mut xz, mut zz, mut xy, mut zy] = [0.; 5];
    for ([x, z], y) in corners.into_iter().zip(heights) {
        let [x, y, z] = [x - middle[0], y - middle[1], z - middle[2]];
        xx += x * x;
        xz += x * z;
        zz += z * z;
        xy += x * y;
        zy += z * y;
    }
    let area = xx * zz - xz * xz;
    let slope = [(xy * zz - zy * xz) / area, (zy * xx - xy * xz) / area];
    (area.abs() > f32::EPSILON && slope.iter().all(|s| s.is_finite()))
        .then(|| Vec3::new(-slope[0], 1., -slope[1]).normalize())
}

/// How a body stands on the ground now. Keep it from frame to frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Slope {
    /// The turn of the whole body.
    pub turn: f32,
    /// The turn with the pitch the body has by itself.
    pub total: f32,
    /// How far an animal moves down, in the space of its model.
    pub sink: Vec3,
}

impl Slope {
    /// Turn towards the pitch of the ground, at most `rate` radians a second.
    #[must_use]
    pub fn follow(self, pitch: f32, own: f32, rate: f32, elapsed: f32) -> Self {
        let step = rate * elapsed;
        let turn = self.turn + (pitch - self.turn).clamp(-step, step);
        Self {
            turn,
            total: turn + own,
            sink: Vec3::ZERO,
        }
    }

    /// Bring the upright legs of a turned animal back to the ground: its hips
    /// are `legs` above it. As in the original, `normal` stays in the space of
    /// the world, whichever way the animal faces.
    #[must_use]
    pub fn on_legs(self, legs: f32, normal: Vec3) -> Self {
        let slope = self.limited();
        Self {
            sink: Quat::from_rotation_x(-slope) * normal * (legs * (slope.cos() - 1.)),
            ..self
        }
    }

    fn limited(self) -> f32 {
        let [up, down] = BEND_LIMITS.map(f32::to_radians);
        self.total.clamp(up, down)
    }

    /// Turn and bend a freshly sampled pose. Joints the skeleton lacks are
    /// left out.
    pub fn apply(self, body: Body, skeleton: &Skeleton, local: &mut [Transform]) -> Result<()> {
        ensure!(
            local.len() == skeleton.joints().len(),
            "wrong number of local transforms"
        );
        ensure!(
            self.turn.is_finite() && self.total.is_finite() && self.sink.is_finite(),
            "invalid slope {self:?}"
        );
        let slot = |name| skeleton.joints().iter().position(|j| j.name == name);
        // Every bend starts from the pose before the turn and the other bends.
        let bends: Vec<_> = self
            .bends(body)
            .into_iter()
            .filter_map(|bend| {
                let slot = slot(bend.joint)?;
                let to_joint = skeleton.model_rotation(local, slot).conjugate();
                Some((slot, to_joint, bend))
            })
            .collect();
        // An animal turns about its place on the ground, the first joint.
        let root = match body {
            Body::Diver => slot("b__ROOT_bind__"),
            Body::Animal => Some(0),
            Body::Rider => None,
        };
        if let Some(root) = root.and_then(|root| local.get_mut(root)) {
            rotate(root, Quat::from_rotation_x(self.turn));
            root.translation += self.sink;
        }
        for (slot, to_joint, bend) in bends {
            let axis = to_joint * body.bend_axis();
            rotate(
                &mut local[slot],
                Quat::from_axis_angle(axis.normalize(), bend.angle),
            );
            local[slot].translation += to_joint * bend.shift;
        }
        Ok(())
    }

    fn bends(self, body: Body) -> Vec<Bend> {
        if body != Body::Animal {
            // A rider bends for any slope: the table ends by itself.
            let slope = if body == Body::Diver {
                self.limited()
            } else {
                self.total
            };
            return [
                ("b__Neck__", [-0.1745, -0.0873, 0., 0.]),
                ("b__Head__", [-0.2792, -0.1396, -0.0873, -0.1745]),
                ("b__Spine0__", [0.3772, 0.1886, -0.1119, -0.2238]),
                ("b__Spine1__", [0.2801, 0.1401, 0.1089, 0.2178]),
            ]
            .map(|(joint, table)| Bend::new(joint, between(table, slope)))
            .into();
        }
        let slope = self.limited();
        // The legs stay upright under the turned body.
        let mut bends: Vec<_> = [
            "b__R_UpperArm__",
            "b__L_UpperArm__",
            "b__R_Thigh__",
            "b__L_Thigh__",
        ]
        .map(|joint| Bend::new(joint, -slope))
        .into();
        // So does the rider, whose place also moves to the middle of the back.
        let steep = STEEP.to_radians();
        let shift = Vec3::new(
            0.,
            between([-0.14, -0.04, 0.08, 0.12], slope),
            between([-0.86, -0.05, 0.09, 0.12], slope),
        );
        bends.extend(["b__L_Spine3_slot", "b__R_Spine3_slot"].map(|joint| Bend {
            joint,
            angle: (-self.total).clamp(-steep, steep),
            shift,
        }));
        bends.extend(
            [
                ("b__Neck0__", [0.1966, 0.0983, -0.0855, -0.171]),
                ("b__Neck1__", [0., 0., -0.0524, -0.1047]),
                ("b__Head__", [0.1473, 0.0737, -0.0524, -0.1047]),
                ("b__Tail0__", [0.1905, 0.096, -0.0873, -0.1745]),
                ("b__Tail2__", [0.2011, 0.096, -0.096, -0.192]),
            ]
            .map(|(joint, table)| Bend::new(joint, between(table, slope))),
        );
        bends
    }
}

impl Body {
    /// The model axis the joints bend about. The original turns the joints of
    /// a human about the way it faces and those of an animal across it.
    fn bend_axis(self) -> Vec3 {
        match self {
            Self::Animal => Vec3::X,
            Self::Diver | Self::Rider => Vec3::NEG_Z,
        }
    }
}

struct Bend {
    joint: &'static str,
    angle: f32,
    shift: Vec3,
}

impl Bend {
    fn new(joint: &'static str, angle: f32) -> Self {
        Self {
            joint,
            angle,
            shift: Vec3::ZERO,
        }
    }
}

fn rotate(joint: &mut Transform, turn: Quat) {
    joint.rotation = (turn * joint.rotation).normalize();
}

/// Values authored for 30 and 15 degrees uphill, then 15 and 30 downhill. A
/// level ground bends nothing.
fn between([steep_up, up, down, steep_down]: [f32; 4], slope: f32) -> f32 {
    let steps = (slope.to_degrees() / GENTLE).clamp(-2., 2.);
    let mix = |from: f32, to: f32, share: f32| from + (to - from) * share;
    if steps < -1. {
        mix(up, steep_up, -1. - steps)
    } else if steps < 0. {
        mix(0., up, -steps)
    } else if steps < 1. {
        mix(0., down, steps)
    } else {
        mix(down, steep_down, steps - 1.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEVEL: [[f32; 3]; 3] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

    fn footing(axes: [[f32; 3]; 3]) -> Footing {
        Footing {
            axes,
            reach: [1., -1.4],
            side: 0.5,
        }
    }

    fn heights(footing: &Footing, slope: [f32; 2]) -> Option<[f32; 4]> {
        Some(
            footing
                .corners()
                .map(|[x, z]| 7. + slope[0] * x + slope[1] * z),
        )
    }

    fn pitch(footing: &Footing, slope: [f32; 2]) -> f32 {
        footing.pitch(footing.normal(heights(footing, slope)))
    }

    fn assert_near(found: f32, wanted: f32) {
        assert!((found - wanted).abs() < 1e-4, "{found} {wanted}");
    }

    #[test]
    fn the_pitch_follows_the_ground_ahead_and_not_beside() {
        let north = footing(LEVEL);
        assert_near(north.corners()[1][0], -0.5);
        assert_near(north.corners()[2][1], -1.4);
        let hill = 30f32.to_radians().tan();
        let steep = 0.5f32.atan();
        assert_near(pitch(&north, [0., -hill]), steep);
        assert_near(pitch(&north, [0., hill]), -steep);
        assert_near(pitch(&north, [0.7, 0.]), 0.);
        // The same hill for a body that faces along X.
        let east = footing([[0., 0., -1.], [0., 1., 0.], [1., 0., 0.]]);
        assert_near(pitch(&east, [hill, 0.]), -steep);
        assert_near(north.pitch(north.normal(None)), 0.);
        assert_near(north.own_pitch(), 0.);
    }

    #[test]
    fn a_pitched_body_only_makes_up_the_rest() {
        let (sin, cos) = 0.2f32.sin_cos();
        // It already looks 0.2 downhill.
        let diving = footing([[1., 0., 0.], [0., cos, sin], [0., -sin, cos]]);
        assert_near(diving.own_pitch(), 0.2);
        assert_near(
            pitch(&diving, [0., -(0.5f32.tan())]),
            (0.5f32.cos() * 0.3f32.tan()).atan(),
        );
        assert_near(diving.pitch(diving.normal(None)), -0.2);
    }

    #[test]
    fn the_turn_is_limited_in_time() {
        let slope = Slope::default().follow(1., 0.25, 0.5, 0.5);
        assert_eq!((slope.turn, slope.total), (0.25, 0.5));
        let slope = slope.follow(1., 0., 100., 0.1);
        assert_eq!(slope.turn, 1.);
        assert_eq!(slope.follow(-1., 0., 0.5, 0.).turn, 1.);
    }

    #[test]
    fn bends_follow_their_table_between_the_authored_slopes() {
        let table = [4., 2., -1., -3.];
        for (degrees, wanted) in [
            (-40., 4.),
            (-30., 4.),
            (-22.5, 3.),
            (-15., 2.),
            (-7.5, 1.),
            (0., 0.),
            (7.5, -0.5),
            (15., -1.),
            (22.5, -2.),
            (90., -3.),
        ] {
            assert_near(between(table, f32::to_radians(degrees)), wanted);
        }
    }

    fn skeleton() -> Skeleton {
        Skeleton::from_json(
            br#"{"version":1,"joints":[
                {"id":1,"name":"b__ROOT__"},
                {"id":2,"name":"b__ROOT_bind__","parent":1,"rest":{"translation":[0,1,0]}},
                {"id":3,"name":"b__R_Thigh__","parent":2,"rest":{"translation":[0,0,-1]}},
                {"id":4,"name":"foot","parent":3,"rest":{"translation":[0,-1,0]}},
                {"id":5,"name":"b__Head__","parent":2,"rest":{"translation":[0,0,1]}},
                {"id":6,"name":"b__L_Spine3_slot","parent":2}
            ]}"#,
        )
        .unwrap()
    }

    fn posed(body: Body, slope: Slope) -> Result<Vec<Vec3>> {
        let skeleton = skeleton();
        let mut local: Vec<_> = skeleton.joints().iter().map(|j| j.rest).collect();
        slope.apply(body, &skeleton, &mut local)?;
        let pose = skeleton.evaluate(&local)?;
        Ok(pose.world().iter().map(|m| m.w_axis.truncate()).collect())
    }

    #[test]
    fn a_diver_lies_along_the_slope() -> Result<()> {
        let slope = Slope {
            turn: 0.6,
            total: 0.6,
            ..Default::default()
        };
        let points = posed(Body::Diver, slope)?;
        // The head goes down and the feet, a stiff part of the body, go up.
        assert_near(points[4].y, 1. - 0.6f32.sin());
        assert_near(points[2].y, 1. + 0.6f32.sin());
        assert_near((points[3] - points[2]).z, -(0.6f32.sin()));
        assert!(slope.apply(Body::Diver, &skeleton(), &mut []).is_err());
        Ok(())
    }

    #[test]
    fn the_legs_of_an_animal_stay_upright_and_a_rider_does_not_turn() -> Result<()> {
        let slope = Slope {
            turn: 0.3,
            total: 0.3,
            ..Default::default()
        };
        let points = posed(Body::Animal, slope)?;
        assert_near(points[2].y, 0.3f32.cos() + 0.3f32.sin());
        assert_near((points[3] - points[2]).z, 0.);
        assert_near((points[3] - points[2]).y, -1.);
        // The place of a rider moves forward on a way down.
        assert!((points[5] - points[1]).length() > 0.05);
        let rest = posed(Body::Animal, Slope::default())?;
        assert_eq!(posed(Body::Rider, slope)?[2], rest[2]);
        Ok(())
    }

    /// As in the installed rigs, the pelvis lies behind and above the origin,
    /// which is the first joint.
    #[test]
    fn the_hooves_of_an_animal_stay_on_the_slope_under_it() -> Result<()> {
        const LEGS: f32 = 1.4;
        let skeleton = Skeleton::from_json(
            br#"{"version":1,"joints":[
                {"id":1,"name":"b__ROOT__"},
                {"id":2,"name":"b__ROOT_bind__","parent":1,"rest":{"translation":[0,1.4,-0.9]}},
                {"id":3,"name":"b__L_Thigh__","parent":2},
                {"id":4,"name":"back","parent":3,"rest":{"translation":[0,-1.4,0]}},
                {"id":5,"name":"b__L_UpperArm__","parent":2,"rest":{"translation":[0,0,1.5]}},
                {"id":6,"name":"front","parent":5,"rest":{"translation":[0,-1.4,0]}}
            ]}"#,
        )?;
        let footing = footing(LEVEL);
        for degrees in [-15f32, 0., 10., 20.] {
            let fall = -degrees.to_radians().tan();
            let normal = footing.normal(heights(&footing, [0., fall]));
            let slope = Slope::default()
                .follow(footing.pitch(normal), footing.own_pitch(), 100., 1.)
                .on_legs(LEGS, normal);
            let mut local: Vec<_> = skeleton.joints().iter().map(|j| j.rest).collect();
            slope.apply(Body::Animal, &skeleton, &mut local)?;
            let pose = skeleton.evaluate(&local)?;
            for hoof in [3, 5] {
                let hoof = pose.world()[hoof].w_axis;
                let above = hoof.y - fall * hoof.z;
                assert!(above.abs() < 0.04, "{degrees} {above}");
            }
        }
        Ok(())
    }

    #[test]
    fn an_animal_sinks_along_the_normal_of_the_world() {
        let slope = Slope::default().follow(0.3, 0., 100., 1.);
        let depth = 2. * (1. - 0.3f32.cos());
        let (sin, cos) = 0.3f32.sin_cos();
        // It faces the way down along Z, and the other way round.
        let sink = slope.on_legs(2., Vec3::new(0., cos, sin)).sink;
        assert!(sink.abs_diff_eq(Vec3::new(0., -depth, 0.), 1e-6), "{sink}");
        let (sin2, cos2) = 0.6f32.sin_cos();
        let sink = slope.on_legs(2., Vec3::new(0., cos, -sin)).sink;
        let wanted = Vec3::new(0., -cos2, sin2) * depth;
        assert!(sink.abs_diff_eq(wanted, 1e-6), "{sink}");
        assert_eq!(Slope::default().on_legs(2., Vec3::Y), Slope::default());
        // A steeper way sinks it no further than 30 degrees.
        let steep = Slope::default().follow(1., 0., 100., 1.);
        let depth = steep.on_legs(2., Vec3::Y).sink.length();
        assert_near(depth, 2. * (1. - 30f32.to_radians().cos()));
    }
}
