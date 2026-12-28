//! Slope changes do not invalidate the atlas or the clipping topology.
//! Reproject the original vertices, including clipped triangle corners,
//! so repeated slider changes never accumulate rounding drift.

use super::{
    wgpu, BTreeMap, BTreeSet, GpuMesh, PartLighting, Result, RoofDetails, StructureKind,
    Structures, Vec3,
};
use anyhow::{ensure, Context};
use oh_render::preview::Vertex;
use oh_world::lot_roof::{Piece, Profiles};

pub(super) struct RoofEdits {
    revision: u64,
    ids: Vec<u32>,
    rises: Vec<f32>,
    initial: Vec<Piece>,
    profiles: Option<Profiles>,
    offset: [f32; 2],
    original: BTreeMap<usize, Vertex>,
    removed: BTreeSet<u32>,
    flat_tiles: Vec<[u32; 3]>,
    flat_parts: Vec<(usize, usize, u8)>,
    erased_bits: Vec<u8>,
    erased_parts: BTreeSet<usize>,
    /// The profile of the shown revision.
    curve: Option<u32>,
}

impl RoofEdits {
    pub(super) fn new(details: &RoofDetails) -> Self {
        Self {
            revision: 0,
            ids: details.pieces.keys().copied().collect(),
            rises: details.pieces.values().map(|p| p.shape.rise).collect(),
            initial: details.pieces.values().copied().collect(),
            profiles: details.profiles.clone(),
            offset: [0.; 2],
            original: BTreeMap::new(),
            removed: BTreeSet::new(),
            flat_tiles: Vec::new(),
            flat_parts: Vec::new(),
            erased_bits: Vec::new(),
            erased_parts: BTreeSet::new(),
            curve: None,
        }
    }

    /// The roofs of the shown revision with their profiles.
    fn shown(&self) -> (Vec<Piece>, Option<Profiles>) {
        let pieces = (self.ids.iter().zip(&self.initial).zip(&self.rises))
            .filter(|((id, _), _)| !self.removed(**id))
            .filter_map(|((_, piece), &rise)| piece.with_rise(rise))
            .collect();
        let profiles = (self.profiles.as_ref()).map(|profiles| match self.curve {
            Some(curve) => profiles.select(curve),
            None => profiles.clone(),
        });
        (pieces, profiles)
    }

    pub(super) fn removed(&self, id: u32) -> bool {
        self.removed.contains(&id)
    }

    pub(super) fn watch_flat(&mut self, part: usize, tile: [u32; 3], bits: u8) {
        if self.flat_tiles.last() != Some(&tile) {
            self.flat_tiles.push(tile);
            self.erased_bits.push(0);
        }
        self.flat_parts
            .push((part, self.flat_tiles.len() - 1, bits));
    }

    pub(super) fn erased(&self, part: usize) -> bool {
        self.erased_parts.contains(&part)
    }

    pub(super) fn translate(&mut self, [x, z]: [f32; 2]) {
        self.offset[0] += x;
        self.offset[1] += z;
        for vertex in self.original.values_mut() {
            vertex.position[0] += x;
            vertex.position[2] += z;
        }
    }
}

fn repitch(
    mut vertex: Vertex,
    [base, initial]: [f32; 2],
    rise: f32,
    gable: bool,
    finish: bool,
) -> Vertex {
    let y = vertex.position[1];
    if initial == rise || initial <= 0. || (gable && y <= base) {
        return vertex;
    }
    // Same profile as installed::roof_grid: the surface lies below
    // the floor plane at the outer edge of the overhang.
    let edge = |pitch: f32| base - 0.42 + if pitch < 0.499 { 0.5 - pitch } else { 0. };
    let ratio = rise / initial;
    let next = edge(rise) + (y - edge(initial)) * ratio;
    vertex.position[1] = next;
    let [x, y_normal, z] = vertex.normal;
    vertex.normal = Vec3::new(x * ratio, y_normal, z * ratio)
        .normalize_or_zero()
        .to_array();
    if finish && y > base {
        vertex.uv[1] = 1. - (1. - vertex.uv[1]) * (next - base) / (y - base);
    }
    vertex
}

impl Structures {
    /// The roofs as they stand now with their profiles.
    pub(in crate::lot_data) fn shown_roofs(&self) -> (Vec<Piece>, Option<Profiles>) {
        self.roof_edits.shown()
    }

    pub(in crate::lot_data) fn refresh_roofs(
        &mut self,
        device: &wgpu::Device,
        gpu: &mut GpuMesh,
        copy: impl FnOnce(u64, &[u32], &mut [f32], &mut u32, &[[u32; 3]], &mut [u8]) -> u64,
    ) -> Result<bool> {
        let Some(next) = self.project_roofs(copy)? else {
            return Ok(false);
        };
        gpu.update_lot_vertices(device, &self.mesh)?;
        self.roof_edits.revision = next;
        Ok(true)
    }

    fn project_roofs(
        &mut self,
        copy: impl FnOnce(u64, &[u32], &mut [f32], &mut u32, &[[u32; 3]], &mut [u8]) -> u64,
    ) -> Result<Option<u64>> {
        let edits = &mut self.roof_edits;
        if edits.ids.is_empty() && edits.flat_tiles.is_empty() {
            return Ok(None);
        }
        let mut curve = 0;
        let next = copy(
            edits.revision,
            &edits.ids,
            &mut edits.rises,
            &mut curve,
            &edits.flat_tiles,
            &mut edits.erased_bits,
        );
        if next == edits.revision {
            return Ok(None);
        }
        ensure!(next != u64::MAX, "cannot read live roof heights");
        if next == 0 {
            edits.erased_bits.fill(0);
            for (value, authored) in edits.rises.iter_mut().zip(&edits.initial) {
                *value = authored.shape.rise;
            }
        }
        ensure!(
            edits
                .rises
                .iter()
                .all(|v| v.is_finite() && (*v >= 0. || *v == -1.)),
            "invalid roof pitch"
        );
        let profiles = edits.profiles.as_ref().map(|p| p.select(curve));
        edits.curve = (next != 0).then_some(curve);
        edits.removed.clear();
        edits.erased_parts.clear();
        for &(index, tile, mask) in &edits.flat_parts {
            if edits.erased_bits[tile] & mask == mask {
                edits.erased_parts.insert(index);
            }
        }
        let center = Vec3::from_array(self.mesh.center);
        for (part, range) in self.parts.iter().zip(&self.mesh.parts) {
            if !matches!(part.kind, StructureKind::Roof | StructureKind::Gable) {
                continue;
            }
            let Ok(index) = edits.ids.binary_search(&part.id) else {
                continue;
            };
            let rise = edits.rises[index];
            if rise == -1. && next != 0 {
                edits.removed.insert(part.id);
                continue;
            }
            let gable = part.kind == StructureKind::Gable;
            let finish = gable
                && part.lighting != PartLighting::WallTop
                && !self.baked.contains(&part.material);
            let source = edits.initial[index];
            let unchanged = rise == source.shape.rise
                && (!matches!(source.shape.kind, 18..=29)
                    || edits
                        .profiles
                        .as_ref()
                        .is_some_and(|p| p.ordinal() == curve));
            let restore = next == 0 || unchanged;
            if restore && edits.original.is_empty() {
                // The refreshed package already contained this revision.
                continue;
            }
            let target = source.with_rise(rise).context("invalid live roof grid")?;
            let linear = matches!(source.shape.kind, 1..=3 | 5 | 6);
            let triangles = &self.mesh.triangles[range.start as usize..range.end as usize];
            for triangle in triangles.as_chunks::<3>().0 {
                let indices = triangle.map(|n| n as usize);
                for i in indices {
                    let vertex = &mut self.mesh.vertices[i];
                    let mut authored = *edits.original.entry(i).or_insert(*vertex);
                    *vertex = if restore {
                        authored
                    } else if linear && gable {
                        repitch(
                            authored,
                            [source.base, source.shape.rise],
                            rise,
                            gable,
                            finish,
                        )
                    } else if gable && authored.position[1] <= source.base {
                        authored
                    } else {
                        let [x, _, z] = authored.position;
                        let mut point = [x - edits.offset[0], z - edits.offset[1]];
                        if gable {
                            // Opposite sides of a finished wall share its
                            // centre-line height, including both end caps.
                            point = point.map(f32::round);
                        }
                        let old = source
                            .mesh_height(point, edits.profiles.as_ref())
                            .context("missing authored roof vertex")?;
                        let new = target
                            .mesh_height(point, profiles.as_ref())
                            .context("missing edited roof vertex")?;
                        if gable {
                            let previous = authored.position[1];
                            authored.position[1] = (new - 0.25).max(source.base) + 0.05;
                            if finish {
                                authored.uv[1] = 1.
                                    - (1. - authored.uv[1]) * (authored.position[1] - source.base)
                                        / (previous - source.base);
                            }
                        } else {
                            // Move underside and trim by the same delta as
                            // the slope so their fixed thickness survives.
                            authored.position[1] += new - old;
                        }
                        authored
                    };
                    let distance = Vec3::from_array(vertex.position).distance(center);
                    ensure!(distance.is_finite(), "invalid roof bounds");
                    self.mesh.radius = self.mesh.radius.max(distance);
                }
                if !(linear && gable) && !restore {
                    // Imported atlas faces own their vertices. A new curve
                    // changes the gradient independently on every triangle.
                    let [a, b, c] =
                        indices.map(|i| Vec3::from_array(self.mesh.vertices[i].position));
                    if let Some(normal) = (b - a).cross(c - a).try_normalize() {
                        for i in indices {
                            self.mesh.vertices[i].normal = normal.to_array();
                        }
                    }
                }
            }
        }
        Ok(Some(next))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lot_data::structures::{
        prepare_structures_with_details, BuildingView, RoofSurface, RoofVisibility, RoomSurfaces,
    };

    #[test]
    fn clipped_slopes_and_finished_gables_follow_the_same_grid() {
        let authored = Vertex {
            position: [2., 3.58, 4.],
            normal: Vec3::new(0., 1., 0.5).normalize().to_array(),
            uv: [0.4, 0.8],
        };
        let slope = repitch(authored, [3., 0.25], 0.75, false, false);
        assert!((slope.position[1] - 4.83).abs() < 1e-5);
        assert_eq!(slope.uv, authored.uv);
        assert!((slope.normal[2] / slope.normal[1] - 1.5).abs() < 1e-5);
        let side = repitch(authored, [3., 0.25], 0.75, true, true);
        assert_eq!(side.position, slope.position);
        assert!(side.uv[1] < slope.uv[1]);
        let mut floor = authored;
        floor.position[1] = 3.;
        assert_eq!(
            repitch(floor, [3., 0.25], 0.75, true, true).position,
            floor.position
        );
    }

    #[test]
    fn a_new_profile_reprojects_the_original_atlas_and_keeps_other_floor_sectors() -> Result<()> {
        let lot = crate::lot_data::demo::courtyard();
        let floor = &lot.floors[0];
        let curves = Profiles::parse("[PagodaGableCurves]\na=(0,0) (1,1)\nb=(0,0) (1,0.5)\n", 0);
        let shape = Piece::new(
            oh_world::lot_roof::RoofShape {
                kind: 18,
                start: [6., 8.],
                end: [18., 14.],
                rise: 0.5,
                square_ridge_x: true,
            },
            2,
            3.,
            [24., 20.],
        )
        .unwrap();
        let positions = [[9., 10.], [9., 11.], [10., 10.]]
            .map(|[x, z]| [x, shape.height([x, z], Some(&curves)).unwrap(), z]);
        let tile = [floor.level, floor.bounds.min[0], floor.bounds.min[1]];
        let details = RoofDetails {
            flat: BTreeMap::from([(floor.id, (tile, 0xf))]),
            pieces: BTreeMap::from([(88, shape)]),
            profiles: Some(curves.clone()),
            surfaces: vec![RoofSurface {
                id: 88,
                level: 2,
                material: lot.roofs[0].material,
                faces: vec![(positions, [[0., 0.], [0., 1.], [1., 0.]])],
            }],
            ..RoofDetails::default()
        };
        let mut structures = prepare_structures_with_details(
            &lot,
            &details,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &RoomSurfaces::default(),
            &BTreeMap::new(),
        )?
        .unwrap();
        let roof = structures
            .parts
            .iter()
            .position(|part| part.kind == StructureKind::Roof && part.id == 88)
            .unwrap();
        let index = structures.mesh.triangles[structures.mesh.parts[roof].start as usize] as usize;
        let original = structures.mesh.vertices[index];
        // The roofs that the shading maps are made for after an edit.
        let shown = |structures: &Structures| {
            let (pieces, profiles) = structures.shown_roofs();
            let height = |piece: &Piece| piece.height([9., 10.], profiles.as_ref()).unwrap();
            pieces.iter().map(height).collect::<Vec<_>>()
        };
        let authored = shape.height([9., 10.], details.profiles.as_ref()).unwrap();
        assert_eq!(shown(&structures), [authored]);
        let next = structures
            .project_roofs(|revision, ids, rises, curve, tiles, erased| {
                assert_eq!(revision, 0);
                assert_eq!(ids, &[88]);
                assert_eq!(tiles, &[tile]);
                erased.fill(0);
                rises[0] = 0.5;
                *curve = 1;
                5
            })?
            .unwrap();
        structures.roof_edits.revision = next;
        let edited = structures.mesh.vertices[index];
        assert!(edited.position[1] < original.position[1]);
        assert_ne!(edited.normal, original.normal);
        assert_eq!(edited.uv, original.uv);
        let curved = shape.height([9., 10.], Some(&curves.select(1))).unwrap();
        assert!(curved < authored);
        assert_eq!(shown(&structures), [curved]);
        let next = structures
            .project_roofs(|_, _, rises, _, _, _| {
                rises.fill(1.);
                7
            })?
            .unwrap();
        structures.roof_edits.revision = next;
        let steep = shape.with_rise(1.).unwrap();
        let steep = steep.height([9., 10.], Some(&curves.select(0))).unwrap();
        assert!(steep > authored);
        assert_eq!(shown(&structures), [steep]);
        assert!(structures
            .project_roofs(|prev, _, _, _, _, _| prev)?
            .is_none());
        let next = structures
            .project_roofs(|_, _, rises, _, _, erased| {
                rises.fill(-1.);
                erased.fill(2);
                6
            })?
            .unwrap();
        structures.roof_edits.revision = next;
        assert!(shown(&structures).is_empty());
        let mut visible = Vec::new();
        structures.visible_parts(
            [0., 20., 0.],
            BuildingView::Exterior,
            RoofVisibility::Always,
            &mut visible,
        )?;
        assert!(!visible.contains(&roof));
        assert_eq!(
            visible
                .iter()
                .filter(|&&i| {
                    let part = &structures.parts[i];
                    part.kind == StructureKind::Floor && part.id == floor.id
                })
                .count(),
            3
        );
        assert_eq!(structures.project_roofs(|_, _, _, _, _, _| 0)?, Some(0));
        assert_eq!(structures.mesh.vertices[index].position, original.position);
        assert_eq!(structures.mesh.vertices[index].normal, original.normal);
        assert_eq!(shown(&structures), [authored]);
        Ok(())
    }
}
