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

    /// The shapes in the table of this floor, once for each of their groups.
    pub(super) fn shapes_on(&self, floor: i32) -> impl Iterator<Item = &ObjectShape> {
        let entries = self.entries.iter().filter(move |&&(on, _)| on == floor);
        entries.filter_map(|(_, entry)| self.geometry.shape(entry.geometry_id))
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
}

impl FirstShape {
    /// Base traversal cost of an object that is not a Sim.
    const COST: f32 = 10.0;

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
        let shape = ObjectShape {
            index: 1,
            lot,
            owner,
            clearance: 0.0,
            flags: 3 << 26
                | u32::from(padded) << 25
                | u32::from(on as u8) << 16
                | u32::from(self.selector as u8) << 8,
            level_offset: self.level_offset,
            options: self.options,
            groups: groups.into(),
        };
        (Geometry::object(shape, Self::COST, references), entries)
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
                    owner_kind: ShapeOwner::Object,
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
        if !self.world_shapes.contains_key(&owner) && !self.misplaced.contains_key(&owner) {
            self.stale_shapes.remove(&owner);
            return;
        }
        self.mark_shapes_stale(owner);
        self.world_shapes.remove(&owner);
        self.stale_shapes.remove(&owner);
        self.blockers.withdraw(owner);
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
}
