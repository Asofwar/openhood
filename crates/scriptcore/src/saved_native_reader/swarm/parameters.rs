//! Per-visual parameter blocks, independent of the shared Swarm library.
use std::collections::{btree_map::Entry, BTreeMap};

use oh_formats::swarm::PathPoint;
use oh_world::particles::ParticlePose;

use super::{
    graph::{from_swarm, Graph},
    mark_unrestored,
    meta::{split, transform_point, velocity_frame, Frame},
    READERS,
};

/// Component-local multipliers. They do not alter authored records or LOD curves.
pub(super) struct Controls {
    pub(super) speed: f32,
    pub(super) life: f32,
    pub(super) emit: f32,
    pub(super) size: f32,
    pub(super) alpha: f32,
    pub(super) color: [f32; 3],
    pub(super) attractor: Option<[f32; 3]>,
    pub(super) weight: Option<f32>,
    aim: Option<[f32; 3]>,
    line: Option<[[f32; 3]; 2]>,
    pub(super) first_frame: Option<u8>,
    pub(super) model: Option<u64>,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            speed: 1.,
            life: 1.,
            emit: 1.,
            size: 1.,
            alpha: 1.,
            color: [1.; 3],
            attractor: None,
            weight: None,
            aim: None,
            line: None,
            first_frame: None,
            model: None,
        }
    }
}

impl Controls {
    pub(super) fn floats(&mut self, id: i32, values: &[f32], set: u8) {
        match (id, values) {
            (0, [speed, ..]) => self.speed = *speed,
            (2, [scale]) => self.size = *scale,
            (2, [_, _, ..]) => {
                self.size = values
                    .chunks_exact(2)
                    .find(|pair| pair[1] == f32::from(set))
                    .map_or(1., |pair| pair[0]);
            }
            (3, [life, ..]) => self.life = *life,
            (4, [emit, ..]) => self.emit = *emit,
            (5, [alpha, ..]) => self.alpha = *alpha,
            (6, [r, g, b, ..]) => self.color = [*r, *g, *b],
            (8, [x, y, z, ..]) => self.aim = Some([*x, *y, *z]),
            (10, [x, y, z, ..]) => {
                self.line = None;
                self.attractor = Some([*x, *y, *z]);
            }
            (11, [weight, ..]) => {
                self.line = None;
                self.weight = Some(*weight);
            }
            (12, [x, y, z, dx, dy, dz, ..]) => {
                self.line = Some([[*x, *y, *z], [*dx, *dy, *dz]]);
            }
            _ => {}
        }
    }

    pub(super) fn integers(&mut self, id: i32, values: &[i32], set: u8) {
        match (id, values) {
            (0, [model, ..]) if values.get(1).map_or(true, |v| *v == i32::from(set)) => {
                self.model = Some(i64::from(*model) as u64);
            }
            (2, [first, ..]) => self.first_frame = Some(*first as u8),
            _ => {}
        }
    }

    /// The point of parameter 10 or 12 where the metaparticles of a frame live.
    /// TS3W takes it through the whole frame, with its scale, while an emitter
    /// only allows for the position of the frame.
    pub(super) fn attractor_in(&self, frame: &Frame) -> Option<[f32; 3]> {
        let point = self.attractor?;
        let owner = from_swarm(frame.pose);
        Some(if self.line.is_some() {
            // [`Self::motion_frame`] left only the position to take away.
            std::array::from_fn(|i| point[i] - owner[i][3])
        } else {
            local_point(&owner, point)
        })
    }

    /// Directional parameters arrive in world Swarm coordinates. Re-evaluate
    /// them from the original placement, so a moving owner does not accumulate
    /// the previous frame's aiming rotation.
    pub(super) fn motion_frame(
        &mut self,
        mut frame: Frame,
        force: [f32; 3],
        lifetime: [f32; 2],
        speed: [f32; 2],
    ) -> Frame {
        if self.line.is_none() && self.aim.is_none() {
            return frame;
        }
        let owner = from_swarm(frame.pose);
        if let Some([point, direction]) = self.line {
            let origin = transform_point(&owner, frame.local.map(|axis| axis[3]));
            let length = direction.iter().map(|x| x * x).sum::<f32>();
            let dot = (0..3)
                .map(|i| (origin[i] - point[i]) * direction[i])
                .sum::<f32>();
            if length > 0. {
                let t = dot / length;
                let closest = std::array::from_fn(|i| point[i] + t * direction[i]);
                let local = local_point(&owner, closest);
                self.attractor = Some(std::array::from_fn(|i| owner[i][3] + local[i]));
                self.weight = Some(if t < 0. { 0. } else { 1. });
            } else {
                self.weight = Some(0.);
            }
        }
        let Some(target) = self.aim else { return frame };
        let time = (lifetime[0] + lifetime[1]) * 0.5;
        let nominal = (speed[0] + speed[1]) * 0.5;
        if time <= 0. || nominal == 0. {
            return frame;
        }
        let target = local_point(&frame.local, local_point(&owner, target));
        let displacement: [f32; 3] =
            std::array::from_fn(|i| target[i] - 0.5 * time * time * force[i]);
        let distance = displacement.iter().map(|x| x * x).sum::<f32>().sqrt();
        self.speed = distance / (time * nominal);
        let columns = velocity_frame(2, displacement);
        let scale = split(&frame.local).1;
        for (i, axis) in frame.local.iter_mut().enumerate() {
            axis[..3].copy_from_slice(&columns.map(|column| column[i] * scale));
        }
        frame
    }
}

/// Inverse of the uniformly scaled affine frame used by Swarm.
pub(super) fn local_point(pose: &ParticlePose, point: [f32; 3]) -> [f32; 3] {
    let (rotation, scale) = split(pose);
    if scale == 0. {
        return [0.; 3];
    }
    std::array::from_fn(|i| {
        (0..3)
            .map(|k| rotation[k][i] * (point[k] - pose[k][3]))
            .sum::<f32>()
            / scale
    })
}

/// Parameter 14 can replace the authored path. The table stores each time
/// as accumulated world distance divided by the initial speed. The tangent
/// uses the neighbouring points on both sides, clamped at the endpoints.
pub(super) fn path(values: &[f32], frame: &Frame, speed: f32) -> Vec<PathPoint> {
    if speed <= 0. || !speed.is_finite() {
        return Vec::new();
    }
    let owner = from_swarm(frame.pose);
    let count = values.len() / 3;
    let point = |i: usize| -> [f32; 3] { [values[3 * i], values[3 * i + 1], values[3 * i + 2]] };
    let local = |i| local_point(&frame.local, local_point(&owner, point(i)));
    let delta = |a: [f32; 3], b: [f32; 3]| -> [f32; 3] { std::array::from_fn(|i| a[i] - b[i]) };
    let length = |v: [f32; 3]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    let mut time = 0.;
    (0..count)
        .map(|i| {
            if i > 0 {
                time += length(delta(point(i), point(i - 1))) / speed;
            }
            let tangent = delta(local((i + 1).min(count - 1)), local(i.saturating_sub(1)));
            let size = length(tangent);
            let velocity = if size > 1e-6 {
                tangent.map(|x| speed * x / size)
            } else {
                [0.; 3]
            };
            PathPoint {
                position: local(i),
                velocity,
                time,
            }
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Block {
    floats: BTreeMap<i32, Box<[f32]>>,
    integers: BTreeMap<i32, Box<[i32]>>,
    pub(super) stop_on_hide: bool,
}

/// The first non-empty change fixes the width for the lifetime of the visual.
fn store<T: Copy>(slots: &mut BTreeMap<i32, Box<[T]>>, id: i32, values: &[T]) -> bool {
    if values.is_empty() || values.len() > usize::from(u16::MAX) {
        return false;
    }
    match slots.entry(id) {
        Entry::Vacant(v) => {
            v.insert(values.into());
        }
        Entry::Occupied(mut v) if v.get().len() == values.len() => {
            v.get_mut().copy_from_slice(values);
        }
        Entry::Occupied(_) => return false,
    }
    true
}

impl Block {
    /// Each signed array word contributes its own 32 bits of the actor ID.
    pub(super) fn mosaic_actor(&self) -> Option<u64> {
        let [lo, hi, ..] = self.integers.get(&9)?.as_ref() else {
            return None;
        };
        let actor = u64::from(*lo as u32) | (u64::from(*hi as u32) << 32);
        (!matches!(actor, 0 | u64::MAX)).then_some(actor)
    }

    pub(super) fn apply(&self, graph: &mut Graph) {
        for (&id, values) in &self.floats {
            graph.float_parameter(id, values);
        }
        for (&id, values) in &self.integers {
            graph.integer_parameter(id, values);
        }
    }
}

fn dispatch(guid: u64, entry: &'static str, send: impl FnOnce(&mut super::super::Reader)) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    if reader.world.effect(guid).is_none() {
        mark_unrestored(reader, guid, entry);
        return 0;
    }
    send(reader);
    1
}

pub(crate) fn color(guid: u64, rgb: [f32; 3]) -> i8 {
    send_floats(guid, "Swarm_SetEffectColor", 7, &rgb)
}

pub(super) fn color_scale(guid: u64, rgb: [f32; 3]) -> i8 {
    send_floats(guid, "Swarm_SetEffectColorScale", 6, &rgb)
}

pub(crate) fn life(guid: u64, scale: f32) -> i8 {
    send_floats(guid, "Swarm_SetEffectLifeScale", 3, &[scale])
}

pub(crate) fn model(guid: u64, model: i32, set: i32) -> i8 {
    send_integers(guid, "Swarm_SetEffectModelOverride", 0, &[model, set])
}

pub(crate) fn floats(guid: u64, id: i32, values: Option<Option<Vec<f32>>>) -> i8 {
    let Some(values) = values else { return 0 };
    send_floats(
        guid,
        "Swarm_SetFloatParams",
        id,
        values.as_deref().unwrap_or_default(),
    )
}

pub(crate) fn integers(guid: u64, id: i32, values: Option<Option<Vec<i32>>>) -> i8 {
    let Some(values) = values else { return 0 };
    send_integers(
        guid,
        "Swarm_SetIntParams",
        id,
        values.as_deref().unwrap_or_default(),
    )
}

/// # Safety
/// The original Windows entry borrows a live SAFEARRAY of Single, or null,
/// until the call returns. The caller retains ownership of the descriptor.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn raw_floats(guid: u64, id: i32, array: *mut core::ffi::c_void) -> i8 {
    // SAFETY: the exported signature supplies the borrowed array above.
    let values = unsafe { crate::native::safearray::read::<f32>(array) };
    floats(guid, id, values)
}

/// # Safety
/// The original Windows entry borrows a live SAFEARRAY of Int32, or null,
/// until the call returns. No descriptor or data pointer enters the graph.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn raw_integers(guid: u64, id: i32, array: *mut core::ffi::c_void) -> i8 {
    // SAFETY: the exported signature supplies the borrowed array above.
    let values = unsafe { crate::native::safearray::read::<i32>(array) };
    integers(guid, id, values)
}

fn send_floats(guid: u64, entry: &'static str, id: i32, values: &[f32]) -> i8 {
    dispatch(guid, entry, |reader| {
        if !matches!(id, 0..=24 | 257) || values.is_empty() || values.iter().any(|x| !x.is_finite())
        {
            return;
        }
        let scene = &mut reader.particle_scene;
        let block = scene.parameters.entry(guid).or_default();
        if !store(&mut block.floats, id, values) {
            return;
        }
        if let (6, [r, g, b, ..]) = (id, values) {
            reader.world.set_effect_color_scale(guid, [*r, *g, *b]);
        }
        if let Some(instance) = scene.instances.get_mut(&guid) {
            instance.runtime.float_parameter(id, values);
        }
    })
}

fn send_integers(guid: u64, entry: &'static str, id: i32, values: &[i32]) -> i8 {
    dispatch(guid, entry, |reader| {
        let Some(&first) = values.first() else { return };
        if !(0..=10).contains(&id) {
            return;
        }
        let scene = &mut reader.particle_scene;
        let instance = scene.instances.get_mut(&guid);
        if id == 5 {
            scene.parameters.entry(guid).or_default().stop_on_hide = first != 0;
            if let Some(effect) = reader.world.set_effect_auto_destroy(guid, first == 1) {
                if let Some(instance) = instance {
                    instance.sync_hide_latch(effect, first != 0, &mut reader.sounds);
                }
                scene.leave_out_ownerless(guid, effect, &mut reader.sounds);
            }
            return;
        }
        if id == 1 {
            let textures = scene.textures.entry(guid).or_default();
            if instance.is_some() && !textures.is_active() {
                textures.start();
            }
            textures.set_words(values);
            return;
        }
        let block = scene.parameters.entry(guid).or_default();
        if store(&mut block.integers, id, values) {
            if let Some(instance) = instance {
                instance.runtime.integer_parameter(id, values);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::graph::IDENTITY;
    use super::*;

    /// Metaparticles live in the frame with its scale, so the point has to be
    /// taken through the scale as well.
    #[test]
    fn the_attractor_of_metaparticles_goes_through_a_scaled_frame() {
        let mut pose = IDENTITY.map(|row| row.map(|value| value * 2.));
        for (row, place) in pose.iter_mut().zip([10., 20., 30.]) {
            row[3] = place;
        }
        let frame = Frame {
            pose: from_swarm(pose),
            local: IDENTITY,
            lod: [1.; 3],
        };
        let mut controls = Controls::default();
        assert_eq!(controls.attractor_in(&frame), None);
        controls.attractor = Some([14., 20., 24.]);
        assert_eq!(controls.attractor_in(&frame), Some([2., 0., -3.]));
    }

    #[cfg(native_stubs)]
    #[test]
    #[allow(unsafe_code)]
    fn automation_arrays_are_borrowed_and_typed_before_parameter_dispatch() -> anyhow::Result<()> {
        use crate::{
            native::safearray,
            saved_native_reader::{SavedNativeReader, TEST_WORLD},
        };
        use oh_world::native_objects::NativeObjects;
        let _fixture = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _reader = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            7,
            vec![],
            Default::default(),
            None,
        )?;
        let guid = super::super::create(Some("array_fixture".into()));
        assert_ne!(guid, 0);
        let color = safearray::allocate(&[0.2_f32, 0.5, 1.])?;
        let model = safearray::allocate(&[-3_i32, 2])?;
        // SAFETY: both arrays are live for the borrowed calls. The deliberately
        // mismatched VARTYPEs must be rejected before accessing their contents.
        unsafe {
            assert_eq!(raw_floats(guid, 6, color), 1);
            assert_eq!(raw_integers(guid, 0, model), 1);
            assert_eq!(raw_floats(guid, 6, model), 0);
            assert_eq!(raw_integers(guid, 0, color), 0);
            assert_eq!(raw_floats(guid, 6, std::ptr::null_mut()), 1);
            assert_eq!(raw_integers(0, 0, model), 0);
            safearray::destroy(model);
            safearray::destroy(color);
        }
        let readers = READERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let block = &readers.active.as_ref().unwrap().particle_scene.parameters[&guid];
        assert_eq!(&*block.floats[&6], &[0.2, 0.5, 1.]);
        assert_eq!(&*block.integers[&0], &[-3, 2]);
        Ok(())
    }

    #[test]
    fn aim_corrects_for_pose_force_and_flight_time() {
        let mut frame = Frame {
            pose: IDENTITY,
            local: IDENTITY,
            lod: [1.; 3],
        };
        frame.pose[0][3] = 4.;
        frame.local[1][3] = 3.;
        let mut controls = Controls::default();
        controls.floats(8, &[-4., 9., -2.], 0);
        let placed = controls.motion_frame(frame, [0., 0., -1.], [2.; 2], [1.; 2]);
        assert_eq!(controls.speed, 3.);
        assert_eq!(placed.local.map(|r| r[0]), [0., 1., 0.]);
        assert_eq!(placed.local.map(|r| r[3]), [0., 3., 0.]);
    }

    #[test]
    fn directed_attractor_disables_the_half_line_behind_its_origin() {
        let mut frame = Frame {
            pose: IDENTITY,
            local: IDENTITY,
            lod: [1.; 3],
        };
        let mut controls = Controls::default();
        controls.floats(12, &[1., 4., 2., 2., 0., 0.], 0);
        controls.motion_frame(frame, [0.; 3], [1.; 2], [1.; 2]);
        assert_eq!(controls.weight, Some(0.));
        frame.local[0][3] = 5.;
        controls.motion_frame(frame, [0.; 3], [1.; 2], [1.; 2]);
        assert_eq!(controls.attractor, Some([5., 4., 2.]));
        assert_eq!(controls.weight, Some(1.));
    }

    #[test]
    fn dynamic_path_uses_world_distances_and_local_points() {
        let mut frame = Frame {
            pose: IDENTITY,
            local: IDENTITY,
            lod: [1.; 3],
        };
        frame.pose[2][3] = 3.;
        frame.local[0][3] = 1.;
        let points = path(&[1., 3., 0., 7., 3., 0., 7., 11., 0.], &frame, 2.);
        assert_eq!(points[0].position, [0.; 3]);
        assert_eq!(points[2].position, [6., 8., 0.]);
        assert_eq!(points[2].time, 7.);
        assert_eq!(points[1].velocity, [1.2, 1.6, 0.]);
    }

    #[test]
    fn a_parameter_keeps_its_width_and_owns_its_input() {
        let mut block = Block::default();
        let mut color = [0.1, 0.5, 0.9];
        assert!(!store(&mut block.floats, 6, &[]));
        assert!(store(&mut block.floats, 6, &color));
        color.fill(0.);
        assert!(!store(&mut block.floats, 6, &[0.5]));
        assert_eq!(&*block.floats[&6], &[0.1, 0.5, 0.9]);
        assert!(store(&mut block.integers, 6, &[42]));
        assert!(store(&mut block.floats, 6, &color));
        assert_eq!(&*block.floats[&6], &color);
        assert_eq!(&*block.integers[&6], &[42]);
    }
}
