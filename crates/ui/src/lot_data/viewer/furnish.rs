//! The building and the placements of an installed lot, made from its streams.
//! Opening a lot and rebuilding an edited one both go through here.

use super::*;
use oh_world::lot_lighting_job::LotLightingJob;

pub(super) struct Furnished {
    pub(super) appearance: installed::ObjectAppearance,
    pub(super) finishes: installed::SurfaceAppearance,
    pub(super) roof_details: RoofDetails,
    pub(super) room_surfaces: structures::RoomSurfaces,
    pub(super) wall_heights: BTreeMap<u32, structures::WallHeights>,
    pub(super) wall_geometry: LotDetailStatus,
    pub(super) lighting: Option<LotLightingJob>,
    pub(super) lamps: Option<installed::room_lights::LiveLights>,
    pub(super) lowest_level: i32,
    pub(super) display_level: i32,
    pub(super) terrain_openings: Vec<bool>,
    pub(super) on_wall: objects::WallObjects,
    pub(super) openings: installed::openings::Saved,
    pub(super) cuts: installed::openings::Geometry,
}

/// An authored lot has no streams.
impl Default for Furnished {
    fn default() -> Self {
        Self {
            appearance: Default::default(),
            finishes: Default::default(),
            roof_details: Default::default(),
            room_surfaces: Default::default(),
            wall_heights: BTreeMap::new(),
            wall_geometry: LotDetailStatus::Unknown,
            lighting: None,
            lamps: None,
            lowest_level: 0,
            display_level: 0,
            terrain_openings: Vec::new(),
            on_wall: Default::default(),
            openings: Default::default(),
            cuts: Default::default(),
        }
    }
}

impl Furnished {
    /// Adds the building and the placements of the streams to `lot`.
    pub(super) fn new(
        parts: installed::CatalogParts,
        lot: &mut LotSpec,
        vfs: &Vfs,
        issues: &mut Vec<String>,
    ) -> Self {
        let mut appearance = parts.object_appearance;
        let mut bindings = parts.finishes;
        let stilts = std::mem::take(&mut bindings.stilts);
        let fences = std::mem::take(&mut bindings.fences);
        let finishes = installed::apply_surface_finishes(lot, bindings, parts.ground_floors);
        let mut wall_heights = parts.wall_heights;
        let mut wall_geometry = parts.wall_geometry;
        let (mut lighting, mut lamps) = (None, None);
        let mut room_surfaces = structures::RoomSurfaces::default();
        let mut roof_details = RoofDetails::default();
        let (fences, fence_issues) = fences.apply(lot, &mut wall_heights, vfs, &mut appearance);
        issues.extend(fence_issues);
        issues.extend(parts.attachments.apply(lot, vfs));
        appearance.use_alternate_products(lot, vfs);
        issues.extend(parts.stairs.apply(lot, vfs, &mut appearance));
        issues.extend(stilts.apply(lot, vfs, &mut appearance));
        if let Some(rooms) = parts.rooms {
            rooms.assign(lot);
            let roofs = parts.roof.as_ref().map(|roof| roof.lighting_roofs(vfs));
            lamps = rooms.lighting.live();
            let (levels, sunny, notes) = rooms.lighting.finish(Some(vfs), roofs.as_deref());
            issues.extend(notes);
            // The renderer starts at the lot's saved display level; the
            // viewed lot is the active one, so its solvers are active.
            let mut job = oh_world::lot_lighting_job::LotLightingJob::new(
                levels,
                &sunny,
                parts.display_level,
                true,
                oh_world::lot_lighting::GLOBAL_DETAIL,
            );
            match installed::room_lights::installed_no_light_rig(vfs) {
                Ok(rig) => job = job.with_no_light_rig(rig),
                Err(error) => {
                    issues.push(format!("Room lighting: NoLight rig unavailable: {error:#}"))
                }
            }
            lighting = Some(job);
            room_surfaces = rooms.surfaces;
            room_surfaces.wall_classes =
                installed::wall_classes(vfs, lot, parts.lowest_level, &parts.wall_products);
        }
        room_surfaces.wall_top = parts.wall_top;
        if let Some(roof) = parts.roof {
            let (notes, details) = roof.apply(lot, vfs);
            issues.extend(notes);
            roof_details = details;
            match roof.active_gables(lot, &parts.upper_edges, &finishes.walls, &roof_details, vfs) {
                Ok(gables) => {
                    roof_details.walls = gables.walls;
                    roof_details.near = gables.near;
                    roof_details.gable_atlas = gables.atlas;
                    for (reason, count) in gables.skipped {
                        issues.push(format!("Built {count} walls under a roof uncut: {reason}"));
                    }
                }
                Err(error) => {
                    wall_geometry = LotDetailStatus::Failed;
                    issues.push(format!("World lot gable walls: {error:#}"));
                }
            }
        } else if !parts.upper_edges.is_empty() {
            issues.push("Built walls under a roof uncut: no roof definition".into());
        }
        let (saved, mut hanging, mut opening_issues) = installed::openings::collect(
            (lot, &roof_details.near),
            vfs,
            parts.lowest_level,
            &appearance.wall_locations,
            &appearance.native_ids,
        );
        // The caps of low walls go with their walls, which only walls down lowers.
        for &id in &fences.low_parts {
            let part = objects::Behind {
                low_wall: true,
                ..Default::default()
            };
            hanging.insert_saved(id, part);
        }
        let openings = saved.with_fences(fences);
        let mut cuts = openings.apply(lot, &mut roof_details.near, vfs, parts.lowest_level, &[]);
        opening_issues.append(&mut cuts.issues);
        issues.extend(opening_issues);
        let mut furnished = Self {
            appearance,
            finishes,
            roof_details,
            room_surfaces,
            wall_heights,
            wall_geometry,
            lighting,
            lamps,
            lowest_level: parts.lowest_level,
            display_level: parts.display_level,
            terrain_openings: parts.terrain_openings,
            on_wall: hanging,
            openings,
            cuts,
        };
        let holes = furnished.floor_holes(lot);
        furnished.room_surfaces.ground = Some(structures::IntactGround {
            level: furnished.lowest_level.unsigned_abs(),
            cells: holes.iter().map(|hole| !hole).collect(),
        });
        furnished
    }

    /// The shading maps of the building. A lot without rooms has none.
    pub(super) fn outer_shading(&self, vfs: &Vfs) -> outer_shading::OuterShading {
        let Some(job) = &self.lighting else {
            return Default::default();
        };
        let pieces: Vec<_> = self.roof_details.pieces.values().copied().collect();
        let roofs = outer_shading::Roofs {
            pieces: &pieces,
            profiles: self.roof_details.profiles.as_ref(),
        };
        outer_shading::OuterShading::new(vfs, job, self.lowest_level, roofs)
    }

    /// Ground under coplanar floors would share their depth; the floors replace it.
    pub(super) fn floor_holes(&self, lot: &LotSpec) -> Vec<bool> {
        let mut holes = structures::floor_covered_terrain_cells(
            lot,
            &self.finishes.floors,
            self.lowest_level.unsigned_abs(),
        );
        for (hole, &opening) in holes.iter_mut().zip(&self.terrain_openings) {
            *hole |= opening;
        }
        holes
    }

    /// The placements as the exterior reflection sees them.
    pub(super) fn placements(&self, lot: &LotSpec) -> Result<LotObjects> {
        let mut objects = LotObjects::new(lot, 32.)?;
        objects.bind_native_ids(&self.appearance.native_ids, &self.appearance.hideable);
        objects.apply_placement_appearance(&self.appearance.diffuse, &self.appearance.plant_models);
        objects.scale_stilts(&self.appearance.stilt_scale);
        objects.set_gates(self.cuts.gates.clone());
        Ok(objects)
    }

    /// The placements of the main view, which also hide with their walls.
    pub(super) fn viewed_placements(
        &mut self,
        lot: &LotSpec,
        world_heading: f32,
    ) -> Result<LotObjects> {
        let mut objects = self.placements(lot)?;
        objects.set_world_heading(world_heading);
        objects.set_wall_objects(std::mem::take(&mut self.on_wall));
        objects.set_saved_parents(self.appearance.parents.clone());
        objects.set_stairs(self.appearance.stair_parts.keys().copied().collect());
        Ok(objects)
    }

    /// What the live changes of the building start from.
    pub(super) fn buildings(
        self,
        textures: TextureOptions,
        images: build_update::SurfaceImages,
    ) -> (build_update::Building, finishes_live::Building) {
        (
            build_update::Building {
                roof_details: self.roof_details,
                finishes: self.finishes,
                room_surfaces: self.room_surfaces,
                wall_heights: self.wall_heights,
                textures,
                saved: self.openings,
                images,
                revision: 0,
                overrides: Vec::new(),
                cleared: false,
            },
            finishes_live::Building {
                revision: 0,
                active: Vec::new(),
                built: 0,
                stairs: self.appearance.stair_parts,
                stilts: self.appearance.stilt_parts,
            },
        )
    }
}

/// Names the walls of the lot that did not reach the mesh. They will not come
/// any more, so that nobody has to wait for them.
pub(super) fn name_missing_walls(
    lot: &LotSpec,
    structures: Option<&Structures>,
    issues: &mut Vec<String>,
) {
    let installed: BTreeSet<_> = structures
        .iter()
        .flat_map(|geometry| geometry.parts())
        .filter(|part| part.kind == StructureKind::Wall)
        .map(|part| (part.level, part.id))
        .collect();
    let missing = (lot.walls.iter())
        .filter(|wall| !installed.contains(&(wall.level, wall.id)))
        .count();
    if missing > 0 {
        issues.push(format!("Built {missing} walls without geometry"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wall_without_geometry_is_named() {
        let mut lot = crate::lot_data::demo::courtyard();
        let mut issues = Vec::new();
        name_missing_walls(&lot, None, &mut issues);
        assert_eq!(
            issues,
            [format!("Built {} walls without geometry", lot.walls.len())]
        );
        lot.walls.clear();
        issues.clear();
        name_missing_walls(&lot, None, &mut issues);
        assert!(issues.is_empty());
    }

    #[test]
    #[ignore = "requires the installed game under OPENHOOD_GAME_DIR"]
    fn installed_house_takes_shade_from_its_roofs_and_the_ground() -> Result<()> {
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let game = GameInstall::discover_with_user_content(Path::new(&game), None)?;
        let vfs = Vfs::new(game.sources().to_vec())?;
        let world = (game.sources().iter())
            .map(Source::path)
            .find(|path| path.ends_with("Sunset Valley.world"))
            .context("no Sunset Valley")?;
        let key = "D063545B:00000000:6C11001BA64BDAF0".parse()?;
        let mut read = installed::read_lot(world, key)?;
        let mut issues = Vec::new();
        let made = Furnished::new(read.catalog, &mut read.spec, &vfs, &mut issues);
        let start = std::time::Instant::now();
        let shading = made.outer_shading(&vfs);
        let cost = start.elapsed();
        let structures = prepare_with_openings(
            &read.spec,
            &made.roof_details,
            &made.finishes.walls,
            &made.finishes.floors,
            &made.room_surfaces,
            &made.wall_heights,
            &made.cuts,
        )?
        .context("no building")?;
        let [roofs, walls] = structures.shaded_ranges(&shading);
        eprintln!("shading in {cost:?}, placed roofs {roofs:?}, walls {walls:?}");
        assert!(roofs[1] > 0 && roofs[0] == roofs[1], "{roofs:?}");
        // Walls that stand free on the ground are not all of the outer ranges.
        assert!(walls[0] * 10 > walls[1] * 9, "{walls:?}");
        Ok(())
    }
}
