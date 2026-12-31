//! Routing resources inherited by an active saved world from its installed world.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot_routing, types, world_bounds, world_heightmap, world_pond, world_roads, world_routing,
    world_water,
};

use crate::{
    route_search::planner::{streets::Components, world_blockers::WorldBlockers},
    save_slot::IndexedSaveSlot,
    saved_world_objects::SavedWorldObject,
    tracked::Tracked,
};

#[cfg(test)]
mod blocker;
#[cfg(all(test, native_stubs))]
mod installed_worlds;
pub(crate) mod rails;
mod settled;
mod shape_spaces;
mod stairs;
#[cfg(test)]
mod walk;
mod world_blockers;
#[cfg(all(native_stubs, test))]
pub(crate) use settled::private_key;
pub(crate) use settled::Settled;
#[cfg(native_stubs)]
pub(crate) use settled::{water_links, FirstShape, WATER_BODIES, WIDEST_WATER_PADDING};
use shape_spaces::LotShapeSpaces;
#[cfg(test)]
pub(crate) use walk::tests::fixture as routing_fixture;

pub(crate) struct SavedWorldRouting {
    /// Lots whose ground or registered shapes changed since the last world build.
    pub(crate) dirty_lots: std::collections::BTreeSet<u64>,
    /// Lots whose walls, floors or ground differ from their routing data.
    /// Their shapes are rebuilt whenever that data is read again.
    pub(crate) built_lots: std::collections::BTreeSet<u64>,
    /// Prepared once the saved package provides object footprints and slots.
    pub(crate) grid: crate::route_search::planner::world_grid::WorldGrid,
    pub(crate) graph: world_routing::Graph,
    pub(crate) components: Components,
    pub(crate) bounds: world_bounds::WorldBounds,
    pub(crate) heightmap: world_heightmap::WorldHeightmap,
    pub(crate) terrain: crate::route_search::height::terrain::Terrain,
    /// World X/Z extents (`World+0xB4..+0xC0`): min X, min Z, max X, max Z.
    pub(crate) extents: Option<[f32; 4]>,
    /// The sea surface height, when the world has a water resource.
    pub(crate) sea_level: Option<f32>,
    /// The world's ponds; a saved pond replaces the installed one of its instance.
    pub(crate) ponds: Vec<world_pond::WorldPond>,
    /// The world's road network, when it has one.
    pub(crate) roads: Option<crate::road_network::Roads>,
    pub(crate) rails: rails::Rails,
    pub(crate) lots: Vec<lot_routing::LotPlacement>,
    portals: HashMap<u64, Vec<lot_routing::PortalCost>>,
    /// Portal lock flag of each lot routing record (`LotRouting+0x8F`).
    pub(crate) portal_locks: HashMap<u64, bool>,
    shape_spaces: HashMap<u64, LotShapeSpaces>,
    stairs: HashMap<(u64, u64), oh_formats::lot::ModularStairPlacement>,
    /// What was refused to an owner without ending the session. Each is
    /// named in the log once.
    refused: HashSet<(&'static str, u64)>,
    #[cfg(native_stubs)]
    pub(crate) doors: crate::saved_native_reader::Doors,
    /// Owners whose footprint flags differ from those their saved shapes were built from.
    stale_shapes: Tracked<HashSet<u64>>,
    /// Stale owners known to have left the place of their shapes.
    misplaced: Tracked<HashMap<u64, Misplaced>>,
    /// Owners whose shapes left the navigation spaces with their object manager or footprint.
    removed_owners: Tracked<HashSet<u64>>,
    /// Shapes on another lot or level than their saved ones, which are not
    /// registered meanwhile. Kept while the footprint is hidden.
    settled: Tracked<HashMap<u64, std::sync::Arc<Settled>>>,
    /// The ground of lots saved without its materials, once it is asked for.
    grounds: Tracked<HashMap<u64, std::sync::Arc<LotGround>>>,
    footings: HashMap<u64, settled::Footing>,
    /// Sims whose contour the running scripts have set or removed.
    #[cfg(native_stubs)]
    scripted: HashSet<u64>,
    /// Removed owners whose footprint is shown, but takes no place where the
    /// object is now: on a carrier or outside every lot.
    waiting: HashSet<u64>,
    /// Rebuilt first-group outlines in lot coordinates, by lot and shape index.
    outlines: Tracked<HashMap<(u64, u32), Outline>>,
    /// Outlines rebuilt from the footprint flags, in lot coordinates at the
    /// pose they were rebuilt in. A move projects these (or the cached saved
    /// group) anew, as the original does, rather than the last moved outline.
    base_outlines: HashMap<(u64, u32), Outline>,
    /// Lot footprints that reach into the world.
    pub(crate) blockers: WorldBlockers,
    /// Passages saved without variants, completed at the end of the load.
    #[cfg(native_stubs)]
    pub(crate) portal_fills: crate::saved_native_reader::PortalFills,
    world_shapes: HashMap<u64, world_blockers::OwnerShapes>,
}

/// Circles around an object in world XZ that hold every shape it may have,
/// however it is turned or tilted.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reach {
    pub(crate) center: [f32; 2],
    /// The lowest and the highest floor of a lot that they are on, when known.
    pub(crate) floors: Option<[i32; 2]>,
    /// With the padding used on a lot.
    pub(crate) lot: f32,
    /// With the wider margins of the world's own contours.
    pub(crate) world: f32,
}

struct Misplaced {
    /// The lot it was to be registered on, when known.
    lot: Option<u64>,
    /// `None` when it may be anywhere.
    reach: Option<Reach>,
    /// The base outline still describes the footprint: only the place the
    /// owner stands at could not be taken.
    based: bool,
}

/// Where a carried shape is registered.
enum Registration {
    /// On its saved lot and level.
    Saved((u64, u32), Outline),
    Settled(Settled),
}

/// The materials of a lot's ground, with their route costs.
#[cfg_attr(not(native_stubs), allow(dead_code))]
#[derive(Debug, Default, PartialEq)]
pub(crate) struct LotGround {
    /// Of the commonest material, which has no patches.
    pub(crate) cost: f32,
    pub(crate) patches: Vec<GroundPatch>,
}

#[cfg_attr(not(native_stubs), allow(dead_code))]
#[derive(Debug, PartialEq)]
pub(crate) struct GroundPatch {
    pub(crate) material: u8,
    pub(crate) cost: f32,
    /// In lot XZ coordinates.
    pub(crate) contour: Vec<[f32; 2]>,
}

/// Closed polygons in lot XZ coordinates.
type Outline = Vec<Vec<[f32; 2]>>;

/// World XZ outlines of an object's areas for the floor `level` above it.
pub(crate) struct FloorAreas {
    pub(crate) level: i8,
    /// All of them at the saved pose.
    pub(crate) areas: Outline,
    /// The enabled ones where the object stands.
    pub(crate) current: Outline,
}

/// Validate a replacement before the package and live object roster change.
#[cfg(native_stubs)]
pub(crate) struct ClearedLot {
    placement: lot_routing::LotPlacement,
    portals: Vec<lot_routing::PortalCost>,
    spaces: LotShapeSpaces,
}

#[cfg(native_stubs)]
impl ClearedLot {
    pub(crate) fn read(id: u64, bytes: &[u8]) -> Result<Self> {
        let lot = lot_routing::parse(bytes)?;
        ensure!(lot.placement().id() == id, "cleared lot id mismatch");
        Ok(Self {
            placement: lot.placement(),
            portals: lot.portal_costs()?,
            spaces: LotShapeSpaces::read(&lot)?,
        })
    }
}

/// Largest per-axis distance at which a saved outline vertex matches a rebuilt one.
///
/// Saved outline vertices differ from the transformed FTPT vertices by up to
/// about 0.005 m in P01.
pub(crate) const OUTLINE_TOLERANCE: f32 = 0.02;

impl SavedWorldRouting {
    #[cfg(native_stubs)]
    pub(crate) fn clear_building(
        &mut self,
        id: u64,
        owners: &std::collections::BTreeSet<u64>,
        replacement: Option<ClearedLot>,
    ) {
        self.stairs
            .retain(|&(lot, owner), _| lot != id && !owners.contains(&owner));
        for portals in self.portals.values_mut() {
            portals.retain(|p| !owners.contains(&p.owner));
        }
        self.outlines.retain(|&(lot, _), _| lot != id);
        self.grounds.take(&id);
        self.base_outlines.retain(|&(lot, _), _| lot != id);
        for &owner in owners {
            self.remove_owner_shapes(owner);
        }
        if let Some(next) = replacement {
            self.shape_spaces.insert(id, next.spaces);
            self.portals.insert(id, next.portals);
            self.portal_locks.insert(id, false);
            if let Some(placement) = self.lots.iter_mut().find(|lot| lot.id() == id) {
                *placement = next.placement;
            }
        }
    }

    #[cfg(native_stubs)]
    pub(crate) fn add_lot(&mut self, data: &[u8]) -> Result<()> {
        let routing = lot_routing::parse(data)?;
        let placement = routing.placement();
        let id = placement.id();
        ensure!(
            !self.lots.iter().any(|p| p.id() == id),
            "duplicate routing lot"
        );
        let spaces = LotShapeSpaces::read(&routing)?;
        let portals = routing.portal_costs()?;
        self.lots.push(placement);
        self.shape_spaces.insert(id, spaces);
        self.portals.insert(id, portals);
        self.portal_locks.insert(id, false);
        Ok(())
    }

    /// The size and ground level that the world blockers need of a lot.
    #[cfg(all(native_stubs, test))]
    pub(crate) fn set_footing(&mut self, lot: u64, dimensions: [u32; 2], base: i32) {
        self.footings
            .insert(lot, settled::Footing { dimensions, base });
    }

    #[cfg(native_stubs)]
    pub(crate) fn forget_lot(&mut self, id: u64) {
        self.lots.retain(|p| p.id() != id);
        self.grounds.take(&id);
        self.portal_locks.remove(&id);
        self.portals.remove(&id);
        self.shape_spaces.remove(&id);
        self.stairs.retain(|(lot, _), _| *lot != id);
        let visitors = self.settled.iter();
        let visitors = visitors.filter(|&(_, settled)| settled.lot == id);
        let refused = self.misplaced.iter();
        let refused = refused.filter(|&(_, found)| found.lot == Some(id));
        let owners = visitors
            .map(|(&owner, _)| owner)
            .chain(refused.map(|(&owner, _)| owner));
        let owners = owners.filter(|&owner| !self.owner_removed(owner));
        // They now stand outside every lot, not where they were saved.
        for owner in owners.collect::<Vec<_>>() {
            self.wait_for_place(owner);
        }
        self.settled.retain(|_, settled| settled.lot != id);
    }

    pub(crate) fn removed_owners(&self) -> &HashSet<u64> {
        &self.removed_owners
    }

    pub(crate) fn stale_shapes(&self) -> &HashSet<u64> {
        &self.stale_shapes
    }

    pub(crate) fn outlines(&self) -> &HashMap<(u64, u32), Outline> {
        &self.outlines
    }

    #[cfg(native_stubs)]
    pub(crate) fn grounds(&self) -> &HashMap<u64, std::sync::Arc<LotGround>> {
        &self.grounds
    }

    #[cfg(native_stubs)]
    pub(crate) fn draw_ground(&mut self, lot: u64, ground: LotGround) {
        self.grounds.insert(lot, ground.into());
    }

    /// Changes whenever [`Self::removed_owners`], [`Self::stale_shapes`],
    /// [`Self::outlines`], [`Self::settled`], [`Self::grounds`] or the set of
    /// [`Self::misplaced`] owners may have changed.
    pub(crate) fn shape_revisions(&self) -> [u64; 5] {
        [
            self.removed_owners.revision(),
            self.stale_shapes.revision(),
            self.outlines.revision(),
            self.settled.revision(),
            self.grounds.revision(),
        ]
    }

    /// Changes whenever a [`Self::misplaced`] owner may have moved.
    pub(crate) fn reach_revision(&self) -> u64 {
        self.misplaced.revision()
    }

    /// The owner's flags equal the saved ones again, so its saved shapes apply.
    #[track_caller]
    pub(crate) fn restore_saved_shapes(&mut self, owner: u64) {
        self.mark_shapes_stale(owner);
        self.forget_base_outline(owner);
        if self.refresh_world_owner(owner) {
            self.stale_shapes.remove(&owner);
        }
    }

    /// The owner's saved shapes no longer describe its footprint and cannot be rebuilt.
    #[track_caller]
    pub(crate) fn mark_shapes_stale(&mut self, owner: u64) {
        self.withdraw_shapes(owner);
        if self.misplaced.take(&owner).is_some() {
            self.stale_shapes.touch();
        }
    }

    #[track_caller]
    fn withdraw_shapes(&mut self, owner: u64) {
        self.invalidate_world_owner(owner);
        self.stale_shapes.insert(owner);
        self.settled.take(&owner);
        let shape_spaces = &self.shape_spaces;
        self.outlines.retain(|&(lot, index), _| {
            shape_spaces
                .get(&lot)
                .and_then(|spaces| spaces.geometry.owner(index))
                != Some(owner)
        });
    }

    /// The owner's shapes left their old place, but could not be registered
    /// on `lot`, where it stands now. Queries that may meet it within `reach` stay
    /// unsupported until a later carry succeeds.
    ///
    /// Without a reach it may be anywhere, unless its outline was already
    /// unknown before: that owner is treated as standing at its old place.
    #[track_caller]
    #[cfg(native_stubs)]
    pub(crate) fn suspend_shapes(&mut self, owner: u64, lot: Option<u64>, reach: Option<Reach>) {
        if self.owner_removed(owner) {
            self.mark_shapes_stale(owner);
            return;
        }
        let known = !self.stale_shapes.contains(&owner) || self.is_uncarried(owner);
        let shaped = self.has_lot_shape(owner);
        let was_misplaced = self.misplaced.contains_key(&owner);
        self.withdraw_shapes(owner);
        if let Some(reach) = reach {
            // Only the shape on the base level of a lot is in the world too.
            let base = lot.and_then(|lot| self.footings.get(&lot)).map(|f| f.base);
            if base
                .zip(reach.floors)
                .is_some_and(|(base, [low, high])| !(low..=high).contains(&base))
            {
                self.blockers.resolved(owner);
            } else {
                self.blockers.limit(owner, reach.center, reach.world);
            }
        }
        let misplaced = (known || reach.is_some()) && shaped;
        if misplaced {
            let based = known;
            self.misplaced
                .insert(owner, Misplaced { lot, reach, based });
        } else {
            self.misplaced.take(&owner);
        }
        // The lot tables drop the old place of a misplaced owner; where it
        // is now is laid over them.
        if misplaced != was_misplaced {
            self.stale_shapes.touch();
        }
    }

    /// [`Self::suspend_shapes`] for a created object, which need not have had
    /// a shape before.
    #[track_caller]
    #[cfg(native_stubs)]
    pub(crate) fn suspend_created(&mut self, owner: u64, lot: Option<u64>, reach: Option<Reach>) {
        self.blockers.invalidate(owner, |_, _, _| {});
        self.suspend_shapes(owner, lot, reach);
        if !self.owner_removed(owner) {
            let based = false;
            self.misplaced
                .insert(owner, Misplaced { lot, reach, based });
            self.stale_shapes.touch();
        }
    }

    /// Stale only because its base outline could not be carried along.
    pub(crate) fn is_uncarried(&self, owner: u64) -> bool {
        self.misplaced.get(&owner).is_some_and(|found| found.based)
    }

    /// The misplaced owners whose footprint is shown, and where each may be.
    pub(crate) fn misplaced(&self) -> impl Iterator<Item = (u64, Option<Reach>)> + '_ {
        self.misplaced
            .iter()
            .map(|(&owner, found)| (owner, found.reach))
            .filter(|&(owner, _)| !self.owner_removed(owner))
    }

    /// The owner has a shape on some lot, whether or not it is registered.
    pub(crate) fn has_lot_shape(&self, owner: u64) -> bool {
        self.settled.contains_key(&owner)
            || self.misplaced.contains_key(&owner)
            || self.owned_shapes(owner).next().is_some()
    }

    /// The save holds a shape of the owner on some lot.
    #[cfg(native_stubs)]
    pub(crate) fn has_saved_shape(&self, owner: u64) -> bool {
        self.owned_shapes(owner).next().is_some()
    }

    /// The owner's saved object shapes with their lots.
    fn owned_shapes(
        &self,
        owner: u64,
    ) -> impl Iterator<Item = (u64, &lot_routing::ObjectShape)> + '_ {
        self.shape_spaces.iter().flat_map(move |(&lot, spaces)| {
            let owned = spaces.owned(owner).iter();
            owned.filter_map(move |&index| Some((lot, spaces.geometry.shape(index)?)))
        })
    }

    /// The saved shapes hold more than one first group, which is all that a
    /// carry takes along.
    #[cfg(native_stubs)]
    pub(crate) fn outgrows_carry(&self, owner: u64) -> bool {
        let mut shapes = self.owned_shapes(owner).map(|(_, shape)| shape);
        let first = shapes.next();
        let others = first.is_some_and(|shape| {
            let mut others = shape.groups.iter().skip(1);
            others.any(|group| !group.contours.is_empty())
        });
        others || shapes.next().is_some()
    }

    /// Leaves the owner without a shape on every lot.
    #[cfg(native_stubs)]
    #[track_caller]
    pub(crate) fn clear_lot_shapes(&mut self, owner: u64) -> Result<(), &'static str> {
        let home = self.owned_shapes(owner).next().map(|(lot, _)| lot);
        if let Some(home) = home {
            // An empty registration keeps the saved ones away.
            self.register_created(owner, (home, 0), Vec::new())?;
        } else {
            self.mark_shapes_stale(owner);
            self.stale_shapes.remove(&owner);
        }
        Ok(())
    }

    fn only_shape(&self, owner: u64) -> Result<(u64, &lot_routing::ObjectShape), &'static str> {
        let mut shapes = self.owned_shapes(owner);
        match (shapes.next(), shapes.next()) {
            (None, _) => Err("no_shape"),
            (Some(found), None) => Ok(found),
            _ => Err("several_shapes"),
        }
    }

    pub(crate) fn placement(&self, id: u64) -> Option<&lot_routing::LotPlacement> {
        self.lots.iter().find(|lot| lot.id() == id)
    }

    /// The floors above the owner that its shapes are for.
    #[cfg(native_stubs)]
    pub(crate) fn shape_levels(&self, owner: u64) -> Vec<i8> {
        self.owned_shapes(owner)
            .map(|(_, shape)| shape.level_offset)
            .collect()
    }

    /// The largest padding a registered shape of the owner may get.
    #[cfg(native_stubs)]
    pub(crate) fn largest_padding(&self, owner: u64) -> Option<f32> {
        use crate::route_search::planner::world_blockers::largest_padding;
        let mut shapes = self.owned_shapes(owner).peekable();
        if shapes.peek().is_none() {
            return Some(settled::REFERENCE_PADDING);
        }
        shapes.try_fold(0.0_f32, |most, (lot, shape)| {
            let geometry = &self.shape_spaces.get(&lot)?.geometry;
            Some(most.max(largest_padding(geometry, shape.index)?))
        })
    }

    /// World XZ points of the outlines a move projects, over all shapes of
    /// the owner.
    #[cfg(native_stubs)]
    pub(crate) fn base_points(&self, owner: u64) -> Option<Vec<[f32; 2]>> {
        let mut points = Vec::new();
        for (id, shape) in self.owned_shapes(owner) {
            let lot = self.placement(id)?;
            let contours = match self.base_outlines.get(&(id, shape.index)) {
                Some(outline) => outline,
                None => &shape.groups.first().filter(|g| g.cached)?.contours,
            };
            points.extend(contours.iter().flatten().map(|&[x, z]| {
                let [x, _, z] = lot.local_to_world([x, 0.0, z]);
                [x, z]
            }));
        }
        (!points.is_empty()).then_some(points)
    }

    /// Replaces the first-group outlines of the owner's object shapes.
    ///
    /// `floors` holds the areas for each floor that it has a shape for. The
    /// replacement is accepted only when areas make up every cached group;
    /// otherwise the owner's saved shapes stay unusable until its flags
    /// return to the saved ones.
    #[track_caller]
    pub(crate) fn replace_owner_outline(&mut self, owner: u64, floors: &[FloorAreas]) -> bool {
        let replaced = self.rebuilt_outlines(owner, floors);
        self.mark_shapes_stale(owner);
        let Some(replaced) = replaced else {
            return false;
        };
        for (key, outline) in &replaced {
            self.outlines.insert(*key, outline.clone());
        }
        if !self.refresh_world_owner(owner) {
            return false;
        }
        // The base changes only with a registered outline, as its pose does.
        self.base_outlines.extend(replaced);
        self.stale_shapes.remove(&owner);
        true
    }

    fn forget_base_outline(&mut self, owner: u64) {
        let shape_spaces = &self.shape_spaces;
        self.base_outlines.retain(|&(lot, index), _| {
            shape_spaces
                .get(&lot)
                .and_then(|spaces| spaces.geometry.owner(index))
                != Some(owner)
        });
    }

    /// Carries the owner's only object shape with its object.
    ///
    /// The original registers the footprint again at the object's new pose
    /// by projecting it through the whole transform. `step` maps a world XZ
    /// point of the base outline (the cached saved group, or the outline last
    /// rebuilt from the flags) from the pose it was built in to the new pose.
    /// `lot` and `level` are of its Location, with lot 0 outside every lot.
    /// Its lot must have the floors that the shape needs. After an error the
    /// caller suspends the shapes.
    #[track_caller]
    pub(crate) fn move_owner_outline(
        &mut self,
        owner: u64,
        place: (u64, i32),
        step: impl Fn([f32; 2]) -> [f32; 2],
    ) -> Result<(), &'static str> {
        let registration = self.carried(owner, place, step)?;
        self.mark_shapes_stale(owner);
        match registration {
            Registration::Saved(key, outline) => {
                self.outlines.insert(key, outline);
            }
            Registration::Settled(settled) => {
                self.settled.insert(owner, settled.into());
            }
        }
        if !self.refresh_world_owner(owner) {
            self.mark_shapes_stale(owner);
            self.keep_base(owner);
            return Err("refresh");
        }
        self.stale_shapes.remove(&owner);
        Ok(())
    }

    fn carried(
        &self,
        owner: u64,
        (lot, level): (u64, i32),
        step: impl Fn([f32; 2]) -> [f32; 2],
    ) -> Result<Registration, &'static str> {
        let (home, shape) = self.only_shape(owner)?;
        let spaces = self.shape_spaces.get(&home).ok_or("no_placement")?;
        // Outside every lot the outline goes into the world with the ground
        // level of its own lot, which keeps what still overlaps its square.
        let (lot, level) = if lot != 0 {
            (lot, level)
        } else {
            let base = self.footings.get(&home).map(|footing| footing.base);
            (home, base.or(spaces.saved_level(owner)).unwrap_or(level))
        };
        let to = self.placement(lot).ok_or("other_lot")?;
        let from = self.placement(home).ok_or("no_placement")?;
        // The base outline does not describe the footprint of such an owner.
        if self.stale_shapes.contains(&owner) && !self.is_uncarried(owner) {
            return Err("stale");
        }
        let key = (home, shape.index);
        let base = match self.base_outlines.get(&key) {
            Some(outline) => outline,
            None => {
                let saved = shape.groups.first().filter(|group| group.cached);
                &saved.ok_or("uncached")?.contours
            }
        };
        let project = |&[x, z]: &[f32; 2]| {
            let [x, _, z] = from.local_to_world([x, 0.0, z]);
            let [x, z] = step([x, z]);
            let [x, _, z] = to.world_to_local([x, 0.0, z]);
            [x, z]
        };
        let outline: Outline = base
            .iter()
            .map(|contour| contour.iter().map(project).collect())
            .collect();
        if !outline.iter().flatten().flatten().all(|n| n.is_finite()) {
            return Err("non_finite");
        }
        if lot == home && !spaces.contradicts_placement_level(owner, level) {
            // An outline replaces the first group only.
            if self.outgrows_carry(owner) {
                return Err("several_groups");
            }
            return Ok(Registration::Saved(key, outline));
        }
        if !self.shape_spaces.contains_key(&lot) {
            return Err("other_lot");
        }
        spaces
            .settle(shape.index, (lot, level), outline)
            .map(Registration::Settled)
    }

    fn rebuilt_outlines(
        &self,
        owner: u64,
        floors: &[FloorAreas],
    ) -> Option<Vec<((u64, u32), Outline)>> {
        let mut seen = HashSet::new();
        let rebuilt: Vec<_> = self
            .owned_shapes(owner)
            .map(|(lot, shape)| {
                // Two shapes for one floor would share its areas in a way
                // that the saved contours do not tell.
                let level = shape.level_offset;
                let floor = floors.iter().find(|floor| floor.level == level)?;
                seen.insert(level)
                    .then(|| self.rebuilt_outline(lot, shape, floor))?
            })
            .collect::<Option<_>>()?;
        (!rebuilt.is_empty()).then_some(rebuilt)
    }

    fn rebuilt_outline(
        &self,
        lot_id: u64,
        shape: &lot_routing::ObjectShape,
        floor: &FloorAreas,
    ) -> Option<((u64, u32), Outline)> {
        let lot = self.lots.iter().find(|lot| lot.id() == lot_id)?;
        let local = |outlines: &[Vec<[f32; 2]>]| -> Vec<Vec<[f32; 2]>> {
            outlines
                .iter()
                .map(|outline| {
                    outline
                        .iter()
                        .map(|&[x, z]| {
                            let [x, _, z] = lot.world_to_local([x, 0.0, z]);
                            [x, z]
                        })
                        .collect()
                })
                .collect()
        };
        let group = shape.groups.first().filter(|group| group.cached)?;
        built_from(&group.contours, &local(&floor.areas))
            .then(|| ((lot_id, shape.index), local(&floor.current)))
    }

    /// The owner's registered type-4 shapes put it on another level, or disagree.
    ///
    /// An owner without registered shapes contradicts no level.
    pub(super) fn contradicts_placement_level(&self, lot: u64, owner: u64, level: i32) -> bool {
        if let Some(settled) = self.settled.get(&owner).filter(|s| s.lot == lot) {
            return settled.level != level;
        }
        self.shape_spaces
            .get(&lot)
            .is_some_and(|space| space.contradicts_placement_level(owner, level))
    }

    /// The owner still has routing shapes, portals or a stair on some lot.
    pub(super) fn has_owner(&self, owner: u64) -> bool {
        (!self.removed_owners.contains(&owner)
            && (self.blockers.exterior_info(owner).is_some() || self.has_lot_shape(owner)))
            || self.has_transition(owner)
    }

    /// The owner is a modular flight, whose teardown is not reconstructed.
    #[cfg(native_stubs)]
    pub(super) fn has_stair(&self, owner: u64) -> bool {
        self.stairs.keys().any(|&(_, stair)| stair == owner)
    }

    /// The owner has portals or a stair.
    pub(super) fn has_transition(&self, owner: u64) -> bool {
        self.portals
            .values()
            .flatten()
            .any(|portal| portal.owner == owner)
            || self.stairs.keys().any(|&(_, stair)| stair == owner)
    }

    /// Every owner for which [`Self::has_transition`] holds.
    #[cfg(native_stubs)]
    pub(crate) fn transition_owners(&self) -> HashSet<u64> {
        let portals = self.portals.values().flatten().map(|portal| portal.owner);
        portals
            .chain(self.stairs.keys().map(|&(_, stair)| stair))
            .collect()
    }

    /// Footprint event `0x0A` tells the lot manager to remove the owner's
    /// shapes from every navigation space.
    ///
    /// Owners with portals or a stair are refused: their teardown is not
    /// reconstructed yet.
    pub(super) fn remove_owner_shapes(&mut self, owner: u64) -> bool {
        if owner == 0 || self.has_transition(owner) {
            return false;
        }
        self.mark_shapes_stale(owner);
        self.forget_base_outline(owner);
        self.stale_shapes.remove(&owner);
        self.removed_owners.insert(owner);
        self.waiting.remove(&owner);
        self.blockers.withdraw(owner);
        self.world_shapes.remove(&owner);
        true
    }

    /// The owner's shapes left the navigation spaces.
    pub(super) fn owner_removed(&self, owner: u64) -> bool {
        self.removed_owners.contains(&owner)
    }

    /// Hiding a footprint suspends its shapes without discarding the saved
    /// outlines needed to register the same footprint again.
    #[track_caller]
    pub(super) fn set_footprint_registration(&mut self, owner: u64, enabled: bool) {
        self.waiting.remove(&owner);
        if enabled {
            if !self.removed_owners.remove(&owner) {
                return;
            }
            if self.stale_shapes.contains(&owner) || !self.refresh_world_owner(owner) {
                let uncarried = self.is_uncarried(owner);
                self.mark_shapes_stale(owner);
                if uncarried {
                    self.keep_base(owner);
                }
            }
        } else if self.removed_owners.insert(owner) {
            self.invalidate_world_owner(owner);
            self.blockers.withdraw(owner);
        }
    }

    /// The owner is stale, but a later carry may use its base outline.
    fn keep_base(&mut self, owner: u64) {
        let found = Misplaced {
            lot: None,
            reach: None,
            based: true,
        };
        self.misplaced.insert(owner, found);
    }

    /// The owner has no shapes at all, so none of them can be out of date.
    #[cfg(native_stubs)]
    pub(super) fn forget_shapeless(&mut self, owner: u64) {
        self.stale_shapes.remove(&owner);
    }

    /// Takes a shown footprint out until its object stands where the original
    /// registers it.
    #[cfg(native_stubs)]
    pub(super) fn wait_for_place(&mut self, owner: u64) {
        self.set_footprint_registration(owner, false);
        self.waiting.insert(owner);
    }

    #[cfg(native_stubs)]
    pub(super) fn waits_for_place(&self, owner: u64) -> bool {
        self.waiting.contains(&owner)
    }

    pub(super) fn is_stair(
        &self,
        owner: u64,
        lot: Option<u64>,
        locate: impl FnOnce() -> Option<u64>,
    ) -> bool {
        owner != 0
            && lot
                .or_else(locate)
                .is_some_and(|lot| self.modular_stair(lot, owner).is_some())
    }

    /// Write or remove the record of a modular flight. Its passages follow
    /// separately.
    pub(crate) fn edit_stair(
        &mut self,
        lot: u64,
        stair: oh_formats::lot::ModularStairPlacement,
        present: bool,
    ) {
        if present {
            self.stairs.insert((lot, stair.owner), stair);
        } else {
            self.stairs.remove(&(lot, stair.owner));
        }
    }

    /// The content of a lot was replaced: read its stairs again, and let its
    /// ground be drawn again when it next comes into focus.
    #[cfg(native_stubs)]
    pub(crate) fn renew_building(&mut self, package: &Package, lot: u64) {
        self.grounds.take(&lot);
        self.stairs.retain(|key, _| key.0 != lot);
        self.stairs
            .extend(stairs::read_lots(package, |id| id == lot));
    }

    /// Name a refusal that leaves the session running, once for each owner.
    pub(crate) fn refuse_once(&mut self, call: &'static str, owner: u64, reason: &str) {
        if self.refused.insert((call, owner)) {
            eprintln!("{call}: {reason}, object {owner:016X}");
        }
    }

    #[cfg(test)]
    pub(crate) fn refused(&self) -> &HashSet<(&'static str, u64)> {
        &self.refused
    }

    #[cfg(test)]
    pub(crate) fn portal_count(&self, lot: u64) -> usize {
        self.portals.get(&lot).map_or(0, Vec::len)
    }

    /// Lots and owners of all passages.
    #[cfg(test)]
    pub(crate) fn portal_owners(&self) -> std::collections::BTreeSet<(u64, u64)> {
        let lots = self.portals.iter();
        lots.flat_map(|(&lot, list)| list.iter().map(move |p| (lot, p.owner)))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn flight_owners(&self, lot: u64) -> std::collections::BTreeSet<u64> {
        let owners = self.stairs.keys().filter(|key| key.0 == lot);
        owners.map(|key| key.1).collect()
    }

    pub(crate) fn stair_lanes(
        stair: &oh_formats::lot::ModularStairPlacement,
    ) -> Option<Vec<lot_routing::PortalCost>> {
        stairs::lanes(stair)
    }

    /// World position and facing of a flight's object; see [`stairs::object_pose`].
    pub(crate) fn stair_pose(
        stair: &oh_formats::lot::ModularStairPlacement,
        floor: f32,
        to_world: impl Fn([f32; 3]) -> [f32; 3],
    ) -> Option<([f32; 3], [f32; 3])> {
        stairs::object_pose(stair, floor, to_world)
    }

    /// Correct the pose of flights built and saved by an older OpenHood.
    pub(crate) fn settle_stairs(
        package: &Package,
        objects: &mut [oh_world::native_objects::NativeObjectState],
    ) -> usize {
        stairs::settle(package, objects)
    }

    pub(super) fn modular_stair(
        &self,
        lot: u64,
        owner: u64,
    ) -> Option<&oh_formats::lot::ModularStairPlacement> {
        self.stairs.get(&(lot, owner))
    }

    #[cfg(all(test, native_stubs))]
    pub(crate) fn add_stair(&mut self, lot: u64, stair: oh_formats::lot::ModularStairPlacement) {
        self.stairs.insert((lot, stair.owner), stair);
    }

    pub(super) fn portals_for_owner(
        &self,
        lot: u64,
        owner: u64,
    ) -> impl Iterator<Item = &lot_routing::PortalCost> {
        self.portals
            .get(&lot)
            .into_iter()
            .flatten()
            .filter(move |portal| portal.owner == owner)
    }

    /// The lot and owner of every portal that belongs to an object.
    #[cfg(native_stubs)]
    pub(crate) fn object_portals(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        const LOT_EDGE: u16 = 0x1205;
        self.portals.iter().flat_map(|(&lot, portals)| {
            let owners = portals.iter().map(|portal| portal.owner);
            owners
                .filter(|&owner| owner != 0 && owner as u16 != LOT_EDGE)
                .map(move |owner| (lot, owner))
        })
    }

    /// The portals of a lot, for [`Self::take_back_portals`].
    #[cfg(native_stubs)]
    pub(super) fn portals_on(&self, lot: u64) -> Option<Vec<lot_routing::PortalCost>> {
        self.portals.get(&lot).cloned()
    }

    #[cfg(native_stubs)]
    pub(super) fn take_back_portals(
        &mut self,
        lot: u64,
        saved: Option<Vec<lot_routing::PortalCost>>,
    ) {
        match saved {
            Some(saved) => self.portals.insert(lot, saved),
            None => self.portals.remove(&lot),
        };
    }

    /// The lots on which the owner has a passage.
    #[cfg(native_stubs)]
    pub(super) fn portal_lots(&self, owner: u64) -> Vec<u64> {
        let owned = |portals: &[lot_routing::PortalCost]| portals.iter().any(|p| p.owner == owner);
        let lots = self.portals.iter().filter(|(_, portals)| owned(portals));
        lots.map(|(&lot, _)| lot).collect()
    }

    /// World X/Z and level (raised to 0) of the lot's main entrance portal start.
    pub(crate) fn main_entrance(&self, lot: u64) -> Option<([f32; 2], i32)> {
        let placement = self.lots.iter().find(|placement| placement.id() == lot)?;
        entrance_point(
            placement.main_entrance(),
            |local| placement.local_to_world(local),
            self.portals.get(&lot).map_or(&[][..], Vec::as_slice),
        )
    }

    /// `RouteManager_AddPortal` adds a portal unless this owner already has the
    /// same lot-local endpoints in the same direction.
    pub(super) fn add_portal(&mut self, lot: u64, portal: lot_routing::PortalCost) -> bool {
        add_new_portal(self.portals.entry(lot).or_default(), portal)
    }

    pub(super) fn stair_portals_unchanged(&self, lot: u64, owner: u64) -> bool {
        self.modular_stair(lot, owner)
            .is_some_and(|stair| stairs::unchanged(stair, self.portals_for_owner(lot, owner)))
    }

    pub(super) fn update_saved_footprint_lock(
        &mut self,
        lot: u64,
        owner: u64,
        created: bool,
    ) -> bool {
        self.shape_spaces
            .get_mut(&lot)
            .is_some_and(|spaces| spaces.update_lock(owner, created))
    }

    /// `RouteManager_SetPortalLockStatus` sets the lock on a lot's routing record.
    pub(super) fn set_portal_lock(&mut self, lot: u64, locked: bool) -> bool {
        self.portal_locks
            .get_mut(&lot)
            .map(|lock| *lock = locked)
            .is_some()
    }

    pub(super) fn set_portal_cost(&mut self, lot: u64, owner: u64, cost: f32) -> bool {
        let Some(portals) = self.portals.get_mut(&lot) else {
            return false;
        };
        let mut changed = false;
        for portal in portals.iter_mut().filter(|portal| portal.owner == owner) {
            portal.cost = cost;
            changed = true;
        }
        changed
    }

    pub(super) fn remove_portal_pair(&mut self, lot: u64, pair: lot_routing::PortalCost) -> bool {
        let Some(portals) = self.portals.get_mut(&lot) else {
            return false;
        };
        let Some(index) = portals.iter().position(|p| *p == pair) else {
            return false;
        };
        portals.swap_remove(index);
        true
    }

    pub(super) fn remove_portals(&mut self, lot: u64, owner: u64) -> bool {
        let Some(portals) = self.portals.get_mut(&lot) else {
            return false;
        };
        let before = portals.len();
        let mut index = 0;
        while index < portals.len() {
            if portals[index].owner == owner {
                portals.swap_remove(index);
            } else {
                index += 1;
            }
        }
        portals.len() != before
    }

    #[cfg(test)]
    pub(crate) fn open(slot: &IndexedSaveSlot) -> Result<Self> {
        let bytes = slot.active_world_objects()?;
        let graph = oh_formats::save_objects::parse(&bytes)?;
        let saved = crate::saved_world_objects::parse(slot.active_world(), &graph)?;
        Self::open_for_objects(slot, &saved.objects)
    }

    pub(crate) fn open_for_objects(
        slot: &IndexedSaveSlot,
        objects: &[SavedWorldObject],
    ) -> Result<Self> {
        Self::open_packages(
            slot.active_world(),
            slot.installed_base()?,
            slot.active_world_name(),
            objects,
        )
    }

    /// The height of the sea, or `None` in a world without the water resource.
    pub(crate) fn saved_sea_level(saved: &Package, installed: &Package) -> Result<Option<f32>> {
        match resource(saved, installed, world_water::TYPE_ID) {
            Ok(bytes) => Ok(Some(world_water::parse(&bytes)?.sea_level)),
            Err(_) => Ok(None),
        }
    }

    /// Reads the world in `saved`, taking what it lacks from `installed`.
    pub(crate) fn open_packages(
        saved: &Package,
        installed: &Package,
        name: Option<&str>,
        objects: &[SavedWorldObject],
    ) -> Result<Self> {
        Self::open_without(saved, installed, name, objects, &HashSet::new())
    }

    /// As [`Self::open_packages`], but the lots in `removed` are not part of
    /// the world although its package still has their resources.
    pub(crate) fn open_without(
        saved: &Package,
        installed: &Package,
        name: Option<&str>,
        objects: &[SavedWorldObject],
        removed: &HashSet<u64>,
    ) -> Result<Self> {
        let load = |type_id| resource(saved, installed, type_id);
        let graph = world_routing::parse(&load(world_routing::TYPE_ID)?)?;
        let components = Components::new(&graph);
        let bounds = match find_resource(saved, installed, world_bounds::TYPE_ID)? {
            Some(bytes) => world_bounds::parse(&bytes)?,
            None => world_bounds::WorldBounds::open(graph.dimensions.map(|t| t as usize * 32)),
        };
        let heightmap = world_heightmap::WorldHeightmap::parse(&load(world_heightmap::TYPE_ID)?)?;
        let terrain = crate::route_search::height::terrain::Terrain::read_named(
            saved, installed, &heightmap, name,
        )?;
        let extents = load(WORLD_DESCRIPTION)
            .ok()
            .and_then(|bytes| world_extents(&bytes, heightmap.spacing()));
        let sea_level = Self::saved_sea_level(saved, installed)?;
        let ponds = ponds(saved, installed)?;
        let roads = match load(world_roads::TYPE_ID) {
            Ok(bytes) => Some(crate::road_network::Roads::new(world_roads::parse(&bytes)?)),
            Err(_) => None,
        };
        ensure!(
            graph.dimensions.map(|tiles| tiles as usize * 32) == bounds.dimensions()
                && heightmap.dimensions() == bounds.dimensions().map(|size| size + 1)
                && heightmap.spacing() == 1.0,
            "unsupported alignment of saved world routing resources"
        );
        let mut lot_ids: HashSet<_> = saved
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == types::LDES)
            .map(|entry| entry.tgi.instance)
            .filter(|id| !removed.contains(id))
            .collect();
        let mut lots = Vec::with_capacity(lot_ids.len());
        let mut portals = HashMap::with_capacity(lot_ids.len());
        let mut shape_spaces = HashMap::with_capacity(lot_ids.len());
        for entry in saved.entries().iter().filter(|entry| {
            entry.tgi.type_id == types::LOT_LOCATION && !removed.contains(&entry.tgi.instance)
        }) {
            let bytes = saved.read(entry)?;
            let routing = lot_routing::parse(&bytes)
                .with_context(|| format!("read saved lot routing {}", entry.tgi))?;
            let lot = routing.placement();
            ensure!(
                lot.id() == entry.tgi.instance && lot_ids.remove(&lot.id()),
                "unexpected or duplicate routing lot {}",
                entry.tgi
            );
            lots.push(lot);
            match LotShapeSpaces::read(&routing) {
                Ok(spaces) => {
                    shape_spaces.insert(lot.id(), spaces);
                }
                Err(error) => eprintln!(
                    "Saved lot {} routing shapes unavailable: {error:#}",
                    entry.tgi
                ),
            }
            portals.insert(
                lot.id(),
                routing
                    .portal_costs()
                    .with_context(|| format!("read saved portals {}", entry.tgi))?,
            );
        }
        let (blockers, world_shapes, footings) = world_blockers::read(
            saved,
            &lots,
            &shape_spaces,
            &objects
                .iter()
                .filter_map(world_blockers::Placed::new)
                .collect::<Vec<_>>(),
            extents.context("missing world footprint extents")?,
            bounds.dimensions(),
        )?;
        let portal_locks = lots.iter().map(|lot| (lot.id(), false)).collect();
        ensure!(
            lot_ids.is_empty(),
            "saved lots are missing routing locations"
        );
        Ok(Self {
            dirty_lots: Default::default(),
            built_lots: Default::default(),
            grid: Default::default(),
            stairs: stairs::read(saved),
            rails: rails::Rails::load(saved, installed, &terrain),
            graph,
            components,
            bounds,
            heightmap,
            terrain,
            extents,
            sea_level,
            ponds,
            roads,
            lots,
            portals,
            portal_locks,
            shape_spaces,
            stale_shapes: Tracked::default(),
            misplaced: Tracked::default(),
            settled: Tracked::default(),
            grounds: Tracked::default(),
            footings,
            removed_owners: Tracked::default(),
            refused: HashSet::new(),
            #[cfg(native_stubs)]
            doors: Default::default(),
            #[cfg(native_stubs)]
            scripted: Default::default(),
            waiting: HashSet::new(),
            outlines: Tracked::default(),
            base_outlines: HashMap::new(),
            blockers,
            world_shapes,
            #[cfg(native_stubs)]
            portal_fills: crate::saved_native_reader::PortalFills::new(
                objects,
                crate::resources::installed_product_flags() & 0x200 != 0,
            ),
        })
    }
}

/// The installed world's description stream, `90624C1B:00000000:1`.
pub(crate) const WORLD_DESCRIPTION: u32 = 0x9062_4c1b;

/// Reads world bounds and derives their far edges. After
/// a `u16` version (and a skipped `u32` for versions 2–12) come the origin X
/// and Z (`f32`) and the size in X and Z (`u32`). The far edges add the size
/// times the terrain's integer sample step to the origin in x87 precision.
/// OpenHood takes that step from the heightmap, which TS3W worlds keep at 1.
pub(crate) fn world_extents(bytes: &[u8], spacing: f32) -> Option<[f32; 4]> {
    let version = u16::from_le_bytes(*bytes.first_chunk()?);
    let start = if version.wrapping_sub(2) <= 10 { 6 } else { 2 };
    let word =
        |offset: usize| -> Option<[u8; 4]> { bytes.get(start + offset..)?.first_chunk().copied() };
    let [min_x, min_z] = [0, 4].map(|offset| word(offset).map(f32::from_le_bytes));
    let [width, depth] = [8, 12].map(|offset| word(offset).map(u32::from_le_bytes));
    let (min_x, min_z, width, depth) = (min_x?, min_z?, width?, depth?);
    if spacing != 1.0 {
        return None;
    }
    let edge = |origin: f32, size: u32| (f64::from(size) + f64::from(origin)) as f32;
    Some([min_x, min_z, edge(min_x, width), edge(min_z, depth)])
}

/// Every pond resource of the world, by instance.
fn ponds(saved: &Package, installed: &Package) -> Result<Vec<world_pond::WorldPond>> {
    let mut ponds = std::collections::BTreeMap::new();
    for package in [installed, saved] {
        for entry in package
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == world_pond::TYPE_ID && entry.tgi.group == 0)
        {
            let bytes = package
                .read(entry)
                .with_context(|| format!("read {}", entry.tgi))?;
            let pond = world_pond::parse(&bytes).with_context(|| format!("parse {}", entry.tgi))?;
            ponds.insert(entry.tgi.instance, pond);
        }
    }
    Ok(ponds.into_values().collect())
}

fn world_key(type_id: u32) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance: 1,
    }
}

fn resource<'a>(saved: &'a Package, installed: &'a Package, type_id: u32) -> Result<Cow<'a, [u8]>> {
    find_resource(saved, installed, type_id)?
        .with_context(|| format!("missing routing resource {}", world_key(type_id)))
}

fn find_resource<'a>(
    saved: &'a Package,
    installed: &'a Package,
    type_id: u32,
) -> Result<Option<Cow<'a, [u8]>>> {
    let key = world_key(type_id);
    for package in [saved, installed] {
        let mut entries = package.entries().iter().filter(|entry| entry.tgi == key);
        if let Some(entry) = entries.next() {
            ensure!(entries.next().is_none(), "duplicate routing resource {key}");
            let bytes = package.read(entry).with_context(|| format!("read {key}"))?;
            return Ok(Some(bytes));
        }
    }
    Ok(None)
}

/// Each saved contour has an area of its own with the same vertices in any
/// order.
///
/// The flags do not tell which areas a saved shape has: in the P01 save a few
/// shapes lack an enabled area or have a disabled one.
fn built_from(saved: &[Vec<[f32; 2]>], areas: &[Vec<[f32; 2]>]) -> bool {
    let close = |a: &[f32; 2], b: &[f32; 2]| {
        (a[0] - b[0]).abs() <= OUTLINE_TOLERANCE && (a[1] - b[1]).abs() <= OUTLINE_TOLERANCE
    };
    let matches = |a: &[[f32; 2]], b: &[[f32; 2]]| {
        a.len() == b.len() && a.iter().all(|p| b.iter().any(|q| close(p, q)))
    };
    let mut unused: Vec<_> = areas.iter().collect();
    saved.iter().all(|contour| {
        unused
            .iter()
            .position(|outline| matches(contour, outline))
            .map(|index| unused.swap_remove(index))
            .is_some()
    })
}

/// Finds the first portal owned by `index << 16 | 0x1205`, the identifier built
/// from `(2, 0x12, index)`. Transforms its start with the lot matrix at Y 0
/// and clamps the starting level to a minimum of 0.
fn entrance_point(
    index: i32,
    to_world: impl Fn([f32; 3]) -> [f32; 3],
    portals: &[lot_routing::PortalCost],
) -> Option<([f32; 2], i32)> {
    let owner = u64::from(u32::try_from(index).ok()?) << 16 | 0x1205;
    let start = portals.iter().find(|portal| portal.owner == owner)?.start;
    let [x, _, z] = to_world([start.x, 0.0, start.z]);
    Some(([x, z], start.level.max(0)))
}

fn add_new_portal(
    portals: &mut Vec<lot_routing::PortalCost>,
    portal: lot_routing::PortalCost,
) -> bool {
    let exists = portals.iter().any(|saved| {
        saved.owner == portal.owner
            && stairs::close(portal.start, saved.start)
            && stairs::close(portal.end, saved.end)
    });
    if !exists {
        portals.push(portal);
    }
    !exists
}

#[cfg(test)]
mod tests {
    use super::built_from;

    #[test]
    fn matches_outlines_by_vertex_sets_within_tolerance() {
        let square = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let rotated = vec![[1.004, 1.0], [0.0, 0.996], [0.0, 0.0], [1.0, 0.0]];
        let other = vec![[5.0, 5.0], [6.0, 5.0], [6.0, 6.0]];
        assert!(built_from(
            &[square.clone(), other.clone()],
            &[other.clone(), rotated]
        ));
        assert!(built_from(
            std::slice::from_ref(&square),
            &[square.clone(), other.clone()]
        ));
        assert!(!built_from(
            &[square.clone(), other.clone()],
            std::slice::from_ref(&square)
        ));
        assert!(!built_from(
            &[square.clone(), square.clone()],
            &[square.clone(), other]
        ));
        let shifted = vec![[0.05, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        assert!(!built_from(&[square], &[shifted]));
        assert!(built_from(&[], &[]));
    }
}
