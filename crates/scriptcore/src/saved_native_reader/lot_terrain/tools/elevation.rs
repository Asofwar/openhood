//! Shape and pond edits retain just the touched vertex pairs. Undo checks
//! those vertices and preserves independent edits elsewhere on the grid.

use super::super::{
    built_lots, constraints, floors,
    objects::{self, Objects},
    touches_water, HeightGrid, Surface, TerrainGrid,
};
use super::{
    bytes, ensure, save_resource_scope, Arc, Context, Coverage, Ground, Package, Reader, Result,
    Tgi,
};
use std::collections::{btree_map, hash_map::Entry, BTreeMap};

/// The heights and, where the lot has them, the water levels.
type Written = (Vec<u8>, Option<Vec<u8>>);
type Edits = Vec<(Tgi, Option<Vec<u8>>)>;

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

/// How far one step brings a vertex to the average around it. Neither the tip
/// nor the strength of the brush changes that.
const SOFTEN: f32 = 0.2;

pub(super) fn sculpt(
    reader: &mut Reader,
    package: &Package,
    lot: &Ground,
    operation: u32,
    coverage: Coverage,
    strength: f32,
    alternate: bool,
) -> Result<Option<Change>> {
    collect(reader, package, lot, coverage, |grids, at, weight, old| {
        // The tip counts in steps of a byte. A pond has no upper limit.
        let tip = weight * 255.;
        let delta = strength * if operation == 7 { tip } else { tip.min(255.) };
        let height = match operation {
            1 => old.height + delta,
            2 => old.height - delta,
            3 => old.height + (grids.average(at)? - old.height) * SOFTEN,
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
    // The objects stand on the saved ground. A search of the routes, which may
    // keep what it reads here, must not get the ground of a stroke.
    let saved = save_resource_scope::active_package()?;
    let objects = Objects::read(reader, saved.as_deref().unwrap_or(package), lot.lot, range);
    let built = constraints::Built::new(package, lot.lot);
    let mut vertices = Vec::new();
    for (at, weight) in points {
        let before = grids.sample(at)?;
        let after = sample(&grids, at, weight, before)?;
        if before != after
            && after.height.is_finite()
            && constraints::allowed(
                &built,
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
        let (ground, water) = self.written(package, id, redo)?;
        let edited = self.vertices.iter();
        let edited = edited.map(|edit| (edit.at, edit.before.height != edit.after.height));
        let followers = match range(edited.clone().map(|(at, _)| at)) {
            Some(range) => {
                Objects::read(reader, package, id, range).followers(reader, package, edited)
            }
            None => Vec::new(),
        };
        let edits = std::iter::once((floors::height_grid_key(id), ground.clone())).chain(
            water
                .as_ref()
                .map(|bytes| (floors::terrain_grid_key(id), bytes.clone())),
        );
        save_resource_scope::replace_grids(package, edits)?;
        if let Some(routing) = &mut reader.routing {
            routing.dirty_lots.insert(id);
        }
        reader
            .routes
            .cache
            .update_elevations(id, &ground, water.as_deref());
        built_lots::mark(reader, id);
        self.show_grid(reader, &ground, id)?;
        objects::settle(reader, &followers)
    }

    /// The grids of the lot with the edit made or taken back.
    fn written(&self, package: &Package, id: u64, redo: bool) -> Result<Written> {
        let ground = bytes(package, floors::height_grid_key(id))?;
        let mut ground = ground.context("missing heights")?;
        let mut water = bytes(package, floors::terrain_grid_key(id))?;
        let grids = Grids::read(&ground, water.as_deref(), self.size, self.layer)?;
        for edit in &self.vertices {
            let expected = if redo { edit.before } else { edit.after };
            ensure!(grids.sample(edit.at)? == expected, "stale elevation edit");
        }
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
        Ok((ground, water))
    }

    pub(super) fn edits(&self, package: &Package, id: u64, redo: bool) -> Result<Edits> {
        let (ground, water) = self.written(package, id, redo)?;
        let ground = (floors::height_grid_key(id), Some(ground));
        let water = water.map(|water| (floors::terrain_grid_key(id), Some(water)));
        Ok(std::iter::once(ground).chain(water).collect())
    }

    /// Gives the scene the heights of `package` at the vertices of the edit.
    pub(super) fn show(&self, reader: &mut Reader, package: &Package, id: u64) -> Result<()> {
        let ground = bytes(package, floors::height_grid_key(id))?;
        self.show_grid(reader, &ground.context("missing heights")?, id)
    }

    fn show_grid(&self, reader: &mut Reader, ground: &[u8], id: u64) -> Result<()> {
        let grids = Grids::read(ground, None, self.size, self.layer)?;
        let surface = match reader.terrain_edits.entry(id) {
            Entry::Occupied(surface) => surface.into_mut(),
            Entry::Vacant(slot) => {
                slot.insert(Surface::read(&grids.ground, self.layer, self.size)?)
            }
        };
        for edit in &self.vertices {
            surface.update(edit.at, grids.sample(edit.at)?.height);
        }
        Ok(())
    }

    /// Whether a pond of `package` has a corner at a vertex of the edit.
    pub(super) fn at_water(&self, package: &Package, id: u64) -> Result<bool> {
        let ground = bytes(package, floors::height_grid_key(id))?.context("missing heights")?;
        let water = bytes(package, floors::terrain_grid_key(id))?;
        let grids = Grids::read(&ground, water.as_deref(), self.size, self.layer)?;
        let mut vertices = self.vertices.iter();
        Ok(grids.water.as_ref().is_some_and(|water| {
            vertices.any(|edit| touches_water(water, &grids.ground, self.layer, edit.at))
        }))
    }

    /// Both edits as one, which goes back to the state before the first.
    pub(super) fn then(self, next: Self) -> Self {
        let vertices = self.vertices.into_iter().map(|edit| (edit.at, edit));
        let mut vertices: BTreeMap<_, _> = vertices.collect();
        for edit in next.vertices {
            match vertices.entry(edit.at) {
                btree_map::Entry::Occupied(mut first) => first.get_mut().after = edit.after,
                btree_map::Entry::Vacant(slot) => {
                    slot.insert(edit);
                }
            }
        }
        Self {
            vertices: vertices.into_values().collect(),
            ..next
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_steps_go_back_to_the_ground_before_the_first() {
        let sample = |height| Sample {
            height,
            water: Some(height - 1.),
        };
        let step = |vertices: &[([u32; 2], f32, f32)]| Change {
            size: [4, 4],
            layer: 0,
            vertices: vertices
                .iter()
                .map(|&(at, before, after)| Vertex {
                    at,
                    before: sample(before),
                    after: sample(after),
                })
                .collect(),
        };
        let first = step(&[([1, 1], 0., 1.), ([2, 1], 5., 6.)]);
        let both = first.then(step(&[([1, 1], 1., 2.), ([3, 1], 7., 8.)]));
        let heights = both.vertices.iter();
        let heights: Vec<_> = heights
            .map(|edit| (edit.at, edit.before.height, edit.after.height))
            .collect();
        let expected = [([1, 1], 0., 2.), ([2, 1], 5., 6.), ([3, 1], 7., 8.)];
        assert_eq!(heights, expected);
    }
}
