//! Shape and pond edits retain just the touched vertex pairs. Undo checks
//! those vertices and preserves independent edits elsewhere on the grid.

use super::super::{
    built_lots, constraints, floors,
    objects::{self, Objects},
    HeightGrid, Surface, TerrainGrid,
};
use super::{
    bytes, ensure, save_resource_scope, Arc, Context, Coverage, Ground, Package, Reader, Result,
};

#[derive(Clone, Copy, PartialEq)]
struct Sample {
    height: f32,
    water: Option<f32>,
}

struct Vertex {
    at: [u32; 2],
    before: Sample,
    after: Sample,
}

pub(super) struct Change {
    size: [u32; 2],
    layer: u32,
    vertices: Vec<Vertex>,
}

struct Grids<'a> {
    ground: HeightGrid<'a>,
    water: Option<TerrainGrid<'a>>,
    layer: u32,
}

impl<'a> Grids<'a> {
    fn read(raw: &'a [u8], water: Option<&'a [u8]>, size: [u32; 2], layer: u32) -> Result<Self> {
        let ground = HeightGrid::parse(raw)?;
        let [nx, nz, levels] = ground.dimensions();
        ensure!(
            [nx - 1, nz - 1] == size && layer < levels,
            "invalid lot elevation grid"
        );
        let water = water.map(TerrainGrid::parse).transpose()?;
        ensure!(
            water.as_ref().map_or(true, |w| w.dimensions() == [nx, nz]),
            "invalid pond grid"
        );
        Ok(Self {
            ground,
            water,
            layer,
        })
    }

    fn sample(&self, at: [u32; 2]) -> Result<Sample> {
        let height = self
            .ground
            .vertex(at, self.layer)
            .context("missing elevation")?;
        let water = self
            .water
            .as_ref()
            .map(|w| w.vertex(at).context("missing pond elevation"))
            .transpose()?;
        ensure!(
            height.is_finite() && water.map_or(true, f32::is_finite),
            "invalid elevation"
        );
        Ok(Sample { height, water })
    }

    fn average(&self, [x, z]: [u32; 2]) -> Result<f32> {
        let mut sum = 0.;
        for i in x - 1..=x + 1 {
            for j in z - 1..=z + 1 {
                sum += self
                    .ground
                    .vertex([i, j], self.layer)
                    .context("incomplete terrain")?;
            }
        }
        Ok(sum / 9.)
    }
}

pub(super) fn level(
    reader: &mut Reader,
    package: &Package,
    lot: &Ground,
    [[x0, z0], [x1, z1]]: [[u32; 2]; 2],
    target: f32,
) -> Result<Option<Change>> {
    let [width, depth] = lot.size;
    let area = (x0.min(x1).max(1)..=x0.max(x1).min(width.saturating_sub(1))).flat_map(|x| {
        (z0.min(z1).max(1)..=z0.max(z1).min(depth.saturating_sub(1))).map(move |z| ([x, z], 1.))
    });
    collect(reader, package, lot, area, |_, _, _, old| {
        Ok(Sample {
            height: target,
            water: old.water.map(|_| target - 1.),
        })
    })
}

pub(super) fn sculpt(
    reader: &mut Reader,
    package: &Package,
    lot: &Ground,
    operation: u32,
    coverage: Coverage,
    amount: f32,
    alternate: bool,
) -> Result<Option<Change>> {
    collect(reader, package, lot, coverage, |grids, at, weight, old| {
        let delta = weight * amount;
        let height = match operation {
            1 => old.height + delta,
            2 => old.height - delta,
            3 => old.height + (grids.average(at)? - old.height) * weight,
            7 if old.water.is_some() => old.height + if alternate { delta } else { -delta },
            _ => return Ok(old),
        };
        let water = old.water.map(|level| match operation {
            7 if !alternate => {
                if level > old.height {
                    level
                } else {
                    old.height
                }
            }
            _ if level > old.height && level > height => level,
            _ => height - 1.,
        });
        Ok(Sample { height, water })
    })
}

fn collect(
    reader: &mut Reader,
    package: &Package,
    lot: &Ground,
    points: impl IntoIterator<Item = ([u32; 2], f32)>,
    sample: impl Fn(&Grids<'_>, [u32; 2], f32, Sample) -> Result<Sample>,
) -> Result<Option<Change>> {
    let ground = bytes(package, floors::height_grid_key(lot.lot))?.context("missing heights")?;
    let water = bytes(package, floors::terrain_grid_key(lot.lot))?;
    let grids = Grids::read(&ground, water.as_deref(), lot.size, lot.layer)?;
    let inside = |at: [u32; 2]| (0..2).all(|i| at[i] != 0 && at[i] < lot.size[i]);
    let points = points.into_iter().filter(|&(at, _)| inside(at));
    let points: Vec<_> = points.collect();
    let Some(range) = range(points.iter().map(|&(at, _)| at)) else {
        return Ok(None);
    };
    let objects = Objects::read(reader, package, lot.lot, range);
    let mut vertices = Vec::new();
    for (at, weight) in points {
        let before = grids.sample(at)?;
        let after = sample(&grids, at, weight, before)?;
        if before != after
            && after.height.is_finite()
            && constraints::allowed(
                package,
                lot.lot,
                &grids.ground,
                at,
                lot.layer,
                [before.height, after.height],
                &objects,
            )?
        {
            vertices.push(Vertex { at, before, after });
        }
    }
    Ok((!vertices.is_empty()).then_some(Change {
        size: lot.size,
        layer: lot.layer,
        vertices,
    }))
}

/// The lowest and the highest X and Z.
fn range(mut points: impl Iterator<Item = [u32; 2]>) -> Option<[[u32; 2]; 2]> {
    let first = points.next()?;
    Some(points.fold([first; 2], |[low, high], at| {
        let pick = |of: fn(u32, u32) -> u32, edge: [u32; 2]| [0, 1].map(|i| of(edge[i], at[i]));
        [pick(u32::min, low), pick(u32::max, high)]
    }))
}

impl Change {
    pub(super) fn apply(
        &self,
        reader: &mut Reader,
        package: &Arc<Package>,
        id: u64,
        redo: bool,
    ) -> Result<()> {
        let ground_key = floors::height_grid_key(id);
        let water_key = floors::terrain_grid_key(id);
        let mut ground = bytes(package, ground_key)?.context("missing heights")?;
        let mut water = bytes(package, water_key)?;
        let grids = Grids::read(&ground, water.as_deref(), self.size, self.layer)?;
        for edit in &self.vertices {
            let expected = if redo { edit.before } else { edit.after };
            ensure!(grids.sample(edit.at)? == expected, "stale elevation edit");
        }
        let initial = (!reader.terrain_edits.contains_key(&id))
            .then(|| Surface::read(&grids.ground, self.layer, self.size))
            .transpose()?;
        let edited = self.vertices.iter();
        let edited = edited.map(|edit| (edit.at, edit.before.height != edit.after.height));
        let followers = match range(edited.clone().map(|(at, _)| at)) {
            Some(range) => {
                Objects::read(reader, package, id, range).followers(reader, package, edited)
            }
            None => Vec::new(),
        };
        let [nx, nz] = self.size.map(|n| n as usize + 1);
        for edit in &self.vertices {
            let row = edit.at[0] as usize * nz + edit.at[1] as usize;
            let offset = 16 + 4 * (self.layer as usize * nx * nz + row);
            let target = if redo { edit.after } else { edit.before };
            ground[offset..offset + 4].copy_from_slice(&target.height.to_le_bytes());
            if let (Some(bytes), Some(value)) = (&mut water, target.water) {
                let offset = 12 + 4 * row;
                bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
        let edits = std::iter::once((ground_key, ground.clone()))
            .chain(water.as_ref().map(|bytes| (water_key, bytes.clone())));
        save_resource_scope::replace_grids(package, edits)?;
        if let Some(routing) = &mut reader.routing {
            routing.dirty_lots.insert(id);
        }
        reader
            .routes
            .cache
            .update_elevations(id, &ground, water.as_deref());
        built_lots::mark(reader, id);
        if let Some(initial) = initial {
            reader.terrain_edits.insert(id, initial);
        }
        if let Some(surface) = reader.terrain_edits.get_mut(&id) {
            for edit in &self.vertices {
                let target = if redo { edit.after } else { edit.before };
                surface.update(edit.at, target.height);
            }
        }
        objects::settle(reader, &followers)
    }
}
