//! Shapes that stand on another lot or level than the one they were saved on.

use std::collections::HashMap;

use oh_formats::lot_routing::{Geometry, LevelGeometryRef, ObjectShape, ShapeGroup};

use super::{world_blockers::OwnerShapes, LotShapeSpaces, Outline, SavedWorldRouting};
use crate::route_search::planner::world_blockers::ShapeOwner;

/// The size and ground level of a lot, which decide what of its shapes the
/// world sees.
#[derive(Clone, Copy, Debug)]
pub(super) struct Footing {
    pub(super) dimensions: [u32; 2],
    /// The level whose shapes reach out of the lot.
    pub(super) base: i32,
}

/// An owner's object shapes where the owner stands now: the only one of a
/// carried owner, or one for each floor of a created one. They need nothing
/// from the lot that they were saved on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Settled {
    pub(crate) lot: u64,
    pub(crate) level: i32,
    /// The shapes and the references to them.
    pub(crate) geometry: Geometry,
    /// The entries of the shapes in the tables of the lot's floors.
    pub(crate) entries: Vec<(i32, LevelGeometryRef)>,
}

#[cfg(test)]
impl Settled {
    /// The first shape.
    #[cfg(test)]
    pub(crate) fn shape(&self) -> Option<&ObjectShape> {
        self.geometry.shape(1)
    }

    /// The contour of a Sim, given in the frame of the lot.
    #[cfg(native_stubs)]
    pub(crate) fn around_sim(
        owner: u64,
        (lot, level): (u64, i32),
        outline: Outline,
        high: bool,
    ) -> Self {
        let (geometry, entries) = FirstShape::around_sim(outline, 0, high).build(owner, lot, level);
        Self {
            lot,
            level,
            geometry,
            entries: entries.into_iter().map(|entry| (level, entry)).collect(),
        }
    }

    /// The shapes in the table of this floor, once for each of their groups.
    pub(super) fn shapes_on(&self, floor: i32) -> impl Iterator<Item = &ObjectShape> {
        let entries = self.entries.iter().filter(move |&&(on, _)| on == floor);
        entries.filter_map(|(_, entry)| self.geometry.shape(entry.geometry_id))
    }
}

/// The record type of a contour that counts for one object alone.
const PRIVATE_KIND: u32 = 11;

/// What the original registers the private contour of an object under. The
/// saved ones have the same key.
#[cfg(native_stubs)]
pub(crate) fn private_key(guid: u64) -> u64 {
    guid << 16 | 0x1905
}

#[cfg(native_stubs)]
impl Settled {
    /// The contour in the frame of the lot that counts for `guid` alone.
    pub(crate) fn private(
        guid: u64,
        (lot, level): (u64, i32),
        outline: Outline,
        cost: f32,
    ) -> Self {
        let shape = ObjectShape {
            index: 1,
            lot,
            owner: private_key(guid),
            clearance: 0.0,
            flags: 1 << 26 | u32::from(level as u8) << 16 | 0x19 << 8 | 1,
            level_offset: 0,
            options: 0,
            groups: vec![ShapeGroup::new(outline)].into(),
        };
        let entry = LevelGeometryRef {
            geometry_id: 1,
            metadata: 0x200,
        };
        Self {
            lot,
            level,
            geometry: Geometry::private(shape, cost, guid),
            entries: vec![(level, entry)],
        }
    }
}

/// Contour distance of the reference that every ordinary object shape has.
pub(crate) const REFERENCE_PADDING: f32 = 0.123;

/// What the original reads from an object and its footprint to build the
/// shape for one floor. The saved shapes of ordinary objects, which the same
/// code of the game built, have these values and no others.
pub(crate) struct FirstShape {
    /// World XZ outlines of the enabled routing areas: those without flag
    /// `0x8`, those with it, and once more those of slots without it.
    pub(crate) outlines: [Outline; 3],
    pub(crate) level_offset: i8,
    pub(crate) selector: i8,
    pub(crate) options: u8,
    pub(crate) owner_kind: ShapeOwner,
}

impl FirstShape {
    /// What the original builds for the contour that a script puts around a
    /// Sim, given in world XZ. A `high` one is an area without flag `0x8`, as
    /// around standing Sims. The scripts ask for the other on furniture.
    #[cfg(native_stubs)]
    pub(crate) fn around_sim(outline: Outline, level_offset: i8, high: bool) -> Self {
        let mut outlines = <[Outline; 3]>::default();
        outlines[usize::from(!high)] = outline;
        Self {
            outlines,
            level_offset,
            selector: 20,
            options: 6,
            owner_kind: ShapeOwner::Sim,
        }
    }

    fn build(self, owner: u64, lot: u64, on: i32) -> (Geometry, Vec<LevelGeometryRef>) {
        // A shape with areas of the second group has no reference to it.
        let references: &[f32] = if self.outlines[1].is_empty() {
            &[REFERENCE_PADDING]
        } else {
            &[]
        };
        let padded = !references.is_empty();
        let groups = self.outlines.map(ShapeGroup::new);
        let mut entries = Vec::new();
        for (id, kind) in [(1, 0), (2, 0x400)].into_iter().take(1 + references.len()) {
            for (part, group) in (0..).zip(&groups) {
                let filled = if group.contours.is_empty() { 0 } else { 0x200 };
                entries.push(LevelGeometryRef {
                    geometry_id: id,
                    metadata: part | kind | filled,
                });
            }
        }
        // The base traversal cost, and the class of the cells below.
        let (cost, class) = match self.owner_kind {
            ShapeOwner::Sim => (5_000.0, 1),
            _ => (10.0, 0),
        };
        let shape = ObjectShape {
            index: 1,
            lot,
            owner,
            clearance: 0.0,
            flags: 3 << 26
                | u32::from(padded) << 25
                | u32::from(on as u8) << 16
                | u32::from(self.selector as u8) << 8
                | class,
            level_offset: self.level_offset,
            options: self.options,
            groups: groups.into(),
        };
        (Geometry::object(shape, cost, references), entries)
    }
}

impl LotShapeSpaces {
    /// Takes the owner's shape from this lot to `level` of the lot `id`,
    /// which has the spaces `target`, with `outline` in that lot's frame.
    ///
    /// The original builds the same shape, references and entries for a
    /// footprint on every lot; only the lot, level and outline differ.
    pub(super) fn settle(
        &self,
        index: u32,
        (id, level): (u64, i32),
        target: &Self,
        outline: Outline,
    ) -> Result<Settled, &'static str> {
        let (mut geometry, ids) = self.geometry.extract(index).ok_or("references")?;
        let shape = geometry.shapes_mut().first_mut().ok_or("references")?;
        let owner = shape.owner;
        // An outline replaces the first group only.
        if shape.groups.iter().skip(1).any(|g| !g.contours.is_empty()) {
            return Err("several_groups");
        }
        *shape.groups.first_mut().ok_or("uncached")? = ShapeGroup::new(outline);
        shape.lot = id;
        // The third byte of the flags is the level the shape is on.
        let on = level.wrapping_add(i32::from(shape.level_offset)) as u8;
        shape.flags = (shape.flags & 0xff00_ffff) | (u32::from(on) << 16);

        let shift = self
            .saved_level(owner)
            .and_then(|saved| level.checked_sub(saved))
            .ok_or("several_levels")?;
        let mut entries = Vec::new();
        for space in &self.levels {
            for entry in &space.entries {
                let found = self.geometry.owner(entry.geometry_id);
                if found != Some(owner) && found != Some(!owner) {
                    continue;
                }
                // Saves often keep the reference twice: the shape lists one
                // record, and the floor names an equal one.
                let record = self.geometry.record(entry.geometry_id);
                let at = ids
                    .iter()
                    .position(|&known| self.geometry.record(known) == record);
                let floor = space.floor.checked_add(shift);
                let floor = floor
                    .filter(|&floor| target.levels.iter().any(|other| other.floor == floor))
                    .ok_or("other_level")?;
                entries.push((
                    floor,
                    LevelGeometryRef {
                        geometry_id: at.ok_or("unlisted_reference")? as u32 + 1,
                        metadata: entry.metadata,
                    },
                ));
            }
        }
        Ok(Settled {
            lot: id,
            level,
            geometry,
            entries,
        })
    }
}

impl SavedWorldRouting {
    /// The saved object shapes with the frame of their lot.
    #[cfg(all(native_stubs, test))]
    pub(crate) fn saved_shapes(
        &self,
    ) -> impl Iterator<Item = (&oh_formats::lot_routing::LotPlacement, &ObjectShape)> {
        self.shape_spaces.iter().flat_map(move |(&lot, spaces)| {
            let shapes = spaces.geometry.object_shapes();
            shapes.filter_map(move |shape| Some((self.placement(lot)?, shape)))
        })
    }

    /// Gives the lot routing data for `floor`, without shapes.
    #[cfg(all(native_stubs, test))]
    pub(crate) fn add_floor(&mut self, lot: u64, floor: i32) {
        let levels = &mut self.shape_spaces.get_mut(&lot).unwrap().levels;
        levels.push(super::shape_spaces::ShapeSpace {
            floor,
            entries: Vec::new(),
            candidates: Vec::new(),
        });
    }

    /// Shapes registered on another lot or level than their saved ones.
    pub(crate) fn settled(&self) -> &HashMap<u64, Settled> {
        &self.settled
    }

    /// Registers the shapes of a created object where the object stands. Such
    /// an owner has no saved shape, so every change builds its shapes anew.
    /// A saved object gets its shapes the same way while its flags ask for
    /// others than the saved ones.
    ///
    /// A floor without routing data gets no shape, as the original gives each
    /// its own; the result tells whether every shape has its floor. After an
    /// error the caller suspends the shape.
    #[track_caller]
    pub(crate) fn register_created(
        &mut self,
        owner: u64,
        (lot, level): (u64, i32),
        mut shapes: Vec<FirstShape>,
    ) -> Result<bool, &'static str> {
        let to = *self.placement(lot).ok_or("other_lot")?;
        let target = self.shape_spaces.get(&lot).ok_or("other_lot")?;
        let outlines = shapes.iter_mut().flat_map(|first| &mut first.outlines);
        for point in outlines.flatten().flatten() {
            let [x, _, z] = to.world_to_local([point[0], 0.0, point[1]]);
            *point = [x, z];
            if !(x.is_finite() && z.is_finite()) {
                return Err("non_finite");
            }
        }
        let mut geometry = Geometry::default();
        let mut entries = Vec::new();
        let base = self.footings.get(&lot).map(|footing| footing.base);
        let mut complete = true;
        let closed = shapes.is_empty();
        let owner_kind = shapes
            .first()
            .map_or(ShapeOwner::Object, |first| first.owner_kind);
        for first in shapes {
            let floor = level.wrapping_add(i32::from(first.level_offset));
            if !target.levels.iter().any(|space| space.floor == floor) {
                // The shape on the base level is in the world as well.
                if base.map_or(true, |base| base == floor) {
                    return Err("other_level");
                }
                complete = false;
                continue;
            }
            let (shape, own) = first.build(owner, lot, floor);
            let by = geometry.append(&shape);
            entries.extend(own.into_iter().map(|mut entry| {
                entry.geometry_id += by;
                (floor, entry)
            }));
        }
        if entries.is_empty() && !closed {
            return Err("other_level");
        }
        let settled = Settled {
            lot,
            level,
            geometry,
            entries,
        };
        if self.settled.get(&owner) == Some(&settled) && !self.stale_shapes.contains(&owner) {
            return Ok(complete);
        }
        self.mark_shapes_stale(owner);
        self.settled.insert(owner, settled);
        // The world reads the kind of the owner here and the shapes above.
        // The saved shapes of a saved object may come back.
        let saved = self.world_shapes.get(&owner);
        if saved.map_or(true, |saved| saved.indices.is_empty()) {
            self.world_shapes.insert(
                owner,
                OwnerShapes {
                    lot,
                    owner_kind,
                    indices: Vec::new(),
                    level,
                },
            );
        }
        if !self.refresh_world_owner(owner) {
            return Err("refresh");
        }
        self.stale_shapes.remove(&owner);
        Ok(complete)
    }

    /// Takes out what [`Self::register_created`] or [`Self::suspend_created`]
    /// left of the owner.
    #[track_caller]
    #[cfg(native_stubs)]
    pub(crate) fn withdraw_created(&mut self, owner: u64) {
        if !self.world_shapes.contains_key(&owner)
            && !self.misplaced.contains_key(&owner)
            && self.blockers.exterior_info(owner).is_none()
        {
            self.stale_shapes.remove(&owner);
            return;
        }
        self.mark_shapes_stale(owner);
        self.world_shapes.remove(&owner);
        self.stale_shapes.remove(&owner);
        self.blockers.withdraw(owner);
    }

    /// Takes every shape of the Sim out. From here on only its contour of
    /// the running scripts counts, not the one it was saved with.
    #[track_caller]
    #[cfg(native_stubs)]
    pub(crate) fn clear_sim_contour(&mut self, owner: u64) -> Result<(), &'static str> {
        // A walking Sim has none, and keeps the tables of its lot as they are.
        if self.scripted.contains(&owner) && self.owner_removed(owner) {
            return Ok(());
        }
        if !self.remove_owner_shapes(owner) {
            return Err("transition");
        }
        self.scripted.insert(owner);
        Ok(())
    }

    /// The scripts have set or removed the contour around this Sim.
    #[cfg(native_stubs)]
    pub(crate) fn has_scripted_contour(&self, owner: u64) -> bool {
        self.scripted.contains(&owner)
    }

    /// Registers the contour around a Sim, in world XZ, where the Sim stands,
    /// in place of every other shape of that Sim. After an error the Sim has
    /// no shape. The result tells whether the lot has the floor of the contour.
    /// Without it there is no shape and no cell that it could make dear.
    #[track_caller]
    #[cfg(native_stubs)]
    pub(crate) fn register_sim_contour(
        &mut self,
        owner: u64,
        place: (u64, i32),
        level_offset: i8,
        contour: Vec<[f32; 2]>,
        high: bool,
    ) -> Result<bool, &'static str> {
        self.clear_sim_contour(owner)?;
        self.removed_owners.remove(&owner);
        let first = FirstShape::around_sim(vec![contour], level_offset, high);
        let registered = self.register_created(owner, place, vec![first]);
        if registered.is_err() {
            self.remove_owner_shapes(owner);
        }
        match registered {
            Err("other_level") => Ok(false),
            registered => registered,
        }
    }

    /// Registers the contour around a Sim outside every lot.
    #[track_caller]
    #[cfg(native_stubs)]
    pub(crate) fn register_sim_contour_in_world(
        &mut self,
        owner: u64,
        contour: Vec<[f32; 2]>,
        high: bool,
    ) -> Result<(), &'static str> {
        self.clear_sim_contour(owner)?;
        self.removed_owners.remove(&owner);
        // The world takes the first group of a shape only.
        let contours = if high { vec![contour] } else { Vec::new() };
        if !self.register_exterior(owner, true, 20, contours) {
            self.remove_owner_shapes(owner);
            return Err("exterior_register");
        }
        Ok(())
    }

    /// Registers the contour, in world XZ, that counts for `guid` alone. It
    /// stands beside the footprint of that object, under a key of its own.
    /// `lot` is `None` outside every lot.
    #[track_caller]
    #[cfg(native_stubs)]
    pub(crate) fn register_private(
        &mut self,
        guid: u64,
        lot: Option<(u64, i32)>,
        mut contour: Vec<[f32; 2]>,
        cost: f32,
    ) -> Result<bool, &'static str> {
        self.remove_private(guid);
        let key = private_key(guid);
        let Some((lot, level)) = lot else {
            self.removed_owners.remove(&key);
            if !self.register_private_exterior(key, guid, contour) {
                self.remove_private(guid);
                return Err("exterior_register");
            }
            return Ok(true);
        };
        let to = self.placement(lot).ok_or("other_lot")?;
        for point in &mut contour {
            let [x, _, z] = to.world_to_local([point[0], 0.0, point[1]]);
            *point = [x, z];
            if !(x.is_finite() && z.is_finite()) {
                return Err("non_finite");
            }
        }
        let target = self.shape_spaces.get(&lot).ok_or("other_lot")?;
        if !target.levels.iter().any(|space| space.floor == level) {
            return Ok(false);
        }
        self.removed_owners.remove(&key);
        self.mark_shapes_stale(key);
        let settled = Settled::private(guid, (lot, level), vec![contour], cost);
        self.settled.insert(key, settled);
        self.stale_shapes.remove(&key);
        Ok(true)
    }

    /// Takes out the contour that counts for `guid` alone, also a saved one.
    #[track_caller]
    #[cfg(native_stubs)]
    pub(crate) fn remove_private(&mut self, guid: u64) {
        let key = private_key(guid);
        if !self.owner_removed(key) || self.waits_for_place(key) {
            self.remove_owner_shapes(key);
        }
    }

    /// The owner is gone for good, and with it what the scripts set there.
    #[track_caller]
    #[cfg(native_stubs)]
    pub(crate) fn forget_contours(&mut self, guid: u64) {
        self.scripted.remove(&guid);
        let key = private_key(guid);
        // Nobody else meets a saved private contour, so that one may stay.
        if self.settled.contains_key(&key) || self.blockers.exterior_info(key).is_some() {
            self.remove_private(guid);
        }
    }

    /// Whether the owner's shapes close no cell, so that the connections of
    /// its lot and the world grid stay as they were built.
    pub(super) fn closes_nothing(&self, owner: u64) -> bool {
        let sim = self
            .world_shapes
            .get(&owner)
            .is_some_and(|source| source.owner_kind == ShapeOwner::Sim);
        let first = self.settled.get(&owner);
        let first = first.and_then(|settled| settled.geometry.record(1));
        sim || first.is_some_and(|record| record.kind == PRIVATE_KIND)
    }

    /// The owner has portals or a stair, and this is not where they are.
    #[cfg(native_stubs)]
    pub(crate) fn leaves_transition(&self, owner: u64, lot: u64, level: i32) -> bool {
        self.has_transition(owner) && !self.saved_at(owner, lot, level)
    }

    #[cfg(native_stubs)]
    pub(crate) fn saved_at(&self, owner: u64, lot: u64, level: i32) -> bool {
        self.shape_spaces.get(&lot).is_some_and(|spaces| {
            !spaces.owned(owner).is_empty() && !spaces.contradicts_placement_level(owner, level)
        })
    }

    /// The registered shape of the owner is on this level of the lot.
    #[cfg(native_stubs)]
    pub(crate) fn registered_at(&self, owner: u64, lot: u64, level: i32) -> bool {
        match self.settled.get(&owner) {
            Some(settled) => (settled.lot, settled.level) == (lot, level),
            None => self.saved_at(owner, lot, level),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::planner::world_blockers::tests::placement_data;
    #[cfg(native_stubs)]
    use oh_formats::lot_routing::GeometryData;

    /// The fixture's lot, whose floor names a second record of the shape's
    /// reference, with `padding`, that the shape itself does not list.
    fn spaces_with_a_repeated_reference(padding: f32) -> anyhow::Result<LotShapeSpaces> {
        const GEOMETRY: usize = 16 + 223 + 8 + 60;
        let mut data = placement_data(0x80);
        let size = &mut data[16 + 223 + 4..][..4];
        let length = u32::from_le_bytes((&*size).try_into()?);
        let mut record: Vec<_> = [3_u32, 1, 1, padding.to_bits()]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        record.extend(0x80_u64.to_le_bytes());
        record.push(0);
        size.copy_from_slice(&(length + record.len() as u32).to_le_bytes());
        data[GEOMETRY + 4..][..4].copy_from_slice(&3_u32.to_le_bytes());
        let end = GEOMETRY + length as usize;
        data.splice(end..end, record);
        let mut spaces = LotShapeSpaces::read(&oh_formats::lot_routing::parse(&data)?)?;
        spaces.levels[0].entries.push(LevelGeometryRef {
            geometry_id: 3,
            metadata: 1025,
        });
        Ok(spaces)
    }

    #[test]
    fn a_floor_may_name_a_second_copy_of_the_listed_reference() -> anyhow::Result<()> {
        let outline = vec![vec![[0.5, 0.5], [1.5, 0.5], [1.5, 1.5]]];
        let settle = |spaces: &LotShapeSpaces| spaces.settle(1, (9, 0), spaces, outline.clone());

        let settled = settle(&spaces_with_a_repeated_reference(0.25)?);
        let settled = settled.map_err(anyhow::Error::msg)?;
        assert_eq!(settled.geometry.proxies(1), Some(&[2][..]));
        let entries: Vec<_> = settled
            .entries
            .iter()
            .map(|(floor, entry)| (*floor, entry.geometry_id, entry.metadata))
            .collect();
        assert_eq!(entries, [(0, 1, 0), (0, 2, 1025)]);

        // Another padding would close other cells than the listed one.
        let other = settle(&spaces_with_a_repeated_reference(0.5)?);
        assert_eq!(other.err(), Some("unlisted_reference"));
        Ok(())
    }

    #[test]
    #[cfg(native_stubs)]
    fn a_script_contour_takes_the_place_of_the_saved_shape_of_a_sim() -> anyhow::Result<()> {
        let mut routing = SavedWorldRouting::shoreline_fixture()?;
        let square = [[31., 41.], [31.5, 41.], [31.5, 41.5], [31., 41.5]];
        let registered = |routing: &SavedWorldRouting| {
            let shape = routing.settled().get(&17).and_then(Settled::shape);
            shape.map(|shape| (shape.selector(), shape.groups[0].contours.clone()))
        };
        let revisions = routing.shape_revisions();
        routing
            .register_sim_contour(17, (5, 0), 0, square.to_vec(), true)
            .map_err(anyhow::Error::msg)?;
        let (category, outline) = registered(&routing).expect("a registered contour");
        assert_eq!(category, 20);
        assert_eq!(outline, [[[1., 1.], [1.5, 1.], [1.5, 1.5], [1., 1.5]]]);
        assert!(routing.registered_at(17, 5, 0) && !routing.owner_removed(17));
        assert_ne!(routing.shape_revisions(), revisions);

        // Neither showing the Sim again nor a lost place brings the saved
        // shape back.
        routing.clear_sim_contour(17).map_err(anyhow::Error::msg)?;
        assert!(routing.owner_removed(17) && routing.has_scripted_contour(17));
        assert_eq!(registered(&routing), None);
        for (place, answer) in [((5, 7), Ok(false)), ((9, 0), Err("other_lot"))] {
            assert_eq!(
                routing.register_sim_contour(17, place, 0, square.to_vec(), true),
                answer
            );
            assert!(routing.owner_removed(17));
        }
        Ok(())
    }

    #[cfg(native_stubs)]
    const SQUARE: [[f32; 2]; 4] = [[31., 41.], [31.5, 41.], [31.5, 41.5], [31., 41.5]];

    /// The floors in whose tables the owner is.
    #[cfg(native_stubs)]
    fn floors(routing: &SavedWorldRouting, owner: u64) -> Vec<i32> {
        let settled = routing.settled().get(&owner);
        let settled = settled.filter(|_| !routing.owner_removed(owner));
        let entries = settled.iter().flat_map(|settled| &settled.entries);
        let mut floors: Vec<_> = entries.map(|(floor, _)| *floor).collect();
        floors.dedup();
        floors
    }

    #[test]
    #[cfg(native_stubs)]
    fn a_contour_is_on_the_floor_of_its_sim_plus_its_own_offset() -> anyhow::Result<()> {
        let mut routing = SavedWorldRouting::shoreline_fixture()?;
        routing.add_floor(5, 1);
        let mut place = |level, offset| {
            let placed =
                routing.register_sim_contour(18, (5, level), offset, SQUARE.to_vec(), true);
            // Such a shape closes nothing, so nothing is connected anew.
            assert!(routing.dirty_lots.is_empty());
            assert_eq!(routing.blockers.outlines_for(Some(18)).count(), 0);
            placed.map(|_| floors(&routing, 18))
        };
        assert_eq!(place(1, 0), Ok(vec![1]));
        assert_eq!(place(1, -1), Ok(vec![0]));
        assert_eq!(place(0, 1), Ok(vec![1]));
        assert_eq!(place(0, 2), Ok(vec![]), "a floor without routing data");
        Ok(())
    }

    #[test]
    #[cfg(native_stubs)]
    fn contours_move_to_another_lot_with_their_sim() -> anyhow::Result<()> {
        let mut routing = SavedWorldRouting::shoreline_fixture()?;
        routing.add_fixture_lot((9, 19), [31., 41.])?;
        let key = private_key(18);
        for (lot, corner) in [(5, [1., 1.]), (9, [0., 0.]), (5, [1., 1.])] {
            let placed = routing.register_sim_contour(18, (lot, 0), 0, SQUARE.to_vec(), true);
            assert_eq!(placed, Ok(true));
            let placed = routing.register_private(18, Some((lot, 0)), SQUARE.to_vec(), 35.0);
            assert_eq!(placed, Ok(true));
            for owner in [18, key] {
                let settled = &routing.settled()[&owner];
                let shape = settled.shape().expect("a shape");
                assert_eq!((settled.lot, shape.lot), (lot, lot));
                assert_eq!(shape.groups[0].contours[0][0], corner);
            }
        }
        // The lot is deleted under the Sim, which then stands on another one.
        routing.forget_lot(5);
        assert!(floors(&routing, 18).is_empty() && floors(&routing, key).is_empty());
        let placed = routing.register_private(18, Some((9, 0)), SQUARE.to_vec(), 35.0);
        assert_eq!(placed, Ok(true));
        assert_eq!(floors(&routing, key), [0]);
        assert!(!routing.waits_for_place(key));
        Ok(())
    }

    #[test]
    #[cfg(native_stubs)]
    fn a_contour_outside_every_lot_leaves_with_its_sim() -> anyhow::Result<()> {
        let mut routing = SavedWorldRouting::shoreline_fixture()?;
        for (high, outlines) in [(true, true), (false, false)] {
            let placed = routing.register_sim_contour_in_world(18, SQUARE.to_vec(), high);
            assert_eq!(placed, Ok(()));
            assert_eq!(routing.blockers.exterior_info(18), Some((true, 20)));
            let found = routing.blockers.outlines_for(Some(18)).count();
            assert_eq!(found > 0, outlines);
        }
        routing.withdraw_created(18);
        routing.forget_contours(18);
        assert_eq!(routing.blockers.exterior_info(18), None);
        assert!(!routing.has_scripted_contour(18));
        Ok(())
    }

    #[test]
    #[cfg(native_stubs)]
    fn a_private_contour_stands_beside_the_footprint_of_its_object() -> anyhow::Result<()> {
        let mut routing = SavedWorldRouting::shoreline_fixture()?;
        let key = private_key(17);
        let before = routing.shape_revisions();
        let place = Some((5, 0));
        let placed = routing.register_private(17, place, SQUARE.to_vec(), 200.0);
        assert_eq!(placed, Ok(true));
        assert_ne!(routing.shape_revisions(), before);
        assert_eq!(floors(&routing, key), [0]);
        let shape = routing.settled()[&key].shape().expect("a shape");
        assert_eq!(shape.groups[0].contours[0][0], [1., 1.]);
        assert!(routing.has_lot_shape(17) && !routing.settled().contains_key(&17));
        assert!(routing.dirty_lots.is_empty());

        let missing = routing.register_private(17, Some((5, 7)), SQUARE.to_vec(), 200.0);
        assert_eq!(missing, Ok(false));
        assert!(floors(&routing, key).is_empty());

        let outside = routing.register_private(17, None, SQUARE.to_vec(), 200.0);
        assert_eq!(outside, Ok(true));
        assert_eq!(routing.blockers.exterior_info(key), Some((false, 25)));
        // The grid of the world does not know who asks.
        assert_eq!(routing.blockers.outlines_for(Some(key)).count(), 0);
        routing.forget_contours(17);
        assert_eq!(routing.blockers.exterior_info(key), None);
        assert!(routing.has_owner(17) && routing.dirty_lots.is_empty());
        Ok(())
    }

    /// Rebuilds the contour of every Sim in a saved world, and every private
    /// contour.
    #[test]
    #[cfg(native_stubs)]
    #[ignore = "requires OPENHOOD_TEST_ROUTE_WORLD pointing to a world with saved routing spaces"]
    fn saved_sim_contours_are_built_as_the_original_saved_them() -> anyhow::Result<()> {
        let path = std::env::var_os("OPENHOOD_TEST_ROUTE_WORLD").expect("world package");
        let package = oh_dbpf::Package::open(std::path::PathBuf::from(path))?;
        let (mut same, mut other, mut seated, mut private) = (0, 0, 0, 0);
        let without_top = |saved: &mut Settled| {
            // Some saved shapes have the highest bit of the flags set.
            saved.geometry.shapes_mut()[0].flags &= !0x8000_0000;
        };
        for entry in package.entries() {
            if entry.tgi.type_id != oh_formats::types::LOT_LOCATION {
                continue;
            }
            let bytes = package.read(entry)?;
            let lot = oh_formats::lot_routing::parse(&bytes)?;
            let spaces = LotShapeSpaces::read(&lot)?;
            let found = |index: u32| {
                let on = |space: &super::super::shape_spaces::ShapeSpace| {
                    let entries = space.entries.iter().copied();
                    let entries = entries.filter(|entry| entry.geometry_id == index);
                    let floor = space.floor;
                    let own = entries.map(|entry| (1, entry.metadata));
                    own.map(|(geometry_id, metadata)| {
                        let entry = LevelGeometryRef {
                            geometry_id,
                            metadata,
                        };
                        (floor, entry)
                    })
                    .collect::<Vec<_>>()
                };
                spaces.levels.iter().flat_map(on).collect::<Vec<_>>()
            };
            for index in (1..).take_while(|&id| spaces.geometry.record(id).is_some()) {
                let record = spaces.geometry.record(index).unwrap();
                let (PRIVATE_KIND, GeometryData::Shape { cost, subject, .. }) =
                    (record.kind, record.data)
                else {
                    continue;
                };
                let mut shape = spaces.geometry.shape(index).unwrap().clone();
                let place = (shape.lot, (shape.flags >> 16) as i8 as i32);
                let outline = shape.groups[0].contours.clone();
                let built = Settled::private(subject, place, outline, cost);
                shape.flags &= !0x8000_0000;
                shape.index = 1;
                assert_eq!(built.shape(), Some(&shape));
                assert_eq!(record.owner, Some(private_key(subject)));
                assert_eq!(built.entries, found(index));
                private += 1;
            }
            for shape in spaces.geometry.object_shapes() {
                if shape.selector() != 20 {
                    continue;
                }
                if shape.groups[0].contours.is_empty() {
                    let place = (lot.placement().id(), (shape.flags >> 16) as i8 as i32);
                    let outline = shape.groups[1].contours.clone();
                    let mut built = Settled::around_sim(shape.owner, place, outline, false);
                    let (geometry, _) = spaces.geometry.extract(shape.index).unwrap();
                    let mut saved = Settled {
                        lot: place.0,
                        level: place.1,
                        geometry,
                        entries: found(shape.index),
                    };
                    without_top(&mut saved);
                    for settled in [&mut saved, &mut built] {
                        for group in &mut settled.geometry.shapes_mut()[0].groups {
                            if group.contours.is_empty() {
                                group.bounds = [0.0; 4];
                            }
                        }
                        settled.entries.sort_by_key(|(_, entry)| entry.metadata);
                    }
                    assert_eq!(saved, built);
                    seated += 1;
                    continue;
                }
                let place = (lot.placement().id(), (shape.flags >> 16) as i8 as i32);
                let outline = shape.groups[0].contours.clone();
                let mut built = Settled::around_sim(shape.owner, place, outline.clone(), true);
                let saved = spaces.settle(shape.index, place, &spaces, outline);
                let mut saved = saved.map_err(anyhow::Error::msg)?;
                without_top(&mut saved);
                // The bounds of an empty group and the order of the entries
                // of one shape have no meaning.
                for settled in [&mut saved, &mut built] {
                    for group in &mut settled.geometry.shapes_mut()[0].groups[1..] {
                        assert!(group.contours.is_empty());
                        group.bounds = [0.0; 4];
                    }
                    let key = |entry: &(i32, LevelGeometryRef)| {
                        (entry.0, entry.1.geometry_id, entry.1.metadata)
                    };
                    settled.entries.sort_by_key(key);
                }
                if saved == built {
                    same += 1;
                } else {
                    other += 1;
                    println!("SIM_CONTOUR saved={saved:?} built={built:?}");
                }
            }
        }
        println!("SIM_CONTOURS same={same} other={other} seated={seated} private={private}");
        assert!(same > 0 && other == 0);
        Ok(())
    }
}
