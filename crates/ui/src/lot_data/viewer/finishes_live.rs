//! The saved building is immutable. Reapply the current changes to a fresh
//! ECS snapshot and replace its GPU mesh only when those changes differ.

use super::*;
use oh_world::lot::{AssetKey, FloorSpec, GridRect, MaterialSpec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceMaterial {
    pub kind: u32,
    pub owner: u64,
    pub layer: u32,
    pub tile: [i32; 2],
    pub edge: u32,
    pub side: u32,
    pub diffuse: Tgi,
}

pub(super) struct Building {
    pub(super) revision: u64,
    pub(super) active: Vec<SurfaceMaterial>,
    pub(super) built: u64,
    pub(super) stilts: BTreeMap<u32, u32>,
    pub(super) stairs: BTreeMap<u32, (u64, Option<u32>)>,
}

type Walls = BTreeMap<u32, [u32; 2]>;
type Floors = BTreeMap<u32, structures::FloorDetail>;

/// An unpainted ground cell has no floor entity. Create a sector mesh at
/// its actual terrain heights. The small offset prevents the terrain's
/// existing coplanar mesh from winning the depth test.
fn add_ground_cell(
    lot: &mut LotSpec,
    layer: u32,
    tile: [u32; 2],
    floors: &mut Floors,
    material: u32,
) -> Option<usize> {
    if tile[0] >= lot.size[0] || tile[1] >= lot.size[1] || !lot.levels.iter().any(|l| l.id == layer)
    {
        return None;
    }
    let id = lot
        .floors
        .iter()
        .map(|f| f.id)
        .max()
        .map_or(Some(0), |id| id.checked_add(1))?;
    let [x, z] = tile;
    let corners = [[x, z], [x, z + 1], [x + 1, z + 1], [x + 1, z]];
    let elevations =
        corners.map(|[x, z]| lot.terrain.heights[(z * (lot.size[0] + 1) + x) as usize] + 0.001);
    let index = lot.floors.len();
    lot.floors.push(FloorSpec {
        id,
        level: layer,
        bounds: GridRect {
            min: tile,
            max: [x + 1, z + 1],
        },
        material,
    });
    floors.insert(
        id,
        structures::FloorDetail {
            elevations: Some(elevations),
            sectors: Some([None; 4]),
            ..Default::default()
        },
    );
    Some(index)
}

fn update_tile(
    lot: &mut LotSpec,
    floors: &mut Floors,
    row: SurfaceMaterial,
    material: u32,
    ground: u32,
) {
    let (Ok(x), Ok(z)) = (u32::try_from(row.tile[0]), u32::try_from(row.tile[1])) else {
        return;
    };
    let Some(index) = lot
        .floors
        .iter()
        .position(|floor| {
            floor.level == row.layer
                && floor.bounds.min == [x, z]
                && floor.bounds.max == [x + 1, z + 1]
        })
        .or_else(|| {
            if row.kind == 2 && row.layer == ground && row.diffuse.type_id != 0 {
                add_ground_cell(lot, row.layer, [x, z], floors, material)
            } else {
                None
            }
        })
    else {
        return;
    };
    let floor = &lot.floors[index];
    let detail = floors.entry(floor.id).or_default();
    let painted = (row.diffuse.type_id != 0).then_some(material);
    if row.kind == 8 {
        detail.ceiling[row.side as usize] = painted;
    } else {
        detail.sectors.get_or_insert([Some(floor.material); 4])[row.side as usize] = painted;
    }
}

fn update_wall(
    (lot, gables): (&LotSpec, &[structures::GableWall]),
    walls: &mut Walls,
    row: SurfaceMaterial,
    material: u32,
) {
    let id = if row.kind == 7 {
        row.edge | installed::PLATFORM_WALL_ID
    } else {
        row.edge
    };
    let wall = lot.walls.iter().find(|w| w.id == id);
    let gable = || gables.iter().any(|gable| gable.id == id).then_some(0);
    let Some(plain) = wall.map(|wall| wall.material).or_else(gable) else {
        return;
    };
    if row.kind == 3 {
        walls.entry(id).or_insert([plain; 2])[row.side as usize] = if row.diffuse.type_id == 0 {
            plain
        } else {
            material
        };
    } else {
        walls.insert(id, [material; 2]);
    }
}

impl Building {
    /// The designs of the stairs and stilts, by placement.
    pub(super) fn stairs(&self, rows: &[SurfaceMaterial]) -> BTreeMap<u32, Tgi> {
        let of = |kinds: [u32; 2]| rows.iter().filter(move |row| kinds.contains(&row.kind));
        let styles: BTreeMap<_, _> = of([5, 6])
            .map(|row| {
                let part = (row.owner, (row.kind == 6).then_some(row.side));
                (part, row.diffuse)
            })
            .collect();
        let stilts: BTreeMap<_, _> = of([9, 9]).map(|row| (row.edge, row.diffuse)).collect();
        let steps = (self.stairs.iter()).filter_map(|(&id, part)| Some((id, *styles.get(part)?)));
        let stilts =
            (self.stilts.iter()).filter_map(|(&id, group)| Some((id, *stilts.get(group)?)));
        steps.chain(stilts).collect()
    }
}

/// Leaves the rows that change the mesh of the building.
pub(super) fn keep_surfaces(rows: &mut Vec<SurfaceMaterial>) {
    rows.retain(|row| match row.kind {
        2 | 8 => row.side < 4,
        3 => row.side < 2,
        4 | 7 => true,
        _ => false,
    });
}

pub(super) struct Painted {
    pub(super) structures: Option<Structures>,
    /// The designs that the live finishes bring.
    pub(super) designs: BTreeSet<Tgi>,
    pub(super) cuts: installed::openings::Geometry,
}

/// The mesh of the building with its live openings and `rows`.
pub(super) fn paint(
    base: &mut build_update::Building,
    lot: &mut LotSpec,
    vfs: &Vfs,
    lowest_level: i32,
    rows: &[SurfaceMaterial],
) -> Result<Painted> {
    let near = &mut base.roof_details.near;
    let cuts = (base.saved).apply(lot, near, vfs, lowest_level, &base.overrides);
    let mut walls = base.finishes.walls.clone();
    let mut floors = base.finishes.floors.clone();
    let ground = lowest_level.unsigned_abs();
    let mut ids = BTreeMap::new();
    let mut highest = lot.materials.iter().map(|m| m.id).max().unwrap_or(0);
    for &row in rows {
        let material = if row.diffuse.type_id == 0 {
            0
        } else {
            match ids.entry(row.diffuse) {
                std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    highest = highest
                        .checked_add(1)
                        .context("building material ID overflow")?;
                    lot.materials.push(MaterialSpec {
                        id: highest,
                        color: [128, 128, 128, 255],
                        texture: Some(AssetKey(row.diffuse)),
                    });
                    *entry.insert(highest)
                }
            }
        };
        match row.kind {
            2 | 8 => update_tile(lot, &mut floors, row, material, ground),
            3 | 4 | 7 => update_wall((lot, &base.roof_details.near), &mut walls, row, material),
            _ => (),
        }
    }
    let structures = prepare_with_openings(
        lot,
        &base.roof_details,
        &walls,
        &floors,
        &base.room_surfaces,
        &base.wall_heights,
        &cuts,
    )?;
    Ok(Painted {
        structures,
        designs: ids.into_keys().collect(),
        cuts,
    })
}

impl OpenLot {
    /// A single revision is published for a whole flood, drag, undo or redo.
    pub fn refresh_finishes(
        &mut self,
        (device, queue, preview): (&wgpu::Device, &wgpu::Queue, &PreviewRenderer),
        visit: impl FnOnce(u64) -> (u64, Vec<SurfaceMaterial>),
        mut image: impl FnMut(Tgi) -> Result<Option<PreparedTexture>>,
    ) -> Result<()> {
        let Some(building) = self.finishes_live.as_mut() else {
            return Ok(());
        };
        // A new opening mask replaces the structure mesh, so replay active
        // surface changes before the roof updater reads the new geometry.
        let Some(base) = self.build.as_mut().filter(|build| !build.cleared) else {
            return Ok(());
        };
        let rebuilt = base.revision != building.built;
        let (revision, mut rows) = visit(if rebuilt { 0 } else { building.revision });
        if !rebuilt && building.revision == revision {
            return Ok(());
        }
        let stairs = self.objects.design_stairs();
        *stairs = building.stairs(&rows);
        if let Some(probe) = &mut self.exterior_probe {
            probe.objects.design_stairs().clone_from(stairs);
            probe.requested_at = None;
        }
        keep_surfaces(&mut rows);
        if building.active == rows && (!rebuilt || rows.is_empty()) {
            building.built = base.revision;
            building.revision = revision;
            return Ok(());
        }
        let mut lot = self
            .scene
            .snapshot()
            .context("lot has no construction snapshot")?;
        let lowest = self.lot_lighting_lowest_level;
        let painted = paint(base, &mut lot, self.assets.vfs(), lowest, &rows)?;
        self.structures = if let Some(structures) = painted.structures {
            let load = |key| {
                if painted.designs.contains(&key) {
                    return image(key)?.context("missing composed finish");
                }
                let (roof, finishes) = (&base.roof_details, &base.finishes);
                build_update::material(roof, finishes, self.assets.vfs(), key, base.textures)
            };
            let (mesh, issues) =
                structures.upload_keeping(device, queue, preview, &mut base.images, load)?;
            self.structure_issues.extend(
                issues
                    .into_iter()
                    .map(|(id, err)| format!("Surface material {id}: {err}")),
            );
            Some((structures, mesh))
        } else {
            None
        };
        self.interior_lightmaps.invalidate();
        self.weather.changed_structure();
        building.built = base.revision;
        building.active = rows;
        building.revision = revision;
        Ok(())
    }
}
