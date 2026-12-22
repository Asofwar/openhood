//! Forward camera rays of a memory photo use the spatial index's all-kinds
//! mask. Its reverse pass accepts roofs only, never terrain or Sim bodies.
use super::{
    line_of_sight::{self, IndexItem},
    sight, sim_shape, Reader, READERS,
};
use crate::{
    photo_frame::{PhotoRaysV1, PHOTO_VIEWS},
    route_search::height::terrain::Terrain,
};
use anyhow::{ensure, Context, Result};

type Point = [f32; 3];
const ALL_KINDS: u32 = 0xffff;
const BLOCK_SIZE: i32 = 256;

struct Obstacles<'a> {
    terrain: &'a Terrain,
    dimensions: [usize; 2],
    sims: Vec<IndexItem>,
}

impl<'a> Obstacles<'a> {
    fn active(reader: &'a Reader, subjects: &[u64]) -> Result<Self> {
        let routing = reader.routing.as_ref().context("missing world terrain")?;
        let mut sims = Vec::new();
        for object in reader.world.iter() {
            let id = object.guid;
            if !(object.spatial.sim || reader.spatial_shapes.contains_key(&id))
                || object.spatial.physics_visible_for_los.is_none()
                || subjects.contains(&id)
            {
                continue;
            }
            // No body is placed for a Sim without a world transform. The
            // camera mask does not require either VisibleForLOS or Shown.
            if reader.world.saved_spatial_transform(id).is_none()
                && reader.world.world_pose(id).is_none()
            {
                continue;
            }
            let named = |problem: &str| {
                let flags = super::outfit_sim_flags(id).unwrap_or_default();
                format!("{problem} of {id:016X} (outfit flags {flags:08X}) in the way of the photo camera")
            };
            let shape = sim_shape(reader, id).with_context(|| named("no collision shape"))?;
            let (body, _) =
                sight::sim_record(reader, id, shape).with_context(|| named("no Sim body"))?;
            sims.push(body);
        }
        Ok(Self {
            terrain: &routing.terrain,
            dimensions: routing.heightmap.dimensions(),
            sims,
        })
    }

    fn fraction(&self, start: Point, eye: Point) -> Result<f32> {
        let delta = [0, 1, 2].map(|i| eye[i] - start[i]);
        let [x, y, z] = delta;
        let length = (z * z + y * y + x * x).sqrt();
        ensure!(length.is_finite() && length > 0., "invalid photo segment");
        let direction = delta.map(|c| c / length);
        let mut limit = length;
        if let Some((_, distance)) = line_of_sight::cast(start, direction, ALL_KINDS, &self.sims) {
            limit = limit.min(distance);
        }
        // Collision blocks have their own quantised triangles, which need
        // not coincide with the interpolated visual heights. Visit every
        // block touched by the segment bounds, including either side of a seam.
        let blocks = |axis: usize, samples: usize| {
            let low = start[axis].min(eye[axis]);
            let high = start[axis].max(eye[axis]);
            let first = ((low / BLOCK_SIZE as f32).ceil() as i32)
                .saturating_sub(1)
                .max(0);
            let last = ((high / BLOCK_SIZE as f32).floor() as i32)
                .min((samples as i32 - 1) / BLOCK_SIZE - 1);
            first..=last
        };
        for bz in blocks(2, self.dimensions[1]) {
            for bx in blocks(0, self.dimensions[0]) {
                let block = [bx * BLOCK_SIZE, bz * BLOCK_SIZE];
                let hit = self
                    .terrain
                    .hit(block, start, direction)
                    .map_err(|_| anyhow::anyhow!("invalid world collision block"))?;
                if let Some((distance, _)) = hit {
                    if distance > 0. && distance < limit {
                        limit = distance;
                    }
                }
            }
        }
        let fraction = limit / length;
        Ok(if fraction < 1. { fraction } else { 0. })
    }

    fn trace(
        &self,
        rays: &PhotoRaysV1,
        to_world: impl Fn(Point) -> Point,
    ) -> Result<[f32; PHOTO_VIEWS]> {
        let focus = to_world(rays.focus);
        let mut fractions = [0.; PHOTO_VIEWS];
        for (fraction, eye) in fractions.iter_mut().zip(rays.eyes) {
            *fraction = self.fraction(focus, to_world(eye))?;
        }
        Ok(fractions)
    }
}

fn trace(lot: u64, subjects: &[u64], rays: &PhotoRaysV1) -> Result<[f32; PHOTO_VIEWS]> {
    let readers = READERS
        .lock()
        .map_err(|_| anyhow::anyhow!("reader lock poisoned"))?;
    let reader = readers.active.as_ref().context("no active photo world")?;
    let placement = reader
        .routing
        .as_ref()
        .and_then(|routing| routing.lots.iter().find(|p| p.id() == lot))
        .context("missing photo lot placement")?;
    Obstacles::active(reader, subjects)?.trace(rays, |point| placement.local_to_world(point))
}

/// # Safety
/// The GUIDs and batch are borrowed and disjoint. The latter must be writable
/// for one record. No buffer or reader lock is retained after returning.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "system" fn oh_trace_photo_v1(
    lot: u64,
    subjects: *const u64,
    count: usize,
    rays: *mut PhotoRaysV1,
) -> i32 {
    if subjects.is_null()
        || !subjects.is_aligned()
        || count == 0
        || count > isize::MAX as usize / size_of::<u64>()
        || rays.is_null()
        || !rays.is_aligned()
    {
        return 0;
    }
    // SAFETY: caller guarantees the checked arrays and exclusive output.
    let (ids, batch) = unsafe { (std::slice::from_raw_parts(subjects, count), &mut *rays) };
    match std::panic::catch_unwind(|| trace(lot, ids, batch)) {
        Ok(Ok(fractions)) => {
            batch.fractions = fractions;
            1
        }
        Ok(Err(error)) => {
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr().lock(),
                "Cannot trace photo rays: {error:#}"
            );
            0
        }
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests;
