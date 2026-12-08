use std::collections::BTreeMap;

use anyhow::{Context, Result};
use glam::{Vec2, Vec3};
use oh_dbpf::Tgi;
use oh_formats::rcol::{Mesh, MeshPart};
use oh_render::preview::{
    prepare_mesh, wgpu, GpuMesh, PreparedMesh, PreparedTexture, PreviewRenderer,
};
use oh_world::lot::{Axis, GridRect, LotSpec, MaterialSpec, RoofShape, WallSpec};

use super::{load_lot_images, TextureErrors};

/// Surface type associated with an authored structure and one mesh draw range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructureKind {
    Wall,
    Floor,
    Roof,
}

/// Stable attribution for a structure draw range.
pub struct StructurePart {
    pub kind: StructureKind,
    pub id: u32,
    pub level: u32,
    pub material: u32,
    cut_plane: Option<(Vec2, Vec2)>,
}

/// Shows the full building or opens a particular level by its authored ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildingView {
    Exterior,
    Cutaway(u32),
}

/// Controls roof visibility independently of the wall cutaway.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoofVisibility {
    Always,
    ExteriorOnly,
    Hidden,
}

/// Static mesh and draw metadata for one authored building.
pub struct Structures {
    materials: Vec<MaterialSpec>,
    mesh: PreparedMesh,
    parts: Vec<StructurePart>,
    elevations: BTreeMap<u32, f32>,
}

impl Structures {
    pub(crate) fn translate_horizontal(&mut self, [x, z]: [f32; 2]) {
        self.mesh.translate([x, 0., z]);
        for part in &mut self.parts {
            if let Some((origin, _)) = &mut part.cut_plane {
                *origin += Vec2::new(x, z);
            }
        }
    }

    /// Returns the static geometry for all building parts.
    pub fn mesh(&self) -> &PreparedMesh {
        &self.mesh
    }

    /// Returns metadata in the same order as the draw ranges.
    pub fn parts(&self) -> &[StructurePart] {
        &self.parts
    }

    /// Uploads static draw ranges and their materials, using color fallback on lookup errors.
    pub fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &PreviewRenderer,
        load_texture: impl FnMut(Tgi) -> Result<PreparedTexture>,
    ) -> Result<(GpuMesh, TextureErrors)> {
        let used = self.parts.iter().map(|part| part.material).collect();
        let (images, errors) = load_lot_images(&self.materials, &used, load_texture);
        let slots: BTreeMap<_, _> = images
            .keys()
            .enumerate()
            .map(|(index, &id)| (id, index))
            .collect();
        let assignments: Vec<_> = self
            .parts
            .iter()
            .map(|part| Some(slots[&part.material]))
            .collect();
        let materials =
            renderer.upload_images(device, queue, &images.into_values().collect::<Vec<_>>());
        let gpu = renderer.upload(device, &self.mesh, &materials, &assignments)?;
        Ok((gpu, errors))
    }

    /// Selects existing draw ranges from a world-space eye position.
    pub fn visible_parts(
        &self,
        eye: [f32; 3],
        view: BuildingView,
        roofs: RoofVisibility,
        visible: &mut Vec<usize>,
    ) -> Result<()> {
        let selected = match view {
            BuildingView::Exterior => None,
            BuildingView::Cutaway(level) => Some((
                level,
                *self
                    .elevations
                    .get(&level)
                    .context("unknown cutaway level")?,
            )),
        };
        let eye = Vec2::new(eye[0], eye[2]);
        visible.clear();
        visible.extend(self.parts.iter().enumerate().filter_map(|(index, part)| {
            if part.kind == StructureKind::Roof {
                return match roofs {
                    RoofVisibility::Always => Some(index),
                    RoofVisibility::ExteriorOnly if selected.is_none() => Some(index),
                    _ => None,
                };
            }
            if let Some((level, elevation)) = selected {
                if part.level == level {
                    if part
                        .cut_plane
                        .is_some_and(|(origin, outward)| (eye - origin).dot(outward) > 0.)
                    {
                        return None;
                    }
                } else if self.elevations[&part.level] >= elevation {
                    return None;
                }
            }
            Some(index)
        }));
        Ok(())
    }
}

/// Builds wall surfaces, floors and roofs once from validated lot coordinates.
pub fn prepare_structures(lot: &LotSpec) -> Result<Option<Structures>> {
    lot.validate()?;
    let elevations: BTreeMap<_, _> = lot
        .levels
        .iter()
        .map(|level| (level.id, level.elevation))
        .collect();
    let rooms: BTreeMap<_, _> = lot
        .rooms
        .iter()
        .map(|room| (room.id, room.bounds))
        .collect();
    let mut level_bounds: BTreeMap<u32, GridRect> = BTreeMap::new();
    for floor in &lot.floors {
        level_bounds
            .entry(floor.level)
            .and_modify(|bounds| {
                for axis in 0..2 {
                    bounds.min[axis] = bounds.min[axis].min(floor.bounds.min[axis]);
                    bounds.max[axis] = bounds.max[axis].max(floor.bounds.max[axis]);
                }
            })
            .or_insert(floor.bounds);
    }
    let center = |bounds: GridRect| {
        (grid_point(bounds.min, lot.cell_size) + grid_point(bounds.max, lot.cell_size)) * 0.5
    };
    let mut mesh = Mesh::default();
    let mut parts = Vec::new();
    for wall in &lot.walls {
        let first = mesh.indices.len();
        let from = grid_point(wall.from, lot.cell_size);
        let to = grid_point(wall.to, lot.cell_size);
        let inside = center(
            wall.room
                .map(|id| rooms[&id])
                .or_else(|| level_bounds.get(&wall.level).copied())
                .unwrap_or(GridRect {
                    min: [0, 0],
                    max: lot.size,
                }),
        );
        let along = to - from;
        let side = along.perp().normalize();
        let interior = (inside - from).dot(side);
        let cut_plane =
            (interior.abs() > lot.cell_size * 1e-5).then(|| (from, -side * interior.signum()));
        wall_faces(&mut mesh, wall, from, to, elevations[&wall.level]);
        push_part(
            &mut mesh,
            &mut parts,
            first,
            StructurePart {
                kind: StructureKind::Wall,
                id: wall.id,
                level: wall.level,
                material: wall.material,
                cut_plane,
            },
        );
    }
    for floor in &lot.floors {
        let first = mesh.indices.len();
        horizontal_faces(
            &mut mesh,
            floor.bounds,
            lot.cell_size,
            elevations[&floor.level],
            RoofShape::Flat,
        );
        push_part(
            &mut mesh,
            &mut parts,
            first,
            StructurePart {
                kind: StructureKind::Floor,
                id: floor.id,
                level: floor.level,
                material: floor.material,
                cut_plane: None,
            },
        );
    }
    for roof in &lot.roofs {
        let first = mesh.indices.len();
        horizontal_faces(
            &mut mesh,
            roof.bounds,
            lot.cell_size,
            elevations[&roof.level] + roof.offset,
            roof.shape,
        );
        push_part(
            &mut mesh,
            &mut parts,
            first,
            StructurePart {
                kind: StructureKind::Roof,
                id: roof.id,
                level: roof.level,
                material: roof.material,
                cut_plane: None,
            },
        );
    }
    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(Structures {
        materials: lot.materials.clone(),
        mesh: prepare_mesh(&mesh)?,
        parts,
        elevations,
    }))
}

fn grid_point([x, z]: [u32; 2], size: f32) -> Vec2 {
    Vec2::new(x as f32, z as f32) * size
}

fn xyz(point: Vec2, y: f32) -> Vec3 {
    Vec3::new(point.x, y, point.y)
}

fn push_part(mesh: &mut Mesh, parts: &mut Vec<StructurePart>, first: usize, part: StructurePart) {
    if first < mesh.indices.len() {
        mesh.parts.push(MeshPart {
            name: part.id,
            indices: first..mesh.indices.len(),
            flags: 0,
            materials: Vec::new(),
            textures: Vec::new(),
        });
        parts.push(part);
    }
}

fn wall_faces(mesh: &mut Mesh, wall: &WallSpec, from: Vec2, to: Vec2, elevation: f32) {
    let mut columns = vec![0., 1.];
    for opening in &wall.openings {
        columns.extend(opening.along);
    }
    columns.sort_by(f32::total_cmp);
    columns.dedup();
    let mut openings: Vec<_> = wall.openings.iter().collect();
    openings.sort_by(|a, b| a.vertical[0].total_cmp(&b.vertical[0]));
    for column in columns.windows(2) {
        let [left, right] = [column[0], column[1]];
        let gaps = openings
            .iter()
            .filter(|opening| opening.along[0] <= left && opening.along[1] >= right)
            .map(|opening| opening.vertical);
        let front = from.lerp(to, left);
        let back = from.lerp(to, right);
        let mut bottom = 0.;
        for [top, next] in gaps.chain([[wall.height, wall.height]]) {
            if top > bottom {
                let positions = [
                    xyz(front, elevation + bottom),
                    xyz(back, elevation + bottom),
                    xyz(back, elevation + top),
                    xyz(front, elevation + top),
                ];
                let v_bottom = 1. - bottom / wall.height;
                let v_top = 1. - top / wall.height;
                push_face(
                    mesh,
                    &positions,
                    &[
                        [left, v_bottom],
                        [right, v_bottom],
                        [right, v_top],
                        [left, v_top],
                    ],
                );
            }
            bottom = bottom.max(next);
        }
    }
}

fn horizontal_faces(
    mesh: &mut Mesh,
    bounds: GridRect,
    cell: f32,
    elevation: f32,
    shape: RoofShape,
) {
    let min = grid_point(bounds.min, cell);
    let max = grid_point(bounds.max, cell);
    let mut surface = |uv: [[f32; 2]; 4], heights: [f32; 4]| {
        let positions = std::array::from_fn::<_, 4, _>(|i| {
            xyz(
                min + (max - min) * Vec2::from_array(uv[i]),
                elevation + heights[i],
            )
        });
        push_face(mesh, &positions, &uv);
    };
    let [a, b, c, d] = [[0., 0.], [0., 1.], [1., 1.], [1., 0.]];
    match shape {
        RoofShape::Flat => surface([a, b, c, d], [0.; 4]),
        RoofShape::Gable {
            axis: Axis::X,
            rise,
        } => {
            let [e, f] = [[0., 0.5], [1., 0.5]];
            surface([a, e, f, d], [0., rise, rise, 0.]);
            surface([e, b, c, f], [rise, 0., 0., rise]);
            let middle = (min.y + max.y) * 0.5;
            for (x, z0, z1) in [(min.x, min.y, max.y), (max.x, max.y, min.y)] {
                gable_end(
                    mesh,
                    Vec2::new(x, z0),
                    Vec2::new(x, z1),
                    Vec2::new(x, middle),
                    elevation,
                    rise,
                );
            }
        }
        RoofShape::Gable {
            axis: Axis::Z,
            rise,
        } => {
            let [e, f] = [[0.5, 0.], [0.5, 1.]];
            surface([a, b, f, e], [0., 0., rise, rise]);
            surface([e, f, c, d], [rise, rise, 0., 0.]);
            let middle = (min.x + max.x) * 0.5;
            for (z, x0, x1) in [(min.y, max.x, min.x), (max.y, min.x, max.x)] {
                gable_end(
                    mesh,
                    Vec2::new(x0, z),
                    Vec2::new(x1, z),
                    Vec2::new(middle, z),
                    elevation,
                    rise,
                );
            }
        }
    }
}

fn gable_end(mesh: &mut Mesh, left: Vec2, right: Vec2, ridge: Vec2, elevation: f32, rise: f32) {
    push_face(
        mesh,
        &[
            xyz(left, elevation),
            xyz(right, elevation),
            xyz(ridge, elevation + rise),
        ],
        &[[0., 1.], [1., 1.], [0.5, 0.]],
    );
}

fn push_face(mesh: &mut Mesh, positions: &[Vec3], uv: &[[f32; 2]]) {
    let Some(normal) = (positions[1] - positions[0])
        .cross(positions[2] - positions[0])
        .try_normalize()
    else {
        return;
    };
    let first = mesh.positions.len() as u32;
    mesh.positions
        .extend(positions.iter().map(|point| point.to_array()));
    mesh.normals
        .extend(positions.iter().map(|_| normal.to_array()));
    mesh.uvs.extend_from_slice(uv);
    for corner in 1..positions.len() as u32 - 1 {
        mesh.indices
            .extend([first, first + corner, first + corner + 1]);
    }
}
