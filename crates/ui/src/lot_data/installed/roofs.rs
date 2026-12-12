use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, objd, rcol, texture, types};
use oh_render::preview::{PixelLayout, PreparedTexture};
use oh_vfs::Vfs;
use oh_world::lot::{AssetKey, Axis, GridRect, LotSpec, MaterialSpec, RoofShape, RoofSpec};

use super::{grid_point, lot_context::DistanceSources, resource};
use crate::lot_data::structures::{GableWall, RoofWallFace, RoofWalls};

const DISTANCE_MODEL_GROUP: u32 = 0x00b0_c507;

pub(crate) struct UpperEdge {
    /// Wall graph edge ID, which also keys the edge's side finishes.
    pub id: u32,
    pub level: u32,
    pub points: [[u32; 2]; 2],
}

pub(crate) struct RoofResources {
    roof: lot::Roof,
    keys: BTreeMap<u16, Tgi>,
    instance: u64,
    world: PathBuf,
    base_world: Option<PathBuf>,
}

#[derive(Default)]
pub(crate) struct Gables {
    /// Distance-model copies of the gable ends that have no finished wall edges.
    pub walls: Vec<RoofWalls>,
    /// Gable ends built as walls from their finished wall graph edges.
    pub near: Vec<GableWall>,
    pub skipped: usize,
    /// Distance-model atlas with its background padded around the model's triangles.
    pub atlas: Option<(Tgi, PreparedTexture)>,
}

pub(crate) fn read(
    package: &Package,
    world: &Path,
    base_world: Option<&Path>,
    key: Tgi,
) -> Result<RoofResources> {
    let roof = lot::parse_roof(&resource(
        package,
        lot::companion_key(key, types::LOT_ROOF),
    )?)?;
    let bytes = resource(package, lot::companion_key(key, types::LOT_KEYS))?;
    let keys = lot::parse_key_table(&bytes)?.keys;
    Ok(RoofResources {
        roof,
        keys,
        instance: key.instance,
        world: world.to_path_buf(),
        base_world: base_world.map(Path::to_path_buf),
    })
}

impl RoofResources {
    /// Imports the supported roof shapes and identifies a gable with a verified atlas.
    pub(crate) fn apply(&self, world: &mut LotSpec, vfs: &Vfs) -> (Vec<String>, Option<u32>) {
        let mut issues = Vec::new();
        let mut atlas_gable = None;
        for piece in &self.roof.pieces {
            match self.surface(world, vfs, piece) {
                Ok((mut roof, texture)) => {
                    let material = world.materials.len() as u32;
                    world.materials.push(MaterialSpec {
                        id: material,
                        color: [128, 128, 128, 255],
                        texture: Some(AssetKey(texture)),
                    });
                    roof.material = material;
                    // The atlas layout is known for an unobstructed TallGable.
                    if self.roof.pieces.len() == 1 {
                        match check_gable_atlas(vfs, texture) {
                            Ok(()) => atlas_gable = Some(roof.id),
                            Err(error) => issues.push(format!("Roof {} atlas: {error:#}", roof.id)),
                        }
                    }
                    world.roofs.push(roof);
                }
                Err(error) => issues.push(format!("Roof {}: {error:#}", piece.id)),
            }
        }
        (issues, atlas_gable)
    }

    /// Builds the gable end walls of each roof over a full row of upper wall edges.
    ///
    /// The original near lot renderer draws these edges as walls with the finishes in
    /// `finishes` and a sloped top; their contour is read from the distance model, which
    /// the game renders from the same walls. An end whose edges lack finishes falls back
    /// to the distance-model triangles and their atlas.
    pub(in crate::lot_data) fn gable_walls(
        &self,
        world: &mut LotSpec,
        edges: &[UpperEdge],
        finishes: &BTreeMap<u32, [u32; 2]>,
    ) -> Result<Gables> {
        if edges.is_empty() {
            return Ok(Gables::default());
        }
        let atlas = Tgi {
            type_id: types::DDS,
            group: DISTANCE_MODEL_GROUP,
            instance: self.instance,
        };
        let model_key = Tgi {
            type_id: types::MODL,
            ..atlas
        };
        let sources = DistanceSources::open(&self.world, self.base_world.as_deref())?;
        let package = sources.for_lot(self.instance);
        let bytes = resource(package, model_key)?;
        let model = rcol::parse(&bytes)?;
        let lod = model
            .lods()?
            .into_iter()
            .next()
            .context("missing lot distance LOD")?;
        let mesh = model.decode_lod(&lod, |key| resource(package, key).ok())?;
        let mut used = vec![false; edges.len()];
        let mut walls = Vec::new();
        let mut near = Vec::new();
        let material = world.materials.len() as u32;
        for roof in &world.roofs {
            let RoofShape::GableSurface { axis, rise, .. } = roof.shape else {
                continue;
            };
            let axis = match axis {
                Axis::X => 0,
                Axis::Z => 1,
            };
            let span_axis = 1 - axis;
            let base = world
                .levels
                .iter()
                .find(|level| level.id == roof.level)
                .context("missing gable wall elevation")?
                .elevation;
            for (end, outward) in [(roof.bounds.min[axis], -1.), (roof.bounds.max[axis], 1.)] {
                let Some(chain) = end_edges(edges, roof, axis, end) else {
                    continue;
                };
                let side_faces = |outward| {
                    end_faces(
                        &mesh,
                        atlas,
                        axis,
                        (end as f32, outward),
                        [roof.bounds.min[span_axis], roof.bounds.max[span_axis]].map(|n| n as f32),
                        [base, base + roof.offset + rise],
                    )
                };
                let outer = side_faces(outward);
                let Some(&([corner, ..], _)) = outer.first() else {
                    continue;
                };
                for &index in &chain {
                    used[index] = true;
                }
                let span = [roof.bounds.min[span_axis], roof.bounds.max[span_axis]];
                let wall_height = world
                    .levels
                    .iter()
                    .map(|level| level.elevation)
                    .filter(|&elevation| elevation < base)
                    .max_by(f32::total_cmp)
                    .map(|below| base - below);
                if let (Some(height), Some(top), true) = (
                    wall_height,
                    gable_contour(&outer, span_axis, span),
                    chain
                        .iter()
                        .all(|&index| finishes.contains_key(&edges[index].id)),
                ) {
                    for &index in &chain {
                        let edge = &edges[index];
                        let [from, to] = edge.points;
                        // The front side faces (to - from).perp().
                        let perp = [
                            -(to[1] as f32 - from[1] as f32),
                            to[0] as f32 - from[0] as f32,
                        ];
                        near.push(GableWall {
                            roof_id: roof.id,
                            id: edge.id,
                            level: edge.level,
                            from,
                            to,
                            base,
                            top: edge.points.map(|point| top(point[span_axis] as f32)),
                            height,
                            front_outside: perp[axis] * outward > 0.,
                            free: edge.points.map(|point| span.contains(&point[span_axis])),
                        });
                    }
                    continue;
                }
                // Both copies share the end plane. Each is drawn only from its own side,
                // so the inner texture is seen from inside and they never fight for depth.
                let origin = glam::Vec2::new(corner[0], corner[2]);
                let mut normal = glam::Vec2::ZERO;
                normal[axis] = outward;
                for (faces, front) in [(outer, true), (side_faces(-outward), false)] {
                    if !faces.is_empty() {
                        walls.push(RoofWalls {
                            roof_id: roof.id,
                            material,
                            faces,
                            facing: Some((origin, normal, front)),
                        });
                    }
                }
            }
        }
        let skipped = used.iter().filter(|used| !**used).count();
        let atlas = if walls.is_empty() {
            None
        } else {
            let data = padded_atlas(&resource(package, atlas)?, &mesh, atlas)?;
            world.materials.push(MaterialSpec {
                id: material,
                color: [128, 128, 128, 255],
                texture: Some(AssetKey(atlas)),
            });
            Some((atlas, data))
        };
        Ok(Gables {
            walls,
            near,
            skipped,
            atlas,
        })
    }

    fn surface(
        &self,
        world: &LotSpec,
        vfs: &Vfs,
        piece: &lot::RoofPiece,
    ) -> Result<(RoofSpec, Tgi)> {
        let style_key = self
            .key(piece.shape_ref, types::ROOF_STYLE)
            .context("missing roof style")?;
        let style = objd::parse_roof_style(&read_catalog(vfs, style_key)?)?;
        ensure!(
            style.kind == 2 && style.flags == 0,
            "unsupported roof shape {}",
            style.kind
        );
        let level = u32::try_from(piece.floors[0])?;
        ensure!(
            piece.floors[0] == piece.floors[1]
                && world.levels.iter().any(|floor| floor.id == level),
            "roof needs a matching floor plane"
        );
        let a = grid_point(piece.start, world.size).context("unsupported roof start point")?;
        let b = grid_point(piece.end, world.size).context("unsupported roof end point")?;
        let span = [a[0].abs_diff(b[0]), a[1].abs_diff(b[1])];
        ensure!(
            span[0] != span[1] && span.iter().all(|&side| side > 0),
            "unsupported roof span"
        );
        ensure!(
            (0. ..0.499).contains(&piece.height) && piece.height > 0.,
            "unsupported roof pitch"
        );
        let axis = if span[0] > span[1] { Axis::Z } else { Axis::X };
        let roof = RoofSpec {
            id: piece.id,
            level,
            bounds: GridRect {
                min: std::array::from_fn(|i| a[i].min(b[i])),
                max: std::array::from_fn(|i| a[i].max(b[i])),
            },
            // Tall gable eaves at the wall line are 0.5 m above the plane less
            // the 0.42 m roof surface offset. Pitch is rise per half-cell.
            offset: 0.5 - 0.42,
            material: 0,
            shape: RoofShape::GableSurface {
                axis,
                rise: span[0].max(span[1]) as f32 * piece.height,
                overhang: 0.5,
            },
        };
        let pattern = self
            .key(self.roof.material_refs[0], types::ROOF_PATTERN)
            .or(style.default_pattern)
            .context("missing roof pattern")?;
        let proxy = objd::parse_roof_pattern(&read_catalog(vfs, pattern)?)?[0]
            .context("missing roof top material proxy")?;
        let material = objd::parse_vpxy_references(&read_catalog(vfs, proxy)?)?
            .into_iter()
            .find(|link| link.key.type_id == types::MATD)
            .context("missing roof top MATD")?;
        let bytes = read_catalog(vfs, material.key)?;
        let texture = rcol::parse(&bytes)?
            .material_textures()?
            .into_iter()
            .find(|binding| binding.parameter == rcol::DIFFUSE_MAP)
            .context("missing roof top diffuse map")?;
        Ok((roof, texture.texture))
    }

    fn key(&self, ordinal: u16, type_id: u32) -> Option<Tgi> {
        self.keys
            .get(&ordinal)
            .copied()
            .filter(|key| key.type_id == type_id)
    }
}

fn check_gable_atlas(vfs: &Vfs, key: Tgi) -> Result<()> {
    let bytes = read_catalog(vfs, key)?;
    let atlas = texture::parse(&bytes)?;
    ensure!(
        atlas.face_count() == 1 && atlas.mips()[0].dimensions() == (512, 512),
        "expected a 512 × 512 roof atlas"
    );
    Ok(())
}

/// Reads the top of a gable end from its distance-model triangles: a straight rise from
/// the eave height at both ends of `span` to the peak at its middle.
fn gable_contour(
    faces: &[RoofWallFace],
    span_axis: usize,
    span: [u32; 2],
) -> Option<impl Fn(f32) -> f32> {
    let along = span_axis * 2;
    let [start, end] = span.map(|n| n as f32);
    let middle = (start + end) * 0.5;
    let highest = |at: f32| {
        faces
            .iter()
            .flat_map(|(positions, _)| positions)
            .filter(|point| point[along] == at)
            .map(|point| point[1])
            .max_by(f32::total_cmp)
    };
    let (eave, peak) = (highest(start)?, highest(middle)?);
    (highest(end)? == eave && peak > eave).then_some(move |at: f32| {
        let rise = 1. - (at - middle).abs() / (middle - start);
        eave + (peak - eave) * rise.clamp(0., 1.)
    })
}

fn end_edges(edges: &[UpperEdge], roof: &RoofSpec, axis: usize, end: u32) -> Option<Vec<usize>> {
    let span_axis = 1 - axis;
    (roof.bounds.min[span_axis]..roof.bounds.max[span_axis])
        .map(|cell| {
            edges.iter().position(|edge| {
                let mut span = edge.points.map(|point| point[span_axis]);
                span.sort_unstable();
                edge.level == roof.level
                    && edge.points.iter().all(|point| point[axis] == end)
                    && span == [cell, cell + 1]
            })
        })
        .collect()
}

/// Collects the distance-model gable triangles of one roof end whose winding faces `outward`.
///
/// The model stores each gable twice on the same plane: an outer copy wound and textured
/// for the outside and an inner copy for the inside. Building surfaces are drawn without
/// GPU culling, so the caller keeps the copies in separate draw ranges that are each shown
/// only from their own side; drawing both at once makes them fight for depth.
/// `plane` is the end coordinate and the sign of the wanted facing direction.
fn end_faces(
    mesh: &rcol::Mesh,
    atlas: Tgi,
    axis: usize,
    (plane, outward): (f32, f32),
    span: [f32; 2],
    heights: [f32; 2],
) -> Vec<RoofWallFace> {
    let fixed = axis * 2;
    let along = 2 - fixed;
    let mut faces = Vec::new();
    for part in &mesh.parts {
        if !part.textures.iter().any(|texture| texture.texture == atlas) {
            continue;
        }
        for triangle in mesh.indices[part.indices.clone()].as_chunks::<3>().0 {
            let indices = triangle.map(|index| index as usize);
            let positions = indices.map(|index| mesh.positions[index]);
            let inside = positions.iter().all(|point| {
                point[fixed] == plane
                    && (span[0]..=span[1]).contains(&point[along])
                    && (heights[0]..=heights[1]).contains(&point[1])
            });
            let [a, b, c] = positions.map(glam::Vec3::from_array);
            let faces_out = (b - a).cross(c - a)[fixed] * outward > 0.;
            if inside && faces_out && positions.iter().any(|point| point[1] > heights[0]) {
                faces.push((positions, indices.map(|index| mesh.uvs[index])));
            }
        }
    }
    let vertices = || faces.iter().flat_map(|(positions, _)| positions);
    let has_base = span
        .into_iter()
        .all(|end| vertices().any(|point| point[along] == end && point[1] == heights[0]));
    let middle = (span[0] + span[1]) * 0.5;
    let has_peak = vertices().any(|point| point[along] == middle && point[1] > heights[0]);
    if has_base && has_peak {
        faces
    } else {
        Vec::new()
    }
}

/// Decodes the distance-model atlas and pads its background around the model's triangles.
fn padded_atlas(bytes: &[u8], mesh: &rcol::Mesh, atlas: Tgi) -> Result<PreparedTexture> {
    let image = texture::parse(bytes)?;
    let size = image
        .mips()
        .first()
        .context("atlas has no base level")?
        .dimensions();
    let size = [size.0, size.1];
    let mut data = image.to_rgba8(0)?;
    let triangles = mesh
        .parts
        .iter()
        .filter(|part| part.textures.iter().any(|texture| texture.texture == atlas))
        .flat_map(|part| mesh.indices[part.indices.clone()].as_chunks::<3>().0)
        .map(|triangle| triangle.map(|index| mesh.uvs[index as usize]));
    pad_background(&mut data, size, triangles);
    Ok(PreparedTexture {
        size,
        row_pitch: size[0] * 4,
        layout: PixelLayout::Rgba8,
        data,
    })
}

/// Fills the background that bilinear sampling of `triangles` reads with nearby surface colors.
///
/// The distance-model atlas packs each gable profile into an opaque rectangle cleared to one
/// background color, with no gutter and a single mip level. The baked surface also stops
/// short of the upper triangle edges: toward the eaves the triangles map onto that
/// background, which the roof covers in the distance view but walls up exposes.
///
/// A texel is read by a triangle when its bilinear footprint, one texel around its center,
/// overlaps the triangle. A triangle's background is the most common color among the texels
/// it reads whose centers lie outside every triangle; read texels within one RGB565 step of
/// it are blank. The bake blends the surface into the background along its edge, so surface
/// texels are those inside a triangle that are neither blank nor next to a blank texel.
/// Blank texels and the remaining texels inside a triangle take the mean of their surface
/// neighbours, ring by ring; every other texel keeps its stored color.
fn pad_background(
    rgba: &mut [u8],
    [width, height]: [u32; 2],
    triangles: impl IntoIterator<Item = [[f32; 2]; 3]>,
) {
    fn texel(rgba: &[u8], index: usize) -> [u8; 4] {
        std::array::from_fn(|channel| rgba[index * 4 + channel])
    }
    let (width, height) = (width as usize, height as usize);
    if rgba.len() != width * height * 4 {
        return;
    }
    let triangles: Vec<_> = triangles
        .into_iter()
        .filter_map(|uv| {
            let points = uv.map(|[u, v]| glam::Vec2::new(u * width as f32, v * height as f32));
            let twice_area = (points[1] - points[0]).perp_dot(points[2] - points[0]);
            if !twice_area.is_finite() || twice_area == 0. {
                return None;
            }
            let min = points[0].min(points[1]).min(points[2]) - 1.;
            let max = points[0].max(points[1]).max(points[2]) + 1.;
            let xs = min.x.floor().max(0.) as usize..(max.x.ceil().max(0.) as usize).min(width);
            let ys = min.y.floor().max(0.) as usize..(max.y.ceil().max(0.) as usize).min(height);
            let texels: Vec<_> = ys
                .flat_map(|y| xs.clone().map(move |x| (x, y)))
                .filter_map(|(x, y)| {
                    let center = glam::Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                    overlaps_box(points, center - 1., center + 1.)
                        .then(|| (y * width + x, contains(points, twice_area, center)))
                })
                .collect();
            Some(texels)
        })
        .collect();
    let mut inside = vec![false; width * height];
    for &(index, contained) in triangles.iter().flatten() {
        inside[index] |= contained;
    }
    let mut blank = vec![false; width * height];
    for texels in &triangles {
        let mut counts = BTreeMap::new();
        for &(index, _) in texels.iter().filter(|&&(index, _)| !inside[index]) {
            *counts.entry(texel(rgba, index)).or_insert(0_usize) += 1;
        }
        let Some((background, _)) = counts.into_iter().max_by_key(|&(_, count)| count) else {
            continue;
        };
        for &(index, _) in texels {
            blank[index] |= same_block_color(texel(rgba, index), background);
        }
    }
    // Surface texels touching the background were baked as blends with it.
    let mut surface: Vec<_> = (0..width * height)
        .map(|index| {
            let (x, y) = (index % width, index / width);
            inside[index]
                && !(y.saturating_sub(1)..(y + 2).min(height)).any(|ny| {
                    (x.saturating_sub(1)..(x + 2).min(width)).any(|nx| blank[ny * width + nx])
                })
        })
        .collect();
    loop {
        let mut filled = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let index = y * width + x;
                if surface[index] || !(blank[index] || inside[index]) {
                    continue;
                }
                let mut sum = [0_u32; 4];
                let mut count = 0;
                for ny in y.saturating_sub(1)..(y + 2).min(height) {
                    for nx in x.saturating_sub(1)..(x + 2).min(width) {
                        let neighbour = ny * width + nx;
                        if surface[neighbour] {
                            for (total, value) in sum.iter_mut().zip(texel(rgba, neighbour)) {
                                *total += u32::from(value);
                            }
                            count += 1;
                        }
                    }
                }
                if count > 0 {
                    filled.push((y * width + x, sum.map(|total| (total / count) as u8)));
                }
            }
        }
        if filled.is_empty() {
            break;
        }
        for (index, color) in filled {
            rgba[index * 4..][..4].copy_from_slice(&color);
            surface[index] = true;
        }
    }
}

/// Tells whether two decoded colors differ by at most one RGB565 step per channel.
///
/// The atlas is block compressed, so neighbouring blocks store the same flat color with
/// endpoints that may round one 5- or 6-bit step apart.
fn same_block_color(a: [u8; 4], b: [u8; 4]) -> bool {
    let step = [8, 4, 8, 0];
    (0..4).all(|channel| a[channel].abs_diff(b[channel]) <= step[channel])
}

fn contains(points: [glam::Vec2; 3], twice_area: f32, point: glam::Vec2) -> bool {
    (0..3).all(|i| {
        let edge = (points[(i + 1) % 3] - points[i]).perp_dot(point - points[i]);
        edge * twice_area.signum() >= 0.
    })
}

/// Separating-axis test between a triangle and an axis-aligned box.
fn overlaps_box(points: [glam::Vec2; 3], min: glam::Vec2, max: glam::Vec2) -> bool {
    let tmin = points[0].min(points[1]).min(points[2]);
    let tmax = points[0].max(points[1]).max(points[2]);
    if tmax.x <= min.x || tmin.x >= max.x || tmax.y <= min.y || tmin.y >= max.y {
        return false;
    }
    let corners = [
        min,
        glam::Vec2::new(max.x, min.y),
        max,
        glam::Vec2::new(min.x, max.y),
    ];
    (0..3).all(|i| {
        let axis = (points[(i + 1) % 3] - points[i]).perp();
        let project = |point: glam::Vec2| axis.dot(point);
        let triangle = points.map(project);
        let box_side = corners.map(project);
        let [tri_min, tri_max] = [
            triangle.iter().copied().fold(f32::INFINITY, f32::min),
            triangle.iter().copied().fold(f32::NEG_INFINITY, f32::max),
        ];
        let [box_min, box_max] = [
            box_side.iter().copied().fold(f32::INFINITY, f32::min),
            box_side.iter().copied().fold(f32::NEG_INFINITY, f32::max),
        ];
        tri_max > box_min && box_max > tri_min
    })
}

fn read_catalog(vfs: &Vfs, key: Tgi) -> Result<std::borrow::Cow<'_, [u8]>> {
    let entry = vfs
        .get(&key)
        .with_context(|| format!("missing {key} in catalog"))?;
    vfs.read(&entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gable_faces_keep_the_outward_original_uvs_and_require_a_complete_profile() {
        let atlas = Tgi {
            type_id: types::DDS,
            group: DISTANCE_MODEL_GROUP,
            instance: 1,
        };
        let mut mesh = rcol::Mesh {
            positions: vec![
                [1., 3., 2.],
                [5., 3., 2.],
                [3., 4., 2.],
                [3., 4., 3.],
                [3., 2., 2.],
            ],
            uvs: vec![[0., 0.], [1., 0.], [0.5, 1.], [1., 1.], [0.5, 0.]],
            // The last triangle is the inward copy of the first one.
            indices: vec![0, 1, 2, 0, 1, 3, 0, 1, 4, 1, 0, 2],
            parts: vec![rcol::MeshPart {
                name: 0,
                indices: 0..12,
                flags: 0,
                materials: Vec::new(),
                textures: vec![rcol::TextureBinding {
                    parameter: 0,
                    texture: atlas,
                }],
            }],
            ..Default::default()
        };
        let faces = end_faces(&mesh, atlas, 1, (2., 1.), [1., 5.], [3., 4.5]);
        assert_eq!(
            faces,
            vec![(
                [0, 1, 2].map(|i| mesh.positions[i]),
                [0, 1, 2].map(|i| mesh.uvs[i])
            )]
        );
        let inward = end_faces(&mesh, atlas, 1, (2., -1.), [1., 5.], [3., 4.5]);
        assert_eq!(
            inward,
            vec![(
                [1, 0, 2].map(|i| mesh.positions[i]),
                [1, 0, 2].map(|i| mesh.uvs[i])
            )]
        );
        mesh.positions[0][1] = 3.1;
        assert!(end_faces(&mesh, atlas, 1, (2., 1.), [1., 5.], [3., 4.5]).is_empty());
    }

    #[test]
    fn padding_extends_the_baked_surface_over_the_background_inside_its_triangle() {
        const SIZE: usize = 16;
        const BACKGROUND: [u8; 4] = [16, 20, 16, 255];
        // One BC1 step away from the background, as a neighbouring block may round it.
        const ROUNDED: [u8; 4] = [24, 20, 24, 255];
        const SURFACE: [u8; 4] = [80, 80, 80, 255];
        const POST: [u8; 4] = [200, 200, 200, 255];
        const ELSEWHERE: [u8; 4] = [255, 0, 0, 255];
        let triangle = [[2., 2.], [2., 12.], [14., 12.]];
        let inside = |[a, b, c]: [[f32; 2]; 3], x: usize, y: usize| {
            let points = [a, b, c].map(glam::Vec2::from_array);
            let twice_area = (points[1] - points[0]).perp_dot(points[2] - points[0]);
            contains(
                points,
                twice_area,
                glam::Vec2::new(x as f32 + 0.5, y as f32 + 0.5),
            )
        };
        // The bake covers a narrower profile and leaves the rest of the triangle cleared.
        let baked = [[2., 2.], [2., 12.], [10., 12.]];
        let mut rgba = Vec::with_capacity(SIZE * SIZE * 4);
        for y in 0..SIZE {
            for x in 0..SIZE {
                rgba.extend(if (x, y) == (15, 0) {
                    ELSEWHERE
                } else if x == 1 && (2..12).contains(&y) {
                    POST
                } else if inside(baked, x, y) {
                    SURFACE
                } else if (x + y) % 2 == 0 {
                    ROUNDED
                } else {
                    BACKGROUND
                });
            }
        }
        let uv = triangle.map(|point| point.map(|value| value / SIZE as f32));
        pad_background(&mut rgba, [SIZE as u32; 2], [uv]);
        let color =
            |x: usize, y: usize| -> [u8; 4] { rgba[(y * SIZE + x) * 4..][..4].try_into().unwrap() };
        for y in 0..SIZE {
            for x in 0..SIZE {
                if inside(triangle, x, y) {
                    assert_eq!(color(x, y), SURFACE, "texel {x}, {y}");
                }
            }
        }
        for y in 2..12 {
            assert_eq!(color(1, y), POST);
        }
        assert_eq!(color(15, 0), ELSEWHERE);
        // Background outside the triangle but within its bilinear footprint is padded too.
        assert_eq!(color(14, 11), SURFACE);
    }
}
