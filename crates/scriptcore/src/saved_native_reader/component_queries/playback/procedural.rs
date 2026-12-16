//! Procedural motion replaces the root translation with a constant
//! velocity along the requested segment. The clip still drives the pose.
use super::{
    dispatch_finished, key_from_bytes, record_unimplemented, with_components, Actor, Known,
};
use crate::saved_native_reader::{motion, route_animation, Reader};

pub(super) const ENTRY: &str = "Animation_PlayProcedurallyMotionAccumulatedAnimation";
type Vector = [f32; 3];

fn length([x, y, z]: Vector) -> f32 {
    (z * z + y * y + x * x).sqrt()
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Motion {
    velocity: Vector,
    left: f32,
}

impl Motion {
    fn plan(a: Vector, b: Vector, root: Vector, duration: f32) -> (Self, f32) {
        let delta: Vector = std::array::from_fn(|i| b[i] - a[i]);
        let speed = 1. / (delta[1] / root[1]).sqrt();
        (
            Self {
                velocity: delta.map(|v| v / duration),
                left: length(delta),
            },
            speed,
        )
    }

    pub(super) fn step(&mut self, clip_delta: f32) -> Vector {
        if self.left == 0. {
            return [0.; 3];
        }
        let offset = self.velocity.map(|v| v * clip_delta);
        let remaining = self.left - length(offset);
        if remaining >= 0. {
            self.left = remaining;
            offset
        } else {
            let [x, y, z] = self.velocity;
            let unit = crate::estimates::inverse_sqrt(z * z + y * y + x * x, 2);
            let left = std::mem::take(&mut self.left);
            self.velocity.map(|v| unit * v * left)
        }
    }
}

pub(crate) fn play(id: u64, priority: u32, key: [u8; 16], start: [u8; 12], end: [u8; 12]) {
    let key = key_from_bytes(key);
    let known = with_components(id, |c| {
        let Some(t) = c.animation_mut() else {
            return Some(());
        };
        let mut actor = Actor::load(key, 1., false, true).ok()?;
        let root = route_animation::displacement(key)?;
        let (motion, speed) = Motion::plan(
            crate::native::read_vector3(start),
            crate::native::read_vector3(end),
            root,
            actor.duration?,
        );
        actor.speed = speed;
        actor.procedural = Some(motion);
        t.play(priority, actor);
        Some(())
    });
    if matches!(known, Known::Unmodelled | Known::Saved(None)) || !dispatch_finished(id) {
        record_unimplemented(ENTRY);
    }
}

pub(super) fn move_owner(r: &mut Reader, id: u64, offset: Vector) -> Option<()> {
    let handle = r.world.handle_for_guid(id)?;
    let pose = r.world.world_pose(id)?;
    let target = std::array::from_fn(|i| pose.position[i] + offset[i]);
    motion::set_position(r, id, handle, target)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_height_ratio_changes_time_and_the_final_step_is_shortened() {
        let (mut m, scale) = Motion::plan([1., 2., 0.], [4., 6., 0.], [0., 1., 0.], 2.);
        assert_eq!(scale, 0.5);
        assert_eq!(m.step(2. * scale), [1.5, 2., 0.]);
        let final_part = m.step(3. * scale);
        assert!((final_part[0] - 1.5).abs() < 1e-6);
        assert!((final_part[1] - 2.).abs() < 1e-6);
        assert_eq!(m.step(1.), [0.; 3]);
    }
}
