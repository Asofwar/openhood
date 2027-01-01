//! Placement over roof pieces and occupied floor sectors.

use super::{mounted, peaks, read, record_unimplemented, shapes};
use crate::{
    native::safearray,
    random::{clock_seed, configured_seed},
    route_search::{
        planner::job::JobRandom,
        world_lot::{LotPoint, LotView},
    },
    slots,
};
use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::lot;
use oh_world::lot_roof::Piece;
use std::{ffi::c_void, mem::size_of};

/// The constructed roof pieces of one lot, with heights in its own frame.
pub(crate) struct Pieces {
    list: Vec<Piece>,
    profiles: Option<peaks::Profiles>,
}

impl Pieces {
    /// The saved roof of lot `id`, or no pieces when it has none.
    pub(crate) fn read(package: &Package, id: u64, lot: &LotView) -> Result<Self> {
        match read(package, id)? {
            Some(roof) => Self::construct(package, id, lot, &roof),
            None => Ok(Self {
                list: Vec::new(),
                profiles: None,
            }),
        }
    }

    fn construct(package: &Package, id: u64, lot: &LotView, roof: &lot::Roof) -> Result<Self> {
        let [low, high] = lot.level_range();
        let grid = lot.floor_grid().ok().context("invalid roof elevations")?;
        let mut pieces = Vec::with_capacity(roof.pieces.len());
        let mut profiles = None;
        for (record, shape) in roof.pieces.iter().zip(shapes(package, id, roof)) {
            let level = record.floors[0];
            if !(low.max(0)..=high).contains(&level) || !matches!(shape.kind, 1..=14 | 17..=30) {
                continue;
            }
            let layer = lot.layer(level).context("missing roof level")?;
            let base = grid
                .height(shape.start.map(f32::floor), layer)
                .context("invalid roof base")? as f32;
            if matches!(shape.kind, 18..=29) && profiles.is_none() {
                profiles = Some(peaks::load_profiles(roof.pagoda_curve)?);
            }
            let piece =
                Piece::new(shape, level, base, lot.dimensions()).context("invalid roof shape")?;
            pieces.push(piece);
        }
        Ok(Self {
            list: pieces,
            profiles,
        })
    }

    /// Whether a piece of storey `level` or of the one below lies over the
    /// point, eaves included.
    pub(crate) fn over(&self, point: [f32; 2], level: i32) -> bool {
        self.list
            .iter()
            .any(|piece| (level - 1..=level).contains(&piece.level) && piece.covers(point))
    }

    /// The highest roof surface at the point between the storey below `level`
    /// and the second one above it, and at least the lot's base height. A
    /// piece of a higher storey counts without its eaves.
    pub(crate) fn surface(&self, point: [f32; 2], level: i32) -> f32 {
        self.list
            .iter()
            .filter(|piece| (level - 1..=level + 2).contains(&piece.level))
            .filter(|piece| level >= piece.level || piece.within_eaves(point))
            .filter_map(|piece| piece.height(point, self.profiles.as_ref()))
            .fold(0., f32::max)
    }

    /// The roof surface at the point on the highest storey below `shown` that
    /// has one there.
    pub(crate) fn below(&self, point: [f32; 2], shown: i32) -> Option<f32> {
        let top = self.list.iter().map(|piece| piece.level).max()?;
        (0..shown.min(top + 1)).rev().find_map(|level| {
            self.list
                .iter()
                .filter(|piece| piece.level == level)
                .filter_map(|piece| piece.height(point, self.profiles.as_ref()))
                .reduce(f32::max)
        })
    }
}

struct Surfaces {
    lot: LotView,
    roof: Pieces,
}

impl Surfaces {
    fn read(package: &Package, id: u64, roof: &lot::Roof) -> Result<Self> {
        let lot = LotView::read(package, id).context("missing roof lot")?;
        let roof = Pieces::construct(package, id, &lot, roof)?;
        Ok(Self { lot, roof })
    }

    fn highest(&self, point: [f32; 2]) -> Option<f32> {
        let roof = &self.roof;
        roof.list
            .iter()
            .filter_map(|piece| piece.height(point, roof.profiles.as_ref()))
            .filter(|value| value.is_finite())
            .max_by(f32::total_cmp)
    }

    fn above(&self, input: [f32; 3]) -> Result<[f32; 3]> {
        let point = self.lot.local(input);
        if !self.lot.contains(point) {
            return Ok(input);
        }
        let mut world_y = input[1];
        if let Some(roof) = self.highest([point.x, point.z]) {
            let height = self.lot.world_point(LotPoint { y: roof, ..point })[1];
            if world_y < height {
                world_y = height;
            }
        }
        let [low, high] = self.lot.level_range();
        for level in (low.max(1)..=high).rev() {
            if self
                .lot
                .floor_present(point, level)
                .ok()
                .context("invalid roof floor sectors")?
            {
                let height = self
                    .lot
                    .floor_at(point, level, true)
                    .ok()
                    .context("missing roof floor height")?;
                if world_y < height {
                    world_y = height;
                }
                break;
            }
        }
        Ok([input[0], world_y, input[2]])
    }

    fn sample(&self, request: u32, mut random: JobRandom) -> Result<Vec<u32>> {
        let mut output = Vec::new();
        let Pieces { list, profiles } = &self.roof;
        if list.is_empty() || request == 0 {
            return Ok(output);
        }
        let len = u32::try_from(list.len())?;
        let values = usize::try_from(request)?
            .checked_mul(3)
            .context("roof sample count")?;
        ensure!(
            values < i32::MAX as usize / size_of::<u32>(),
            "oversized roof array"
        );
        output.try_reserve_exact(values)?;
        for _ in 0..request * 2 {
            let [u, v] = [(); 2].map(|_| coordinate(&mut random));
            let piece = &list[random.below(len) as usize];
            let Some([x, z]) = piece.sample([u, v]) else {
                continue;
            };
            // A sampled point belongs to all stories whose outlines
            // cover it. Each contributes at least its local floor height,
            // even out at an overhang where the slope dips below it.
            let point = LotPoint { x, z, y: 0. };
            let mut position = self.lot.world_point(point);
            for other in list {
                if !other.covers([x, z]) {
                    continue;
                }
                let floor = self
                    .lot
                    .floor_at(point, other.level, true)
                    .ok()
                    .context("invalid roof story height")?;
                position[1] = position[1].max(floor);
                if let Some(y) = other.height([x, z], profiles.as_ref()) {
                    position[1] = position[1].max(self.lot.world_point(LotPoint { y, ..point })[1]);
                }
            }
            output.extend(position.map(f32::to_bits));
            if output.len() == values {
                break;
            }
        }
        Ok(output)
    }
}

// Coordinate draws and the bounded piece index advance the same state
// using the float and integer variants of the placement generator.
fn coordinate(random: &mut JobRandom) -> f32 {
    if random.0 == 0 {
        random.0 = clock_seed();
    }
    random.0 = random.0.wrapping_mul(0x278d_de6d);
    (0.5 + f64::from(random.0 as i32) / 4_294_967_296.) as f32
}

pub(super) fn random_values(id: u64, count: u32) -> Result<Option<Vec<u32>>> {
    let Some(package) = mounted(id) else {
        return Ok(None);
    };
    if count == 0 {
        return Ok(Some(Vec::new()));
    }
    let Some(roof) = read(&package, id)?.filter(|r| !r.pieces.is_empty()) else {
        return Ok(Some(Vec::new()));
    };
    let surfaces = Surfaces::read(&package, id, &roof)?;
    let random = JobRandom(configured_seed().unwrap_or_else(clock_seed));
    surfaces.sample(count, random).map(Some)
}

pub(super) fn projected_values(id: u64, seeds: &[f32]) -> Result<Option<Vec<u32>>> {
    if seeds.is_empty() {
        return Ok(None);
    }
    let Some(package) = mounted(id) else {
        return Ok(None);
    };
    let Some(roof) = read(&package, id)? else {
        return Ok(None);
    };
    let surfaces = Surfaces::read(&package, id, &roof)?;
    let mut result = Vec::with_capacity(seeds.len() / 3 * 3);
    for point in seeds.chunks_exact(3) {
        result.extend(
            surfaces
                .above([point[0], point[1], point[2]])?
                .map(f32::to_bits),
        );
    }
    Ok(Some(result))
}

enum Output {
    Mono,
    Automation,
}

/// # Safety
/// The output is a live IntPtr slot for Mono, or an initialized
/// SAFEARRAY** slot (ref Single[]) owned by the Automation caller.
/// A missing result leaves the caller's previous array in place.
#[allow(unsafe_code)]
unsafe fn publish(
    output: *mut c_void,
    data: Result<Option<Vec<u32>>>,
    project: bool,
    format: Output,
) -> i8 {
    if output.is_null() {
        return 0;
    }
    match data.and_then(|values| {
        let Some(values) = values else {
            return Ok(false);
        };
        if project || !values.is_empty() {
            match format {
                Output::Mono => {
                    let buffer = slots::allocate_counted_words(&values)?;
                    // SAFETY: Mono adopts this buffer once via its output slot.
                    unsafe { output.cast::<*mut c_void>().write_unaligned(buffer) };
                }
                Output::Automation => {
                    // SAFETY: these words were created by f32::to_bits,
                    // have the same alignment and remain borrowed for the copy.
                    let floats = unsafe {
                        std::slice::from_raw_parts(values.as_ptr().cast::<f32>(), values.len())
                    };
                    // SAFETY: replacement releases a previous descriptor
                    // only once the new VT_R4 vector is ready.
                    unsafe { safearray::replace_allow_empty(output, floats) }?;
                }
            }
        }
        Ok(true)
    }) {
        Ok(answer) => i8::from(answer),
        Err(_) => {
            record_unimplemented(if project {
                "World_FindPointsOnRoofsAbove"
            } else {
                "World_FindPointsOnRoofs"
            });
            0
        }
    }
}

/// # Safety
/// The managed wrapper provides a writable IntPtr slot, initialized to zero.
#[allow(unsafe_code)]
pub(crate) unsafe fn random(id: u64, count: u32, output: *mut c_void) -> i8 {
    unsafe { publish(output, random_values(id, count), false, Output::Mono) }
}

/// # Safety
/// The seed pointer denotes the counted float array marshaler's input
/// for this call, and the output denotes a distinct, writable IntPtr slot.
#[allow(unsafe_code)]
pub(crate) unsafe fn above(id: u64, input: *const c_void, output: *mut c_void) -> i8 {
    let Some(Some(seeds)) = (unsafe { crate::native::float_array(input) }) else {
        return 0;
    };
    unsafe { publish(output, projected_values(id, &seeds), true, Output::Mono) }
}

/// # Safety
/// The original import takes ref Single[], a writable SAFEARRAY** whose
/// descriptor is either null or exclusively owned by this slot.
#[allow(unsafe_code)]
pub(crate) unsafe fn raw_random(id: u64, count: u32, output: *mut c_void) -> i8 {
    unsafe { publish(output, random_values(id, count), false, Output::Automation) }
}

/// # Safety
/// Both parameters are ref Single[]. The input borrows a VT_R4 array
/// and the result owns its previous descriptor. Input and output may
/// designate the same slot because reading ends before replacement.
#[allow(unsafe_code)]
pub(crate) unsafe fn raw_above(id: u64, input: *const c_void, output: *mut c_void) -> i8 {
    if input.is_null() || output.is_null() {
        return 0;
    }
    // SAFETY: the ref slot remains valid, and read releases its data lock
    // before any package queries or replacement of the output descriptor.
    let descriptor = unsafe { input.cast::<*mut c_void>().read_unaligned() };
    let Some(Some(seeds)) = (unsafe { safearray::read::<f32>(descriptor) }) else {
        return 0;
    };
    unsafe {
        publish(
            output,
            projected_values(id, &seeds),
            true,
            Output::Automation,
        )
    }
}
