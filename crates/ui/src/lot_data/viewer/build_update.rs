//! Rebuild only a changed lot. Keep the original opening masks and material
//! bindings so removing an object can expose the original wall and floor.

use super::{
    decode_image, installed, objects, prepare_with_openings, structures, wgpu, BTreeMap, BTreeSet,
    Context, LotDetailStatus, OpenLot, PreparedTexture, PreviewRenderer, Result, RoofDetails,
    StructureKind, Structures, TextureOptions, Tgi, Vfs,
};
use oh_world::lot_build::{Opening, Snapshot};

pub(super) struct Building {
    pub(super) saved: installed::openings::Saved,
    pub(super) roof_details: RoofDetails,
    pub(super) finishes: installed::SurfaceAppearance,
    pub(super) room_surfaces: structures::RoomSurfaces,
    pub(super) wall_heights: BTreeMap<u32, structures::WallHeights>,
    pub(super) doors: BTreeMap<u32, BTreeSet<(u32, u32)>>,
    pub(super) textures: TextureOptions,
    pub(super) overrides: Vec<Opening>,
    pub(super) force: bool,
    pub(super) revision: u64,
    pub(super) cleared: bool,
}

impl Building {
    pub(super) fn hidden_doors(
        &self,
        structures: Option<&Structures>,
        visible: &[usize],
    ) -> BTreeSet<u32> {
        let Some(structures) = structures.filter(|_| self.force && !self.doors.is_empty()) else {
            return BTreeSet::new();
        };
        let walls: BTreeSet<_> = visible
            .iter()
            .filter_map(|&i| structures.parts().get(i))
            .filter(|p| p.kind == StructureKind::Wall && !p.lowered())
            .map(|p| (p.level, p.id))
            .collect();
        self.doors
            .iter()
            .filter_map(|(&id, sides)| sides.is_disjoint(&walls).then_some(id))
            .collect()
    }
}

pub(super) fn material(
    roof: &RoofDetails,
    finishes: &installed::SurfaceAppearance,
    vfs: &Vfs,
    key: Tgi,
    options: TextureOptions,
) -> Result<PreparedTexture> {
    if let Some((atlas, image)) = &roof.gable_atlas {
        if key == *atlas {
            anyhow::ensure!(
                image.size.iter().all(|&side| side <= options.max_dimension),
                "texture exceeds the GPU limit"
            );
            return Ok(PreparedTexture {
                size: image.size,
                row_pitch: image.row_pitch,
                layout: image.layout,
                data: image.data.clone(),
            });
        }
    }
    if let Some((atlas, bytes)) = &roof.atlas {
        if key == *atlas {
            return decode_image(bytes, options);
        }
    }
    match finishes.recipes.get(&key) {
        Some(recipe) => crate::viewer_data::object_recipe::compose_program(vfs, recipe, options),
        None => objects::read_image(vfs, key, options),
    }
}

impl OpenLot {
    /// Read only revisions newer than the displayed snapshot. A failed
    /// upload leaves the revision unchanged so the next frame retries.
    pub fn refresh_build(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        preview: &PreviewRenderer,
        read: impl FnOnce(u64) -> Result<Option<Snapshot>>,
    ) -> Result<()> {
        let Some(build) = self.build.as_mut() else {
            return Ok(());
        };
        let Some(next) = read(build.revision)? else {
            return Ok(());
        };
        if next.cleared && !build.cleared {
            let lot = self.scene.snapshot().context("missing lot scene")?;
            let ground = self.terrain_update.clear_holes(&lot.terrain.heights)?;
            self.terrain.restore_ground_cells(device, &ground)?;
            let level = self.scene.clear_building();
            self.levels.clear();
            self.levels.push(level);
            self.visible_levels.clear();
            self.lot_lighting_lowest_level = 0;
            self.lot_lighting_display_level = 0;
            self.interior_lightmaps.invalidate();
            self.objects.clear_saved_placements();
            if let Some(probe) = &mut self.exterior_probe {
                probe.objects.clear_saved_placements();
                probe.requested_at = None;
            }
            self.structures = None;
            self.weather.changed_structure();
            self.saved_exterior = None;
            self.visible_parts.clear();
            self.lot_lighting = None;
            self.wall_geometry = LotDetailStatus::Complete;
            build.doors.clear();
            build.cleared = true;
        } else if !build.cleared && build.overrides != next.openings {
            let mut lot = self.scene.snapshot().context("missing lot scene")?;
            let vfs = self.assets.vfs();
            let cuts = build.saved.apply(
                &mut lot,
                &mut build.roof_details.near,
                vfs,
                self.lot_lighting_lowest_level,
                &next.openings,
            );
            let structures = prepare_with_openings(
                &lot,
                &build.roof_details,
                &build.finishes.walls,
                &build.finishes.floors,
                &build.room_surfaces,
                &build.wall_heights,
                &cuts.floors,
            )?;
            let uploaded = if let Some(s) = structures {
                let (mesh, issues) = s.upload(device, queue, preview, |key| {
                    material(
                        &build.roof_details,
                        &build.finishes,
                        vfs,
                        key,
                        build.textures,
                    )
                })?;
                self.structure_issues.extend(
                    issues
                        .into_iter()
                        .map(|(id, err)| format!("Surface material {id}: {err}")),
                );
                Some((s, mesh))
            } else {
                None
            };
            self.scene.update_wall_openings(&lot.walls);
            self.structures = uploaded;
            self.weather.changed_structure();
            self.interior_lightmaps.invalidate();
            self.structure_issues.extend(cuts.issues);
            build.doors = cuts.doors;
            if let Some(probe) = &mut self.exterior_probe {
                probe.objects.set_gates(cuts.gates.clone());
                probe.requested_at = None;
            }
            self.objects.set_gates(cuts.gates);
        }
        build.overrides = next.openings;
        build.force = next.force_door_check;
        build.revision = next.revision;
        Ok(())
    }
}
