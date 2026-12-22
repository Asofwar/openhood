//! Coverage and decorative lights use the scene's alpha-blended surface
//! pass. Mounted resources are read only on first use of a material.
use std::borrow::Cow;

use anyhow::{Context, Result};
use oh_formats::types;
use oh_render::preview::{wgpu, BurntFloor, BurntMaterial, BurntVertex, SceneRenderer};
use oh_vfs::Vfs;
use oh_world::lot_weather::{Cover, HouseLights, Snapshot};

use super::{Structures, Weather};

mod eaves;
mod grid;

type Gpu<'a> = (&'a wgpu::Device, &'a wgpu::Queue);

pub(in crate::lot_data::viewer) struct Pass<'a> {
    pub gpu: Gpu<'a>,
    pub renderer: &'a SceneRenderer,
    pub vfs: &'a Vfs,
    pub structures: Option<&'a Structures>,
    pub ground_visible: bool,
    pub roof_visible: bool,
    pub issues: &'a mut Vec<String>,
}

#[derive(Default)]
pub(super) struct Overlays {
    ground: [Ground; 2],
    lights: Option<BurntFloor>,
    grid: Option<BurntFloor>,
    grid_dirty: bool,
    dirty: bool,
    lights_dirty: bool,
}

impl Overlays {
    pub(super) fn invalidate(&mut self, old: &Snapshot, new: &Snapshot) {
        self.dirty |= old.cover != new.cover;
        self.lights_dirty |= old.environment.lights != new.environment.lights;
        self.grid_dirty |= old.grid != new.grid;
    }
}

impl Weather {
    /// A building edit can change the outline while the light settings
    /// remain unchanged. Recreate the strips on the next visible roof.
    pub(in crate::lot_data::viewer) fn changed_structure(&mut self) {
        self.overlays.lights = None;
        self.overlays.lights_dirty = self.state.environment.lights.enabled != 0;
    }

    pub(in crate::lot_data::viewer) fn draws(&mut self, pass: Pass<'_>) -> Vec<&BurntFloor> {
        let mut draws = Vec::new();
        if !self.exterior() && !self.visible(true) {
            return draws;
        }
        if self.exterior() && pass.ground_visible {
            if self.overlays.dirty {
                for (ground, kind) in self
                    .overlays
                    .ground
                    .iter_mut()
                    .zip([Kind::Leaves, Kind::Snow])
                {
                    if let Err(error) = ground.update(&pass, kind, &self.state.cover) {
                        ground.draw = None;
                        if !ground.failed {
                            pass.issues.push(format!("Lot {kind:?}: {error:#}"));
                        }
                        ground.failed = true;
                    }
                }
                self.overlays.dirty = false;
            }
            draws.extend(self.overlays.ground.iter().filter_map(|g| g.draw.as_ref()));
        }
        if self.exterior() && pass.roof_visible {
            if self.overlays.lights_dirty {
                self.overlays.lights = roof_lights(&pass, self.state.environment.lights)
                    .unwrap_or_else(|error| {
                        pass.issues.push(format!("Holiday lights: {error:#}"));
                        None
                    });
                self.overlays.lights_dirty = false;
            }
            draws.extend(self.overlays.lights.as_ref());
        }
        if self.visible(true) {
            if self.overlays.grid_dirty {
                self.overlays.grid =
                    grid::upload(&pass, &self.state.grid).unwrap_or_else(|error| {
                        pass.issues.push(format!("Floor grid: {error:#}"));
                        None
                    });
                self.overlays.grid_dirty = false;
            }
            draws.extend(self.overlays.grid.as_ref());
        }
        draws
    }
}

fn dds<'a>(vfs: &'a Vfs, name: &str) -> Result<Cow<'a, [u8]>> {
    let instance = name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(byte.to_ascii_lowercase())
    });
    let entries = vfs.instance_matches(types::DDS, instance);
    let entry = entries
        .first()
        .with_context(|| format!("missing {name} DDS"))?;
    vfs.read(entry)
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Leaves,
    Snow,
}

impl Kind {
    fn material(self, gpu: Gpu<'_>, vfs: &Vfs) -> Result<BurntMaterial> {
        match self {
            Self::Leaves => BurntMaterial::from_leaves(
                gpu,
                [
                    &dds(vfs, "leafPuddle1_d")?,
                    &dds(vfs, "leafPuddle2_d")?,
                    &dds(vfs, "leafPuddle3_d")?,
                ],
                &dds(vfs, "BurnedFloorNoise")?,
            ),
            Self::Snow => BurntMaterial::from_dds(
                gpu,
                &dds(vfs, "EP08_terrainSnow_d")?,
                &dds(vfs, "EP08_snowMeltingNoise_d")?,
            ),
        }
    }

    fn mask(self, cells: &[Cover]) -> (Vec<Cover>, Box<[u8; 4096]>) {
        let mut mask = Box::new([0; 4096]);
        let mut shape = Vec::new();
        for &cell in cells {
            let density = match self {
                Self::Leaves => cell.leaves,
                Self::Snow => cell.snow,
            };
            let [x, z] = cell.cell.map(usize::from);
            if density == 0 || x >= 64 || z >= 64 || !cell.heights.iter().all(|v| v.is_finite()) {
                continue;
            }
            mask[z * 64 + x] = density;
            shape.push(Cover {
                leaves: 0,
                snow: 0,
                snow_quarters: match self {
                    Self::Leaves => 0,
                    Self::Snow => cell.snow_quarters,
                },
                ..cell
            });
        }
        (shape, mask)
    }

    fn triangles(self, shape: &[Cover]) -> Vec<BurntVertex> {
        let mut vertices = Vec::with_capacity(6 * shape.len());
        let code = match self {
            Self::Leaves => -1.,
            Self::Snow => -2.,
        };
        for cell in shape {
            let [x, z] = cell.cell.map(f32::from);
            let [nw, sw, se, ne] = cell.heights;
            // Match the floor surface's diagonal and decal lift.
            let order = if nw + se > sw + ne {
                [0, 1, 2, 0, 2, 3]
            } else {
                [1, 2, 3, 1, 3, 0]
            };
            // The centre lies on that diagonal, which is the higher one.
            let centre = (nw + se).max(sw + ne) / 2.;
            let corners = [
                [x, nw, z],
                [x, sw, z + 1.],
                [x + 1., se, z + 1.],
                [x + 1., ne, z],
                [x + 0.5, centre, z + 0.5],
            ];
            let mut push = |indices: &[usize]| {
                vertices.extend(indices.iter().map(|&index| {
                    let [x, y, z] = corners[index];
                    BurntVertex {
                        position: [x, y + 0.01, z],
                        room: [0., 0., 0., code],
                        light_uv: [0.; 2],
                    }
                }));
            };
            if matches!(self, Self::Leaves) || cell.snow_quarters == 15 {
                push(&order);
                continue;
            }
            for (side, quarter) in [8, 4, 2, 1].into_iter().enumerate() {
                if cell.snow_quarters & quarter != 0 {
                    push(&[side, (side + 1) % 4, 4]);
                }
            }
        }
        vertices
    }
}

#[derive(Default)]
struct Ground {
    material: Option<BurntMaterial>,
    shape: Vec<Cover>,
    draw: Option<BurntFloor>,
    failed: bool,
}

impl Ground {
    fn update(&mut self, pass: &Pass<'_>, kind: Kind, cells: &[Cover]) -> Result<()> {
        if self.failed {
            return Ok(());
        }
        let (shape, mask) = kind.mask(cells);
        if shape.is_empty() {
            self.draw = None;
            self.shape.clear();
            return Ok(());
        }
        if shape != self.shape || self.draw.is_none() {
            let material = match &self.material {
                Some(material) => material,
                None => self.material.insert(kind.material(pass.gpu, pass.vfs)?),
            };
            let vertices = kind.triangles(&shape);
            self.draw = Some(
                pass.renderer
                    .burnt_floor(pass.gpu.0, material, &vertices, None)?,
            );
            self.shape = shape;
        }
        if let Some(draw) = &self.draw {
            draw.write_mask(pass.gpu.1, &mask);
        }
        Ok(())
    }
}

fn roof_lights(pass: &Pass<'_>, lights: HouseLights) -> Result<Option<BurntFloor>> {
    let Some(structures) = pass.structures.filter(|_| lights.enabled != 0) else {
        return Ok(None);
    };
    let vertices = eaves::triangles(structures, lights);
    if vertices.is_empty() {
        return Ok(None);
    }
    let name = if lights.style == 0 {
        "holidayLightsHanging_imposter"
    } else {
        "holidayLightsStrip_imposter"
    };
    let strip = dds(pass.vfs, name)?;
    let material = BurntMaterial::from_dds(pass.gpu, &strip, &strip)?;
    pass.renderer
        .burnt_floor(pass.gpu.0, &material, &vertices, None)
        .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roof_edit_requires_a_new_outline_only_while_the_lights_are_on() {
        let mut weather = Weather::default();
        weather.changed_structure();
        assert!(!weather.overlays.lights_dirty);
        weather.state.environment.lights.enabled = 1;
        weather.changed_structure();
        assert!(weather.overlays.lights_dirty);
    }

    #[test]
    fn ground_masks_are_independent_and_updates_keep_their_geometry() {
        let leaf = Cover {
            cell: [63, 5],
            heights: [1., 2., 3., 4.],
            leaves: 87,
            ..Default::default()
        };
        let edge = Cover {
            cell: [0, 63],
            snow: 200,
            snow_quarters: 15,
            ..Default::default()
        };
        let (shape, mask) = Kind::Leaves.mask(&[leaf, edge]);
        let (snow, frost) = Kind::Snow.mask(&[leaf, edge]);
        assert_eq!((mask[383], frost[4032]), (87, 200));
        assert_eq!((mask[4032], frost[383]), (0, 0));
        assert_eq!(Kind::Leaves.triangles(&shape).len(), 6);
        assert_eq!(snow[0].cell, [0, 63]);
        assert_eq!(Kind::Snow.triangles(&snow).len(), 6);
        assert_eq!(Kind::Leaves.mask(&[Cover { leaves: 1, ..leaf }]).0, shape);
    }

    #[test]
    fn snow_draws_only_the_open_quarters_on_the_floor_surface() {
        let cell = Cover {
            cell: [2, 5],
            snow: 200,
            // Towards -z and towards -x.
            snow_quarters: 1 | 8,
            heights: [1., 2., 3., 2.5],
            ..Default::default()
        };
        let (shape, _) = Kind::Snow.mask(&[cell]);
        let drawn: Vec<_> = Kind::Snow
            .triangles(&shape)
            .iter()
            .map(|vertex| vertex.position)
            .collect();
        let [nw, sw, ne] = [[2., 1.01, 5.], [2., 2.01, 6.], [3., 2.51, 5.]];
        // The floor folds along the higher diagonal, from 2 to 2.5.
        let centre = [2.5, 2.26, 5.5];
        assert_eq!(drawn, [nw, sw, centre, ne, nw, centre]);
        // Another set of quarters needs new geometry.
        let other = Cover {
            snow_quarters: 1,
            ..cell
        };
        assert_ne!(Kind::Snow.mask(&[other]).0, shape);
    }
}
