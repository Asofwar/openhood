use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use glam::{Vec2, Vec3};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, objd, rcol, texture, types};
use oh_render::preview::{PixelLayout, PreparedTexture};
use oh_vfs::Vfs;
use oh_world::lot::{AssetKey, Axis, GridRect, LotSpec, MaterialSpec, RoofShape, RoofSpec};
use oh_world::lot_roof::{
    current_style_key, missing_style_key, Piece, Profiles, RoofShape as SavedShape,
};

use super::{
    grid_point,
    lot_context::{self, DistanceSources},
    resource,
    roof_grid::RoofSurfaceGrid,
    wall_lighting::Lookup,
};
use crate::lot_data::structures::{
    GableWall, RoofDetails, RoofNoise, RoofSurface, RoofWallFace, RoofWalls,
};

const DISTANCE_MODEL_GROUP: u32 = 0x00b0_c507;

mod edited;

/// A wall that a roof of its storey may cut. It is also an ordinary wall of the
/// lot until [`RoofResources::active_gables`] replaces it.
#[derive(Clone, Copy)]
pub(crate) struct UpperEdge {
    /// Wall graph edge ID, which also keys the edge's side finishes.
    pub id: u32,
    pub level: u32,
    pub points: [[u32; 2]; 2],
    /// Height of the ordinary wall, which maps the finish and the window masks.
    pub height: f32,
    /// Catalog wall of the edge.
    pub product: Tgi,
}

/// The lot's key table and roof pieces, which tell the walls a roof may cut. Either is
/// empty when it cannot be read; [`read`] reports the damage.
pub(super) fn cutting(package: &Package, key: Tgi) -> (BTreeMap<u16, Tgi>, Vec<lot::RoofPiece>) {
    let read = |kind| resource(package, lot::companion_key(key, kind));
    let keys = read(types::LOT_KEYS).and_then(|bytes| Ok(lot::parse_key_table(&bytes)?.keys));
    let roofs = read(types::LOT_ROOF).and_then(|bytes| Ok(lot::parse_roof(&bytes)?.pieces));
    (keys.unwrap_or_default(), roofs.unwrap_or_default())
}

/// Whether a wall lies under `roof`. The corners of a diagonal roof do not span its
/// outline, so a diagonal wall counts under any roof of its floor.
pub(super) fn may_cut(roof: &lot::RoofPiece, floor: i32, ends: [[f32; 2]; 2]) -> bool {
    let diagonal = (0..2).all(|i| ends[0][i] != ends[1][i]);
    let within = |i: usize| {
        let [low, high] = [
            roof.start[i].min(roof.end[i]),
            roof.start[i].max(roof.end[i]),
        ];
        ends.iter().all(|point| (low..=high).contains(&point[i]))
    };
    roof.floors[0] == floor && (diagonal || (0..2).all(within))
}

/// The walls a roof cuts: those whose catalog wall has kind 2, like `Attic`.
/// Unknown products are counted in `skipped` and stay ordinary walls.
fn attic_edges(
    edges: &[UpperEdge],
    mut lookup: impl FnMut(Tgi) -> Lookup,
    skipped: &mut BTreeMap<&'static str, usize>,
) -> Vec<UpperEdge> {
    let mut known = BTreeMap::new();
    let mut attic = Vec::new();
    for edge in edges {
        let wall = known
            .entry(edge.product)
            .or_insert_with(|| lookup(edge.product));
        match wall {
            Lookup::Found(wall) if wall.kind == 2 => attic.push(*edge),
            Lookup::Found(_) | Lookup::NoWall => {}
            Lookup::Missing | Lookup::Unreadable => {
                *skipped.entry("unknown wall product").or_insert(0) += 1;
            }
        }
    }
    attic
}

pub(crate) struct RoofResources {
    roof: lot::Roof,
    edited: bool,
    flat: Result<BTreeMap<[u32; 3], u8>>,
    keys: BTreeMap<u16, Tgi>,
    instance: u64,
    world: PathBuf,
    elevations: Vec<Option<(u32, f32)>>,
    base_world: Option<PathBuf>,
}

#[derive(Default)]
pub(crate) struct Gables {
    /// Distance-model copies of the gable ends that have no finished wall edges.
    pub walls: Vec<RoofWalls>,
    /// Gable ends built as walls from their finished wall graph edges.
    pub near: Vec<GableWall>,
    /// Edges that stay ordinary walls although a roof should cut them, by reason.
    pub skipped: BTreeMap<&'static str, usize>,
    /// Distance-model atlas with its background padded around the model's triangles.
    pub atlas: Option<(Tgi, PreparedTexture)>,
}

pub(crate) fn read(
    package: &Package,
    world: &Path,
    base_world: Option<&Path>,
    key: Tgi,
    heights: &lot::HeightGrid<'_>,
    lowest_level: i32,
) -> Result<RoofResources> {
    let roof_key = lot::companion_key(key, types::LOT_ROOF);
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == roof_key)
        .context("missing roof resource")?;
    let edited = package.is_edited(entry);
    let roof = lot::parse_roof(&package.read(entry)?)?;
    let bytes = resource(package, lot::companion_key(key, types::LOT_KEYS))?;
    let keys = lot::parse_key_table(&bytes)?.keys;
    let size = heights.size.map(|nodes| nodes - 1);
    let elevations = roof
        .pieces
        .iter()
        .map(|piece| {
            let [start, end] = piece.floors;
            if start != end {
                return None;
            }
            let layer = u32::try_from(start.checked_sub(lowest_level)?).ok()?;
            let corner = if edited {
                piece.start.map(f32::floor)
            } else {
                piece.start
            };
            let [x, z] = grid_point(corner, size)?;
            Some((layer, heights.sample(layer, x, z)?))
        })
        .collect();
    Ok(RoofResources {
        roof,
        edited,
        flat: flat_tiles(package, key, &keys, lowest_level),
        keys,
        instance: key.instance,
        world: world.to_path_buf(),
        elevations,
        base_world: base_world.map(Path::to_path_buf),
    })
}

fn flat_tiles(
    package: &Package,
    lot: Tgi,
    keys: &BTreeMap<u16, Tgi>,
    low: i32,
) -> Result<BTreeMap<[u32; 3], u8>> {
    let mut result = BTreeMap::new();
    let product = oh_world::lot_roof::flat_finish_key();
    if !keys.values().any(|&key| key == product) {
        return Ok(result);
    }
    let flat: BTreeSet<_> = super::finishes::floor_finish_palette(package, lot)?
        .into_iter()
        .filter_map(|(id, entry)| {
            (id != 0 && keys.get(&entry.key_ordinals[0]) == Some(&product)).then_some(id)
        })
        .collect();
    if flat.is_empty() {
        return Ok(result);
    }
    let bytes = super::finishes::floor_pattern_data(package, lot)?;
    let patterns = lot::floors::PatternLayer::parse(&bytes)?;
    let [width, depth, layers] = patterns.dimensions();
    for layer in low.saturating_neg().max(0) as u32..layers {
        for x in 0..width {
            for z in 0..depth {
                let cell = patterns
                    .tile([x, z], layer)
                    .context("invalid flat roof tile")?;
                let mut bits = 0;
                for (sector, pattern) in cell.into_iter().enumerate() {
                    if flat.contains(&pattern) {
                        bits |= 1 << sector;
                    }
                }
                if bits != 0 {
                    result.insert([layer, x, z], bits);
                }
            }
        }
    }
    Ok(result)
}

impl RoofResources {
    /// Imports the supported roof shapes and identifies the gables with a verified atlas.
    pub(crate) fn apply(&self, world: &mut LotSpec, vfs: &Vfs) -> (Vec<String>, RoofDetails) {
        let mut issues = Vec::new();
        let mut details = RoofDetails::default();
        match &self.flat {
            Ok(flat) => {
                for floor in &world.floors {
                    let [x, z] = floor.bounds.min;
                    let tile = [floor.level, x, z];
                    if let Some(&bits) = flat.get(&tile) {
                        details.flat.insert(floor.id, (tile, bits));
                    }
                }
            }
            Err(error) => issues.push(format!("Flat roof: {error:#}")),
        }
        let mut saved_surfaces = Vec::new();
        for (piece, elevation) in self.roof.pieces.iter().zip(&self.elevations) {
            let style = match self.style(vfs, piece) {
                Ok(style) => style,
                Err(error) => {
                    issues.push(format!("Roof {}: {error:#}", piece.id));
                    continue;
                }
            };
            let size = world.size.map(|d| d as f32);
            let projection = |base| {
                Piece::new(
                    SavedShape {
                        kind: style.kind,
                        start: piece.start,
                        end: piece.end,
                        rise: piece.height,
                        square_ridge_x: self.roof.square_ridge_x,
                    },
                    piece.floors[0],
                    base,
                    size,
                )
            };
            if self.edited {
                // The lot-wide distance atlas predates this construction.
                // Rebuild directly from the active catalog and grid.
                let surface = (|| -> Result<()> {
                    let (level, base) = elevation.context("missing edited roof elevation")?;
                    let shape = projection(base).context("invalid edited roof shape")?;
                    self.load_profiles(&mut details, &shape, vfs)?;
                    let texture = self.top_texture(vfs, style)?;
                    edited::append(
                        world,
                        &mut details,
                        piece.id,
                        level,
                        shape,
                        texture,
                        check_gable_atlas(vfs, texture.0).is_ok(),
                    )
                })();
                if let Err(error) = surface {
                    issues.push(format!("Roof {}: {error:#}", piece.id));
                }
                continue;
            }
            match self.surface(world, vfs, piece, elevation.map(|(level, _)| level), style) {
                Ok((mut roof, (texture, noise))) => {
                    let material = world.materials.len() as u32;
                    world.materials.push(MaterialSpec {
                        id: material,
                        color: [128, 128, 128, 255],
                        texture: Some(AssetKey(texture)),
                    });
                    details.noise.extend(noise.map(|noise| (material, noise)));
                    roof.material = material;
                    // Every TallGable has a layout of its own, however many roofs the lot has.
                    // The joint tiles of the original where two roofs meet are not repeated.
                    match check_gable_atlas(vfs, texture) {
                        Ok(()) => {
                            details.atlas_gables.insert(roof.id);
                        }
                        Err(error) => issues.push(format!("Roof {} atlas: {error:#}", roof.id)),
                    }
                    if let Some(shape) = world
                        .levels
                        .iter()
                        .find(|level| level.id == roof.level)
                        .and_then(|level| projection(level.elevation))
                    {
                        details.pieces.insert(piece.id, shape);
                    }
                    world.roofs.push(roof);
                }
                Err(_) if matches!(style.kind, 1..=14 | 17..=30) => {
                    let verified = (|| -> Result<_> {
                        let (level, base) = elevation.context("missing authored roof elevation")?;
                        let shape = projection(base).context("invalid authored roof shape")?;
                        self.load_profiles(&mut details, &shape, vfs)?;
                        // Rectangular shapes have the stricter grid-node and
                        // cell-diagonal proof.
                        let grid = RoofSurfaceGrid::new(world.size, piece, style.kind, base)?;
                        details.pieces.insert(piece.id, shape);
                        Ok((piece.id, level, grid))
                    })();
                    match verified {
                        Ok(surface) => saved_surfaces.push(surface),
                        Err(error) => issues.push(format!("Roof {}: {error:#}", piece.id)),
                    }
                }
                Err(error) => issues.push(format!("Roof {}: {error:#}", piece.id)),
            }
        }
        if !saved_surfaces.is_empty() {
            if let Err(error) =
                self.saved_surface_faces(world, saved_surfaces, &mut details, &mut issues)
            {
                issues.push(format!("Saved roof surfaces: {error:#}"));
            }
        }
        (issues, details)
    }

    /// The roofs as the `Attic` wall lighting check reads them: corners,
    /// the level of the first corner and the roof style type (`u32::MAX`
    /// when the style cannot be read, which the check treats as unknown).
    pub(crate) fn lighting_roofs(&self, vfs: &Vfs) -> Vec<oh_world::lot_lighting::LightingRoof> {
        self.roof
            .pieces
            .iter()
            .map(|piece| oh_world::lot_lighting::LightingRoof {
                kind: self.style(vfs, piece).map_or(u32::MAX, |style| style.kind),
                start: piece.start,
                end: piece.end,
                level: piece.floors[0],
            })
            .collect()
    }

    fn saved_surface_faces(
        &self,
        world: &mut LotSpec,
        grids: Vec<(u32, u32, Option<RoofSurfaceGrid>)>,
        details: &mut RoofDetails,
        issues: &mut Vec<String>,
    ) -> Result<()> {
        let sources = DistanceSources::open(&self.world, self.base_world.as_deref())?;
        let package = sources.for_lot(self.instance);
        let model = lot_context::read_opaque_distance(&sources, self.instance)?;
        let atlas = Tgi {
            type_id: types::DDS,
            group: DISTANCE_MODEL_GROUP,
            instance: self.instance,
        };
        ensure!(
            model.textures.iter().flatten().all(|key| *key == atlas),
            "saved roof triangles need their original lot atlas"
        );
        let atlas_bytes = resource(package, atlas)?.into_owned();
        let material = world.materials.len() as u32;
        let mut surfaces: Vec<_> = grids
            .iter()
            .map(|(id, level, _)| RoofSurface {
                id: *id,
                level: *level,
                material,
                faces: Vec::new(),
            })
            .collect();
        for part in &model.mesh.parts {
            for triangle in model.mesh.indices[part.indices.clone()].as_chunks::<3>().0 {
                let indices = triangle.map(|index| index as usize);
                let positions = indices.map(|index| model.mesh.positions[index]);
                let [a, b, c] = positions.map(Vec3::from_array);
                if (b - a).cross(c - a).y <= 0. {
                    continue;
                }
                let flat = a.y == b.y && b.y == c.y;
                let exact = |(id, _, grid): &(u32, u32, Option<RoofSurfaceGrid>)| match grid {
                    Some(grid) => !flat && matches_surface(grid, positions),
                    None => matches_profiled_surface(
                        &details.pieces[id],
                        details.profiles.as_ref(),
                        positions,
                        flat,
                    ),
                };
                let drawn = |(id, ..): &(u32, u32, Option<RoofSurfaceGrid>)| {
                    matches_drawn_surface(
                        &details.pieces[id],
                        details.profiles.as_ref(),
                        positions,
                        flat,
                    )
                };
                if let Some(ordinal) = grids
                    .iter()
                    .position(exact)
                    .or_else(|| grids.iter().position(drawn))
                {
                    surfaces[ordinal]
                        .faces
                        .push((positions, indices.map(|index| model.mesh.uvs[index])));
                }
            }
        }
        surfaces.retain(|surface| {
            if surface.faces.is_empty() {
                issues.push(format!("Roof {}: no verified saved triangles", surface.id));
                false
            } else {
                true
            }
        });
        ensure!(!surfaces.is_empty(), "no verified saved roof surfaces");
        world.materials.push(MaterialSpec {
            id: material,
            color: [128, 128, 128, 255],
            texture: Some(AssetKey(atlas)),
        });
        details.surfaces = surfaces;
        details.atlas = Some((atlas, atlas_bytes));
        Ok(())
    }

    /// Builds the gable end walls of each roof over a full row of upper wall edges.
    ///
    /// The original near lot renderer draws these edges as walls with the finishes in
    /// `finishes` and a sloped top; their contour is read from the distance model, which
    /// the game renders from the same walls. An end whose edges lack finishes falls back
    /// to the distance-model triangles and their atlas. Also returns the edges built.
    pub(in crate::lot_data) fn gable_walls(
        &self,
        world: &mut LotSpec,
        edges: &[UpperEdge],
        finishes: &BTreeMap<u32, [u32; 2]>,
    ) -> Result<(Gables, BTreeSet<u32>)> {
        let gable = |roof: &RoofSpec| matches!(roof.shape, RoofShape::GableSurface { .. });
        if edges.is_empty() || !world.roofs.iter().any(gable) {
            return Ok(Default::default());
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
                if let (Some(top), true) = (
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
                            height: edge.height,
                            front_outside: perp[axis] * outward > 0.,
                            free: edge.points.map(|point| span.contains(&point[span_axis])),
                            openings: Vec::new(),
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
        let built = std::iter::zip(edges, used)
            .filter_map(|(edge, used)| used.then_some(edge.id))
            .collect();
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
        let gables = Gables {
            walls,
            near,
            skipped: BTreeMap::new(),
            atlas,
        };
        Ok((gables, built))
    }

    fn surface(
        &self,
        world: &LotSpec,
        vfs: &Vfs,
        piece: &lot::RoofPiece,
        level: Option<u32>,
        style: objd::RoofStyle,
    ) -> Result<(RoofSpec, (Tgi, Option<RoofNoise>))> {
        ensure!(
            style.kind == 2 && style.flags == 0,
            "unsupported roof shape {}",
            style.kind
        );
        let level = level
            .filter(|level| world.levels.iter().any(|floor| floor.id == *level))
            .context("roof needs a matching floor plane")?;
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
        Ok((roof, self.top_texture(vfs, style)?))
    }

    fn top_texture(&self, vfs: &Vfs, style: objd::RoofStyle) -> Result<(Tgi, Option<RoofNoise>)> {
        let pattern = self
            .key(self.roof.material_refs[0], types::ROOF_PATTERN)
            .or(style.default_pattern)
            .context("missing roof pattern")?;
        pattern_texture(vfs, pattern)
    }

    fn load_profiles(&self, details: &mut RoofDetails, shape: &Piece, vfs: &Vfs) -> Result<()> {
        if matches!(shape.shape.kind, 18..=29) && details.profiles.is_none() {
            let ini = read_catalog(vfs, Profiles::key())?;
            details.profiles = Some(Profiles::parse(
                std::str::from_utf8(&ini)?,
                self.roof.pagoda_curve,
            ));
        }
        Ok(())
    }

    pub(in crate::lot_data) fn active_gables(
        &self,
        world: &mut LotSpec,
        edges: &[UpperEdge],
        finishes: &BTreeMap<u32, [u32; 2]>,
        details: &RoofDetails,
        vfs: &Vfs,
    ) -> Result<Gables> {
        let mut unknown = BTreeMap::new();
        let lookup = |key| super::wall_lighting::installed_wall(vfs, key);
        let edges = &attic_edges(edges, lookup, &mut unknown);
        let (mut gables, built) = if self.edited {
            Default::default()
        } else {
            self.gable_walls(world, edges, finishes)?
        };
        gables.skipped.append(&mut unknown);
        let roofs: Vec<_> = std::iter::zip(&self.roof.pieces, &self.elevations)
            .filter_map(|(piece, elevation)| Some((elevation.as_ref()?.0, piece.id)))
            .filter_map(|(level, id)| Some((id, level, details.pieces.get(&id)?)))
            .collect();
        let profiles = details.profiles.as_ref();
        edited::gables(
            world,
            edges,
            &built,
            finishes,
            (&roofs, profiles),
            &mut gables,
        );
        Ok(gables)
    }

    /// The vertical triangles of the original's distance model of the lot.
    #[cfg(test)]
    pub(in crate::lot_data) fn distance_walls(&self) -> Result<Vec<[Vec3; 3]>> {
        let sources = DistanceSources::open(&self.world, self.base_world.as_deref())?;
        let mesh = lot_context::read_opaque_distance(&sources, self.instance)?.mesh;
        let faces = mesh.indices.as_chunks::<3>().0.iter();
        Ok(faces
            .map(|face| face.map(|index| Vec3::from_array(mesh.positions[index as usize])))
            .filter(|[a, b, c]| (b - a).cross(c - a).normalize_or_zero().y.abs() < 0.001)
            .collect())
    }

    fn style(&self, vfs: &Vfs, piece: &lot::RoofPiece) -> Result<objd::RoofStyle> {
        let own = self
            .key(piece.shape_ref, types::ROOF_STYLE)
            .context("missing roof style");
        style_or_default(own, |key| {
            Ok(objd::parse_roof_style(&read_catalog(vfs, key)?)?)
        })
    }

    fn key(&self, ordinal: u16, type_id: u32) -> Option<Tgi> {
        self.keys
            .get(&ordinal)
            .copied()
            .filter(|key| key.type_id == type_id)
    }
}

/// The style of a roof piece with this product key. As in the original, a
/// piece whose product cannot be found is built from the `Gable` product.
fn style_or_default(
    own: Result<Tgi>,
    read: impl Fn(Tgi) -> Result<objd::RoofStyle>,
) -> Result<objd::RoofStyle> {
    own.and_then(|key| read(current_style_key(key)))
        .or_else(|missing| {
            read(missing_style_key())
                .map_err(|error| missing.context(format!("not built, {error:#}")))
        })
}

/// The distance mesh stores the original atlas coordinates. Accept a
/// triangle only when all its vertices lie on this exact physical slope.
/// A curved surface can bow away from the chord between its vertices.
fn matches_profiled_surface(
    piece: &Piece,
    profiles: Option<&Profiles>,
    points: [[f32; 3]; 3],
    flat: bool,
) -> bool {
    if flat && !matches!(piece.shape.kind, 4 | 17 | 27..=30) {
        return false;
    }
    let matches = |[x, y, z]: [f32; 3]| {
        piece.covers([x, z])
            && piece
                .height([x, z], profiles)
                .is_some_and(|h| (h - y).abs() < 0.001)
    };
    points.into_iter().all(matches)
        && (!flat
            || matches((points.map(Vec3::from_array).into_iter().sum::<Vec3>() / 3.).to_array()))
}

/// The same check against the surface the original draws, for the shapes whose
/// collision surface differs from it or ends short of a drawn vertex.
fn matches_drawn_surface(
    piece: &Piece,
    profiles: Option<&Profiles>,
    points: [[f32; 3]; 3],
    flat: bool,
) -> bool {
    if flat && !matches!(piece.shape.kind, 4 | 17) {
        return false;
    }
    // A drawn pagoda has fewer rows than the half-metre grid of the query,
    // so its vertices lie on the curve between two nodes of that grid. Next
    // to a seam an eight-sided one follows the profile of the other face; in
    // the installed worlds that moves a vertex by up to 0.374 m.
    let tolerance = match piece.shape.kind {
        18..=20 => 0.05,
        22 | 29 => 0.4,
        _ => 0.002,
    };
    let matches = |[x, y, z]: [f32; 3]| {
        piece
            .drawn_height([x, z], profiles)
            .is_some_and(|h| (h - y).abs() < tolerance)
    };
    points.into_iter().all(matches)
        && (!flat
            || matches((points.map(Vec3::from_array).into_iter().sum::<Vec3>() / 3.).to_array()))
}

fn matches_surface(grid: &RoofSurfaceGrid, points: [[f32; 3]; 3]) -> bool {
    // The stored position and interpolated elevation agree within one millimetre.
    const TOLERANCE: f32 = 0.001;
    let width = grid.max[0] - grid.min[0];
    let depth = grid.max[1] - grid.min[1];
    if !points.iter().all(|&[x, y, z]| {
        let u = 2. * x - grid.min[0] as f32;
        let v = 2. * z - grid.min[1] as f32;
        let [u_node, v_node] = [u.round(), v.round()];
        (0. ..=width as f32).contains(&u_node)
            && (0. ..=depth as f32).contains(&v_node)
            && (u - u_node).abs() < TOLERANCE
            && (v - v_node).abs() < TOLERANCE
            && (grid.vertex(u_node as usize, v_node as usize)[1] - y).abs() < TOLERANCE
    }) {
        return false;
    }
    let center = points.map(Vec3::from_array).into_iter().sum::<Vec3>() / 3.;
    let local = Vec2::new(
        2. * center.x - grid.min[0] as f32,
        2. * center.z - grid.min[1] as f32,
    );
    let x = (local.x.floor() as usize).min(width - 1);
    let z = (local.y.floor() as usize).min(depth - 1);
    grid.cell_triangles(x, z).into_iter().any(|corners| {
        let [a, b, c] = corners.map(|[x, z]| Vec2::new(x as f32, z as f32));
        let offset = local - a;
        let area = (b - a).perp_dot(c - a);
        let u = offset.perp_dot(c - a) / area;
        let v = (b - a).perp_dot(offset) / area;
        let w = 1. - u - v;
        let weights = [w, u, v];
        weights.iter().all(|&weight| weight >= -TOLERANCE)
            && ((corners
                .into_iter()
                .zip(weights)
                .map(|([x, z], weight)| grid.vertex(x, z)[1] * weight)
                .sum::<f32>())
                - center.y)
                .abs()
                < TOLERANCE
    })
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

/// The diffuse map of the top material of a roof pattern and what colors it.
fn pattern_texture(vfs: &Vfs, pattern: Tgi) -> Result<(Tgi, Option<RoofNoise>)> {
    let proxy = objd::parse_roof_pattern(&read_catalog(vfs, pattern)?)?[0]
        .context("missing roof top material proxy")?;
    let material = objd::parse_vpxy_references(&read_catalog(vfs, proxy)?)?
        .into_iter()
        .find(|link| link.key.type_id == types::MATD)
        .context("missing roof top MATD")?;
    let bytes = read_catalog(vfs, material.key)?;
    let material = rcol::parse(&bytes)?;
    let textures = material.material_textures()?;
    let map = |parameter| {
        let binding = textures.iter().find(|map| map.parameter == parameter)?;
        Some(binding.texture)
    };
    let texture = map(rcol::DIFFUSE_MAP).context("missing roof top diffuse map")?;
    let noise = map(rcol::NOISE_MAP).zip(material.noise_map_scale()?);
    let noise = noise.map(|(texture, metres)| RoofNoise { texture, metres });
    Ok((texture, noise))
}

fn read_catalog(vfs: &Vfs, key: Tgi) -> Result<std::borrow::Cow<'_, [u8]>> {
    let entry = vfs
        .find(&key)
        .with_context(|| format!("missing {key} in catalog"))?;
    vfs.read(&entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One hand-made face of a small roof for each shape. The same face half
    /// a metre higher belongs to something else.
    #[test]
    fn a_face_of_each_shape_is_found_on_its_roof() {
        let far = 3f32.sqrt() * 0.5;
        // The rim of a round roof goes through the corners of its eaves.
        let r = 3.5 * std::f32::consts::SQRT_2;
        #[rustfmt::skip]
        let faces = [
            (1, [10., 6.], [[1.5, 2.58, 1.5], [1.5, 5.08, 4.], [10.5, 5.08, 4.]]),
            (2, [10., 6.], [[1.5, 2.58, 1.5], [1.5, 2.58, 6.5], [6., 7.08, 6.5]]),
            (3, [10., 6.], [[1.5, 2.58, 1.5], [1.5, 7.08, 6.], [10.5, 7.08, 6.]]),
            (4, [14., 10.], [[1.5, 2.58, 1.5], [5., 6., 5.], [11., 6., 5.]]),
            (4, [14., 10.], [[5., 6., 5.], [5., 6., 7.], [11., 6., 7.]]),
            (5, [10., 6.], [[1.5, 2.58, 1.5], [4., 5.08, 4.], [8., 5.08, 4.]]),
            (6, [10., 6.], [[1.5, 2.58, 1.5], [6., 7.08, 6.], [10.5, 2.58, 1.5]]),
            (7, [8., 8.], [[5., 2.58 + r * 0.5, 5.], [5., 2.58, 5. + r], [5. + r * 0.5, 2.58, 5. + r * far]]),
            (8, [8., 8.], [[5., 2.58 + r, 5.], [5., 2.58, 5. + r], [5. + r * 0.5, 2.58, 5. + r * far]]),
        ];
        for (kind, end, points) in faces {
            let shape = SavedShape {
                kind,
                start: [2.; 2],
                end,
                rise: 0.5,
                square_ridge_x: true,
            };
            let piece = Piece::new(shape, 0, 3., [20.; 2]).unwrap();
            assert_eq!(piece.shape.kind, kind);
            let flat = points[0][1] == points[1][1] && points[1][1] == points[2][1];
            let found = |points| {
                matches_profiled_surface(&piece, None, points, flat)
                    || matches_drawn_surface(&piece, None, points, flat)
            };
            assert!(found(points), "shape {kind}: {points:?}");
            let raised = points.map(|[x, y, z]| [x, y + 0.5, z]);
            assert!(!found(raised), "shape {kind}: {raised:?}");
        }
    }

    /// The outline and the height of every roof agree with the distance model,
    /// except where something stands on it.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR"]
    fn every_roof_of_moonlight_falls_is_drawn_as_in_the_distance_model() -> Result<()> {
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let world =
            Path::new(&game).join("EP7/GameData/Shared/NonPackaged/Worlds/Moonlight Falls.world");
        let install = oh_vfs::GameInstall::discover_with_user_content(Path::new(&game), None)?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        let sources = DistanceSources::open(&world, None)?;
        let lots = sources.primary().entries().iter().map(|entry| entry.tgi);
        let mut shapes = BTreeMap::<u32, usize>::new();
        let (mut same, mut covered) = (0, 0);
        for key in lots.filter(|key| key.type_id == types::LDES) {
            let mut lot = super::super::read_lot(&world, key)?;
            let Some(roof) = lot.catalog.roof.take() else {
                continue;
            };
            if roof.roof.pieces.is_empty() {
                continue;
            }
            let (issues, details) = roof.apply(&mut lot.spec, &vfs);
            assert!(issues.is_empty(), "{key}: {issues:?}");
            let mesh = lot_context::read_opaque_distance(&sources, key.instance)?.mesh;
            let faces: Vec<_> = (mesh.parts.iter())
                .flat_map(|part| mesh.indices[part.indices.clone()].as_chunks::<3>().0)
                .map(|face| face.map(|i| Vec3::from_array(mesh.positions[i as usize])))
                .filter(|[a, b, c]| (b - a).cross(c - a).y > 1e-6)
                .collect();
            for piece in &roof.roof.pieces {
                let shape = &details.pieces[&piece.id];
                *shapes.entry(shape.shape.kind).or_default() += 1;
                assert!(
                    details
                        .surfaces
                        .iter()
                        .any(|surface| surface.id == piece.id)
                        || lot.spec.roofs.iter().any(|roof| roof.id == piece.id)
                );
                for at in 0..64 {
                    let part = [at % 8, at / 8].map(|n| (n as f32 + 0.47) / 8.);
                    let Some(point) = shape.sample(part) else {
                        continue;
                    };
                    let ours = shape
                        .drawn_height(point, details.profiles.as_ref())
                        .context("no height inside the outline")?;
                    let theirs = (faces.iter())
                        .filter_map(|face| height_over(face, point))
                        .reduce(f32::max)
                        .with_context(|| format!("{key}: no model over {point:?}"))?;
                    // A cone is drawn with flat faces, a little inside the round one.
                    assert!(theirs > ours - 0.03, "{key}: {theirs} under {ours}");
                    if theirs < ours + 0.03 {
                        same += 1;
                    } else {
                        covered += 1;
                    }
                }
            }
        }
        println!("ROOFS {shapes:?}, same {same}, covered {covered}");
        let expected = [
            (1, 43),
            (2, 53),
            (3, 85),
            (5, 39),
            (6, 83),
            (7, 2),
            (9, 10),
            (13, 1),
        ];
        assert_eq!(shapes, BTreeMap::from(expected));
        assert!(same > covered);
        Ok(())
    }

    /// All three roofs of this house are low gables.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR"]
    fn every_low_gable_of_a_house_is_laid_out_with_the_atlas() -> Result<()> {
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let world = Path::new(&game).join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
        let install = oh_vfs::GameInstall::discover_with_user_content(Path::new(&game), None)?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        let key = Tgi {
            type_id: types::LDES,
            group: 0,
            instance: 0x6C11_001B_58EF_05C0,
        };
        let mut lot = super::super::read_lot(&world, key)?;
        let roof = lot.catalog.roof.take().context("the lot has no roofs")?;
        let (issues, details) = roof.apply(&mut lot.spec, &vfs);
        assert!(issues.is_empty(), "{issues:?}");
        let pieces: std::collections::BTreeSet<_> =
            roof.roof.pieces.iter().map(|piece| piece.id).collect();
        assert_eq!(pieces.len(), 3);
        assert_eq!(details.atlas_gables, pieces);
        Ok(())
    }

    fn height_over([a, b, c]: &[Vec3; 3], [x, z]: [f32; 2]) -> Option<f32> {
        let flat = |p: Vec3| Vec2::new(p.x, p.z);
        let [u, v, at] = [flat(*b - *a), flat(*c - *a), Vec2::new(x, z) - flat(*a)];
        let area = u.perp_dot(v);
        let [s, t] = [at.perp_dot(v) / area, u.perp_dot(at) / area];
        let inside = s >= -1e-4 && t >= -1e-4 && s + t <= 1.0001;
        inside.then_some(a.y + (b.y - a.y) * s + (c.y - a.y) * t)
    }

    #[test]
    #[ignore = "requires local Steam 1.67.2 game content"]
    fn every_installed_roof_pattern_has_its_top_texture_and_color() -> Result<()> {
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let install =
            oh_vfs::GameInstall::discover_with_user_content(std::path::Path::new(&game), None)?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        let (mut patterns, mut failed) = (0, 0);
        for row in vfs.iter_type(types::ROOF_PATTERN) {
            if vfs.is_removed(&row)? {
                continue;
            }
            patterns += 1;
            let texture = pattern_texture(&vfs, row.tgi());
            let read = texture.as_ref().is_ok_and(|(key, noise)| {
                let noise = noise.map(|noise| noise.texture);
                vfs.find(key).is_some() && noise.is_some_and(|key| vfs.find(&key).is_some())
            });
            if !read {
                println!("ROOF {} lacks a texture: {texture:?}", row.tgi());
                failed += 1;
            }
        }
        println!("ROOF patterns {patterns}, failed {failed}");
        ensure!(patterns > 0 && failed == 0, "roof patterns lost textures");
        Ok(())
    }

    #[test]
    fn a_wall_is_cut_for_its_catalog_kind_under_a_roof_of_its_floor() {
        let product = |instance| Tgi {
            type_id: oh_formats::catalog_wall::TYPE,
            group: 0,
            instance,
        };
        let edges = [1, 2, 3, 2].map(|instance| UpperEdge {
            id: instance as u32,
            level: 1,
            points: [[2, 3], [2, 4]],
            height: 3.,
            product: product(instance),
        });
        let wall = |kind| {
            Lookup::Found(oh_formats::catalog_wall::CatalogWall {
                version: 2,
                name: String::new(),
                kind,
                field_8c: 0,
                flags: 0,
                shape: 0,
                tail: [0; 4],
            })
        };
        let mut skipped = BTreeMap::new();
        // A mod's own attic wall counts like the game's.
        let attic = attic_edges(
            &edges,
            |key| match key.instance {
                1 => wall(0),
                2 => wall(2),
                _ => Lookup::Missing,
            },
            &mut skipped,
        );
        assert_eq!(attic.iter().map(|e| e.id).collect::<Vec<_>>(), [2, 2]);
        assert_eq!(skipped, BTreeMap::from([("unknown wall product", 1)]));

        let roof = lot::RoofPiece {
            id: 1,
            start: [8., 2.],
            end: [2., 6.],
            floors: [1, 1],
            height: 0.3,
            shape_ref: 0,
        };
        assert!(may_cut(&roof, 1, [[2., 3.], [2., 4.]]));
        assert!(!may_cut(&roof, 0, [[2., 3.], [2., 4.]]));
        assert!(!may_cut(&roof, 1, [[1., 3.], [2., 3.]]));
        assert!(may_cut(&roof, 1, [[0., 0.], [1., 1.]]));
    }

    #[test]
    fn a_roof_without_a_product_is_drawn_as_a_gable() {
        let own = Tgi {
            type_id: types::ROOF_STYLE,
            group: 0,
            instance: 5,
        };
        // FNV-64 of the former name, which loading a lot replaces.
        let former = Tgi {
            instance: 0x170b_2198_8761_354e,
            ..own
        };
        let tall = current_style_key(former);
        assert_ne!(tall, former);
        let kind = |own: Result<Tgi>, installed: &[(Tgi, u32)]| {
            let read = |key| {
                let found = installed.iter().find(|(product, _)| *product == key);
                let &(_, kind) = found.context("not installed")?;
                Ok(objd::RoofStyle {
                    kind,
                    default_pattern: None,
                    default_floor: None,
                    default_slope: 0.5,
                    flags: 0,
                })
            };
            style_or_default(own, read).map(|style| style.kind)
        };
        let gable = (missing_style_key(), 1);
        assert_eq!(kind(Ok(own), &[(own, 5), gable]).unwrap(), 5);
        assert_eq!(kind(Ok(own), &[gable]).unwrap(), 1);
        assert_eq!(kind(Err(anyhow::anyhow!("no key")), &[gable]).unwrap(), 1);
        assert_eq!(kind(Ok(former), &[(tall, 6), gable]).unwrap(), 6);
        assert!(kind(Ok(own), &[]).is_err());
    }

    #[test]
    fn a_lot_without_a_readable_roof_or_key_table_has_nothing_to_cut_walls() -> Result<()> {
        let folder = std::env::temp_dir().join(format!("oh-ui-roofless-{}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        let path = folder.join("lot.package");
        let key = Tgi {
            type_id: types::LDES,
            group: 0,
            instance: 5,
        };
        let mut package = oh_dbpf::PackageWriter::new();
        package.add(lot::companion_key(key, types::LOT_ROOF), &[9; 40], false)?;
        std::fs::write(&path, package.finish()?)?;
        let (keys, roofs) = cutting(&Package::open(&path)?, key);
        assert!(keys.is_empty() && roofs.is_empty());
        std::fs::remove_dir_all(&folder)?;
        Ok(())
    }

    #[test]
    #[ignore = "requires the Aurora Skies P01 save and installed roof catalog"]
    fn saved_aurora_building_restores_every_detailed_roof() -> Result<()> {
        use crate::lot_data::structures::{
            prepare_structures_with_details, BuildingView, RoofVisibility, StructureKind,
        };

        let save = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("missing P01 NHD")?;
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("missing game directory")?;
        let key = Tgi {
            type_id: types::LDES,
            group: 0,
            instance: 0xae66_0050_4969_0af0,
        };
        let mut installed = super::super::read_lot(Path::new(&save), key)?;
        let roof = installed
            .catalog
            .roof
            .take()
            .context("missing saved roof")?;
        assert_eq!(roof.roof.pieces.len(), 17);
        let game = oh_vfs::GameInstall::discover_with_user_content(Path::new(&game), None)?;
        let vfs = Vfs::new(game.sources().to_vec())?;
        let (issues, details) = roof.apply(&mut installed.spec, &vfs);
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(details.surfaces.len(), 17);
        let (key, bytes) = details.atlas.as_ref().context("missing saved roof atlas")?;
        assert_eq!(key.instance, 0xae66_0050_4969_0af0);
        assert_eq!(key.group, DISTANCE_MODEL_GROUP);
        let atlas = texture::parse(bytes)?;
        assert_eq!(atlas.mips()[0].dimensions(), (1024, 512));
        let triangle_count: usize = details.surfaces.iter().map(|roof| roof.faces.len()).sum();
        eprintln!("{triangle_count} verified saved roof triangles, atlas {key}");
        assert_eq!(triangle_count, 98);
        let mut shared_area = [0.; 2];
        for (piece, elevation) in roof.roof.pieces.iter().zip(&roof.elevations) {
            let (_, base) = elevation.context("missing roof elevation")?;
            let style = roof.style(&vfs, piece)?;
            let grid = RoofSurfaceGrid::new(installed.spec.size, piece, style.kind, base)?
                .context("missing roof surface grid")?;
            let surface = details
                .surfaces
                .iter()
                .find(|surface| surface.id == piece.id)
                .context("missing roof draw source")?;
            let area: f32 = surface
                .faces
                .iter()
                .map(|(points, _)| {
                    let [a, b, c] = points.map(Vec3::from_array);
                    (b - a).cross(c - a).y * 0.5
                })
                .sum();
            let bounds_area = (grid.max[0] - grid.min[0]) * (grid.max[1] - grid.min[1]);
            let expected = bounds_area as f32 * 0.25;
            if matches!(piece.id, 132 | 133) {
                // Both pieces match one triangle on their common plane.
                shared_area[0] += area;
                shared_area[1] += expected;
            } else {
                assert!((area - expected).abs() < 0.001, "roof {}", piece.id);
            }
        }
        assert_eq!(shared_area, [432.; 2]);
        let structures = prepare_structures_with_details(
            &installed.spec,
            &details,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &crate::lot_data::structures::RoomSurfaces::default(),
            &BTreeMap::new(),
        )?
        .context("missing detailed geometry")?;
        let mut visible = Vec::new();
        structures.visible_parts(
            [0.; 3],
            BuildingView::Exterior,
            RoofVisibility::Always,
            &mut visible,
        )?;
        let roofs = visible
            .into_iter()
            .map(|ordinal| &structures.parts()[ordinal])
            .filter(|part| part.kind == StructureKind::Roof)
            .collect::<Vec<_>>();
        assert_eq!(roofs.len(), 17);
        Ok(())
    }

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
