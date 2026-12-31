//! Shapes that stand on another lot or level than the one they were saved on.

use std::{collections::HashMap, sync::Arc};

use oh_formats::lot_routing::{Geometry, LevelGeometryRef, ObjectShape, Reference, ShapeGroup};

use super::{world_blockers::OwnerShapes, LotShapeSpaces, Outline, SavedWorldRouting};
use crate::route_search::planner::world_blockers::ShapeOwner;
#[cfg(native_stubs)]
use crate::route_search::planner::world_blockers::WaterLinks;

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
            groups: vec![ShapeGroup::new(outline)],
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

/// The floors that a lot can have. The original makes one of them that the
/// lot lacks as soon as a shape registers there, and drops any other shape.
const FLOORS: std::ops::RangeInclusive<i32> = -4..=12;

/// Contour distance of the reference that every ordinary object shape has.
pub(crate) const REFERENCE_PADDING: f32 = 0.123;

/// Contour distances and paths of the references that keep boats and swimmers
/// away from an object in water. These count as the object itself.
const WATER_REFERENCES: [(f32, u64); 4] = [
    (5.0, 0x804_0000_0780),
    (7.0, 0x8_0000_0780),
    (WIDEST_WATER_PADDING, 0x10_0000_0780),
    (5.0, 0x600_0000_0780),
];

/// The largest contour distance of an object in water.
pub(crate) const WIDEST_WATER_PADDING: f32 = 9.5;

/// Species and ages whose body widens a reference of their own, and the paths
/// that the reference is for.
pub(crate) const WATER_BODIES: [(u32, u64); 5] = [
    (0xe00, 0x1_0000_0780),
    (0x4620, 0x180_0000_0780),
    (0xd00, 0xc000_0780),
    (0x4500, 0x40_0000_0780),
    (0xf00, 0x2_0000_0780),
];

/// Contour distance around such a body.
const BODY_CLEARANCE: f32 = 0.25;

/// What the references to a shape in water are for, given the widths of the
/// [`WATER_BODIES`]. The flag tells whether they count as the object itself.
fn water_references(widths: [f32; 5]) -> impl Iterator<Item = (f32, u64, bool)> {
    let fixed = WATER_REFERENCES.map(|(padding, permissions)| (padding, permissions, true));
    let bodies = WATER_BODIES.iter().zip(widths);
    let bodies =
        bodies.map(|(&(_, permissions), width)| (width + BODY_CLEARANCE, permissions, false));
    fixed.into_iter().chain(bodies)
}

/// The references that a shape outside every lot has over the sea, where the
/// original builds it like one on a lot.
#[cfg(native_stubs)]
pub(crate) fn water_links(widths: Option<[f32; 5]>, padded: bool) -> WaterLinks {
    let references = widths.into_iter().flat_map(water_references);
    WaterLinks {
        references: references
            .map(|(padding, paths, _)| (padding, paths))
            .collect(),
        padded,
    }
}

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
    /// Widths of the [`WATER_BODIES`], for an object that stands in water.
    pub(crate) water: Option<[f32; 5]>,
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
            water: None,
        }
    }

    fn build(self, owner: u64, lot: u64, on: i32) -> (Geometry, Vec<LevelGeometryRef>) {
        // A shape with areas of the second group has no ordinary reference.
        let padded = self.outlines[1].is_empty();
        let ordinary = padded.then(|| Reference::open(REFERENCE_PADDING));
        let in_water = self.water.into_iter().flat_map(water_references);
        let in_water = in_water.map(|(padding, permissions, inherit)| Reference {
            padding,
            permissions,
            inherit,
        });
        let references: Vec<_> = ordinary.into_iter().chain(in_water).collect();
        let groups = self.outlines.map(ShapeGroup::new);
        let mut entries = Vec::new();
        let targets = std::iter::once(None).chain(references.iter().map(Some));
        for (id, reference) in (1..).zip(targets) {
            for (part, group) in (0..).zip(&groups) {
                let filled = if group.contours.is_empty() { 0 } else { 0x200 };
                // A reference without a class of its own for this part. One
                // that inherits has the class of the object there.
                let free = reference.is_some_and(|reference| match reference.inherit {
                    true => part == 1,
                    false => reference.permissions == u64::MAX,
                });
                entries.push(LevelGeometryRef {
                    geometry_id: id,
                    metadata: part | u32::from(free) << 10 | filled,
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
        (Geometry::object(shape, cost, &references), entries)
    }
}

impl LotShapeSpaces {
    /// Takes the owner's shape from this lot to `level` of the lot `id`, with
    /// `outline` in that lot's frame.
    ///
    /// The original builds the same shape, references and entries for a
    /// footprint on every lot; only the lot, level and outline differ.
    pub(super) fn settle(
        &self,
        index: u32,
        (id, level): (u64, i32),
        outline: Outline,
    ) -> Result<Settled, &'static str> {
        let (mut geometry, ids) = self.geometry.extract(index).ok_or("references")?;
        let shape = geometry.shape_mut(1).ok_or("references")?;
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
                    .filter(|floor| FLOORS.contains(floor))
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
    #[cfg(native_stubs)]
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
    pub(crate) fn settled(&self) -> &HashMap<u64, Arc<Settled>> {
        &self.settled
    }

    /// Registers the shapes of a created object where the object stands. Such
    /// an owner has no saved shape, so every change builds its shapes anew.
    /// A saved object gets its shapes the same way while its flags ask for
    /// others than the saved ones.
    ///
    /// After an error the caller suspends the shape.
    #[track_caller]
    pub(crate) fn register_created(
        &mut self,
        owner: u64,
        (lot, level): (u64, i32),
        mut shapes: Vec<FirstShape>,
    ) -> Result<(), &'static str> {
        let to = *self.placement(lot).ok_or("other_lot")?;
        if !self.shape_spaces.contains_key(&lot) {
            return Err("other_lot");
        }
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
        let owner_kind = shapes
            .first()
            .map_or(ShapeOwner::Object, |first| first.owner_kind);
        for first in shapes {
            let floor = level.wrapping_add(i32::from(first.level_offset));
            if !FLOORS.contains(&floor) {
                continue;
            }
            let (shape, own) = first.build(owner, lot, floor);
            let by = geometry.append(&shape);
            entries.extend(own.into_iter().map(|mut entry| {
                entry.geometry_id += by;
                (floor, entry)
            }));
        }
        let settled = Settled {
            lot,
            level,
            geometry,
            entries,
        };
        let known = self.settled.get(&owner).map(|known| &**known);
        if known == Some(&settled) && !self.stale_shapes.contains(&owner) {
            return Ok(());
        }
        self.mark_shapes_stale(owner);
        self.settled.insert(owner, settled.into());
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
        Ok(())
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
    /// in place of every other shape of that Sim. `water` has the widths of
    /// the [`WATER_BODIES`] for a Sim over the sea. After an error the Sim
    /// has no shape.
    #[track_caller]
    #[cfg(native_stubs)]
    pub(crate) fn register_sim_contour(
        &mut self,
        owner: u64,
        place: (u64, i32),
        level_offset: i8,
        contour: Vec<[f32; 2]>,
        high: bool,
        water: Option<[f32; 5]>,
    ) -> Result<(), &'static str> {
        self.clear_sim_contour(owner)?;
        self.removed_owners.remove(&owner);
        let mut first = FirstShape::around_sim(vec![contour], level_offset, high);
        first.water = water;
        let registered = self.register_created(owner, place, vec![first]);
        if registered.is_err() {
            self.remove_owner_shapes(owner);
        }
        registered
    }

    /// Registers the contour around a Sim outside every lot. `water` as for
    /// [`Self::register_sim_contour`].
    #[track_caller]
    #[cfg(native_stubs)]
    pub(crate) fn register_sim_contour_in_world(
        &mut self,
        owner: u64,
        contour: Vec<[f32; 2]>,
        high: bool,
        water: Option<[f32; 5]>,
    ) -> Result<(), &'static str> {
        self.clear_sim_contour(owner)?;
        self.removed_owners.remove(&owner);
        // The world takes the first group of a shape only.
        let contours = if high { vec![contour] } else { Vec::new() };
        let water = water_links(water, high);
        if !self.register_exterior(owner, (true, 20), contours, &water) {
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
    ) -> Result<(), &'static str> {
        self.remove_private(guid);
        let key = private_key(guid);
        let Some((lot, level)) = lot else {
            self.removed_owners.remove(&key);
            if !self.register_private_exterior(key, guid, contour) {
                self.remove_private(guid);
                return Err("exterior_register");
            }
            return Ok(());
        };
        let to = self.placement(lot).ok_or("other_lot")?;
        for point in &mut contour {
            let [x, _, z] = to.world_to_local([point[0], 0.0, point[1]]);
            *point = [x, z];
            if !(x.is_finite() && z.is_finite()) {
                return Err("non_finite");
            }
        }
        if !self.shape_spaces.contains_key(&lot) {
            return Err("other_lot");
        }
        if !FLOORS.contains(&level) {
            return Ok(());
        }
        self.removed_owners.remove(&key);
        self.mark_shapes_stale(key);
        let settled = Settled::private(guid, (lot, level), vec![contour], cost);
        self.settled.insert(key, settled.into());
        self.stale_shapes.remove(&key);
        Ok(())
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
    use oh_formats::lot_routing::GeometryData;
    use std::collections::BTreeSet;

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

    /// The references to the first shape in their order, and the entries of the
    /// shape (0) and its references (from 1) for each part.
    type Registered = (Vec<GeometryData>, BTreeSet<(usize, u32)>);

    fn registered<'a>(
        geometry: &Geometry,
        index: u32,
        entries: impl Iterator<Item = &'a LevelGeometryRef>,
    ) -> Registered {
        let ids = geometry.proxies(index).unwrap();
        let data = ids.iter().map(|&id| geometry.record(id).unwrap().data);
        let entries = entries.filter_map(|entry| {
            let id = entry.geometry_id;
            let at = ids.iter().position(|&known| known == id).map(|at| at + 1);
            let at = at.or((id == index).then_some(0))?;
            Some((at, entry.metadata))
        });
        (data.collect(), entries.collect())
    }

    /// Object 08F30055C1BB06D0 of Isla Paradiso, a lot in the sea.
    #[test]
    fn an_object_in_water_has_the_references_that_the_original_saved() {
        let first = FirstShape {
            outlines: [
                vec![vec![[0.5, 0.5], [1.5, 0.5], [1.5, 1.5]]],
                vec![],
                vec![],
            ],
            level_offset: 0,
            selector: 1,
            options: 0,
            owner_kind: ShapeOwner::Object,
            water: Some([2.041, 0.9235, 1.174, 1.5755, 1.362]),
        };
        let (geometry, entries) = first.build(9, 5, 0);
        let (references, entries) = registered(&geometry, 1, entries.iter());
        let expected = [
            (0.123, u64::MAX, false),
            (5., 0x804_0000_0780, true),
            (7., 0x8_0000_0780, true),
            (9.5, 0x10_0000_0780, true),
            (5., 0x600_0000_0780, true),
            (2.291, 0x1_0000_0780, false),
            (1.1735001, 0x180_0000_0780, false),
            (1.424, 0xc000_0780, false),
            (1.8255, 0x40_0000_0780, false),
            (1.612, 0x2_0000_0780, false),
        ];
        let expected = expected.map(|(padding, permissions, inherit)| GeometryData::Proxy {
            padding,
            permissions,
            inherit,
        });
        assert_eq!(references, expected);
        let mut parts = vec![(0, [0x200, 1, 2]), (1, [0x600, 0x401, 0x402])];
        parts.extend((2..=5).map(|at| (at, [0x200, 0x401, 2])));
        parts.extend((6..=10).map(|at| (at, [0x200, 1, 2])));
        let parts = parts
            .into_iter()
            .flat_map(|(at, parts)| parts.map(|part| (at, part)));
        assert_eq!(entries, parts.collect());
    }

    /// Every object of the world, most of them on land.
    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with Island Paradise"]
    fn the_objects_of_isla_paradiso_have_the_references_that_the_original_saved(
    ) -> anyhow::Result<()> {
        use anyhow::Context;
        use oh_dbpf::Tgi;
        use oh_formats::{lot, lot_routing, types, world_heightmap, world_water};
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        crate::resources::oh_xml_enable(Some(no_xml));
        let bodies = crate::resources::water_bodies().context("no Island Paradise")?;
        let bodies = bodies.ok().context("no species definitions")?;
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let worlds = "EP10/GameData/Shared/NonPackaged/Worlds/IslaParadiso.world";
        let package = oh_dbpf::Package::open(std::path::Path::new(&game).join(worlds))?;
        let all = |kind| {
            let entries = package.entries().iter();
            entries.filter(move |entry| entry.tgi.type_id == kind)
        };
        let load = |kind| {
            let entry = all(kind).find(|e| e.tgi.group == 0 && e.tgi.instance == 1);
            let entry = entry.with_context(|| format!("missing {kind:08X}"))?;
            package.read(entry).context("unreadable")
        };
        // A base world lacks the managed groups that a save joins these with.
        let mut objects = HashMap::new();
        for entry in all(types::LOT_OBJECTS).filter(|entry| entry.tgi.group == 0) {
            let keys = Tgi {
                type_id: types::LOT_KEYS,
                group: crate::saved_world_objects::LOT_KEYS_GROUP,
                ..entry.tgi
            };
            let keys = package.entries().iter().find(|entry| entry.tgi == keys);
            let keys = package.read(keys.context("no placement keys")?)?;
            let keys = lot::parse_key_table(&keys)?;
            let placements = package.read(entry)?;
            // An object of a group that cannot be read is unknown below.
            let read = lot::parse_placements(&placements).and_then(|placements| {
                placements.read_records(&keys, |placement| {
                    objects.insert(placement.prefix.id, placement.transform);
                })
            });
            if let Err(error) = read {
                println!("{}: {error}", entry.tgi);
            }
        }
        let heights = load(world_heightmap::TYPE_ID)?;
        let heights = world_heightmap::WorldHeightmap::parse(&heights)?;
        let terrain = crate::route_search::height::terrain::Terrain::read_named(
            &package,
            &package,
            &heights,
            Some("IslaParadiso"),
        )?;
        let sea = world_water::parse(&load(world_water::TYPE_ID)?)?.sea_level;
        let lots = all(types::LOT_LOCATION).map(|entry| entry.tgi.instance);
        let views = crate::route_search::world::SearchCache::of_lots(&package, lots);
        let mut tally = std::collections::BTreeMap::<_, Vec<u64>>::new();
        for entry in all(types::LOT_LOCATION) {
            let bytes = package.read(entry)?;
            let lot = lot_routing::parse(&bytes)?;
            let geometry = lot.geometry()?;
            let levels = lot.levels(&geometry)?;
            for shape in geometry.object_shapes() {
                let what = match objects.get(&shape.owner) {
                    None => "unknown object",
                    Some(None) => "no place",
                    Some(Some(place)) if place.parent.is_some() => "attached",
                    Some(Some(place)) => {
                        let on = i32::from((shape.flags >> 16) as i8);
                        let level = on - i32::from(shape.level_offset);
                        let [x, _, z] = place.position;
                        let below = views
                            .below_sea(&terrain, None, sea, [x, z])
                            .context("no ground")?;
                        let reaches = views.reaches_water(shape.lot, level);
                        let wet = below && reaches.context("no lot view")?;
                        let mut groups = shape.groups.iter().map(|g| g.contours.clone());
                        let first = FirstShape {
                            outlines: std::array::from_fn(|_| groups.next().unwrap()),
                            level_offset: shape.level_offset,
                            selector: shape.selector(),
                            options: shape.options,
                            owner_kind: ShapeOwner::Object,
                            water: wet.then_some(bodies),
                        };
                        let (built, entries) = first.build(shape.owner, shape.lot, on);
                        let built = registered(&built, 1, entries.iter());
                        let floors = levels.iter().flat_map(|level| &level.geometry);
                        let saved = registered(&geometry, shape.index, floors);
                        match (built == saved, wet) {
                            (true, true) => "same in water",
                            (true, false) => "same on land",
                            (false, true) => "differs in water",
                            (false, false) => "differs on land",
                        }
                    }
                };
                tally.entry(what).or_default().push(shape.owner);
            }
        }
        let found = tally.iter().map(|(&what, owners)| (what, owners.len()));
        let found: Vec<_> = found.collect();
        println!("{found:?} {:x?}", tally.get("differs in water"));
        // Those attached to another object have no place of their own there.
        let expected = [
            ("attached", 762),
            ("same in water", 54),
            ("same on land", 6660),
        ];
        assert_eq!(found, expected);
        Ok(())
    }

    #[test]
    fn a_floor_may_name_a_second_copy_of_the_listed_reference() -> anyhow::Result<()> {
        let outline = vec![vec![[0.5, 0.5], [1.5, 0.5], [1.5, 1.5]]];
        let settle = |spaces: &LotShapeSpaces| spaces.settle(1, (9, 0), outline.clone());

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
            let shape = routing
                .settled()
                .get(&17)
                .and_then(|settled| settled.shape());
            shape.map(|shape| (shape.selector(), shape.groups[0].contours.clone()))
        };
        let revisions = routing.shape_revisions();
        routing
            .register_sim_contour(17, (5, 0), 0, square.to_vec(), true, None)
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
        for (place, answer) in [((5, 13), Ok(())), ((9, 0), Err("other_lot"))] {
            assert_eq!(
                routing.register_sim_contour(17, place, 0, square.to_vec(), true, None),
                answer
            );
            assert!(floors(&routing, 17).is_empty());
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
        let mut place = |level, offset| {
            let placed =
                routing.register_sim_contour(18, (5, level), offset, SQUARE.to_vec(), true, None);
            // Such a shape closes nothing, so nothing is connected anew.
            assert!(routing.dirty_lots.is_empty());
            assert_eq!(routing.blockers.outlines_for(Some(18)).count(), 0);
            placed.map(|()| floors(&routing, 18))
        };
        assert_eq!(place(1, 0), Ok(vec![1]));
        assert_eq!(place(1, -1), Ok(vec![0]));
        assert_eq!(place(0, 1), Ok(vec![1]));
        assert_eq!(place(12, 1), Ok(vec![]), "no lot has such a floor");
        Ok(())
    }

    #[test]
    #[cfg(native_stubs)]
    fn contours_move_to_another_lot_with_their_sim() -> anyhow::Result<()> {
        let mut routing = SavedWorldRouting::shoreline_fixture()?;
        routing.add_fixture_lot((9, 19), [31., 41.])?;
        let key = private_key(18);
        for (lot, corner) in [(5, [1., 1.]), (9, [0., 0.]), (5, [1., 1.])] {
            let placed = routing.register_sim_contour(18, (lot, 0), 0, SQUARE.to_vec(), true, None);
            assert_eq!(placed, Ok(()));
            let placed = routing.register_private(18, Some((lot, 0)), SQUARE.to_vec(), 35.0);
            assert_eq!(placed, Ok(()));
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
        assert_eq!(placed, Ok(()));
        assert_eq!(floors(&routing, key), [0]);
        assert!(!routing.waits_for_place(key));
        Ok(())
    }

    #[test]
    #[cfg(native_stubs)]
    fn a_contour_outside_every_lot_leaves_with_its_sim() -> anyhow::Result<()> {
        let mut routing = SavedWorldRouting::shoreline_fixture()?;
        for (high, outlines) in [(true, true), (false, false)] {
            let placed = routing.register_sim_contour_in_world(18, SQUARE.to_vec(), high, None);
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
        assert_eq!(placed, Ok(()));
        assert_ne!(routing.shape_revisions(), before);
        assert_eq!(floors(&routing, key), [0]);
        let shape = routing.settled()[&key].shape().expect("a shape");
        assert_eq!(shape.groups[0].contours[0][0], [1., 1.]);
        assert!(routing.has_lot_shape(17) && !routing.settled().contains_key(&17));
        assert!(routing.dirty_lots.is_empty());

        let above = routing.register_private(17, Some((5, 13)), SQUARE.to_vec(), 200.0);
        assert_eq!(above, Ok(()));
        assert!(floors(&routing, key).is_empty());

        let outside = routing.register_private(17, None, SQUARE.to_vec(), 200.0);
        assert_eq!(outside, Ok(()));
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
            saved.geometry.shape_mut(1).unwrap().flags &= !0x8000_0000;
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
                        for group in &mut settled.geometry.shape_mut(1).unwrap().groups {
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
                let saved = spaces.settle(shape.index, place, outline);
                let mut saved = saved.map_err(anyhow::Error::msg)?;
                without_top(&mut saved);
                // The bounds of an empty group and the order of the entries
                // of one shape have no meaning.
                for settled in [&mut saved, &mut built] {
                    for group in &mut settled.geometry.shape_mut(1).unwrap().groups[1..] {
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
