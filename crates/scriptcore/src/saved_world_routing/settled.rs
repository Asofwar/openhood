//! Shapes that stand on another lot or level than the one they were saved on.

use std::collections::HashMap;

use oh_formats::lot_routing::{Geometry, LevelGeometryRef, ObjectShape, ShapeGroup};

use super::{LotShapeSpaces, Outline, SavedWorldRouting};

/// The size and ground level of a lot, which decide what of its shapes the
/// world sees.
#[derive(Clone, Copy, Debug)]
pub(super) struct Footing {
    pub(super) dimensions: [u32; 2],
    /// The level whose shapes reach out of the lot.
    pub(super) base: i32,
}

/// An owner's only object shape where the owner stands now. It needs nothing
/// from the lot that it was saved on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Settled {
    pub(crate) lot: u64,
    pub(crate) level: i32,
    /// The shape, record 1, and the references to it.
    pub(crate) geometry: Geometry,
    /// The shape's entries in the tables of the lot's floors.
    pub(crate) entries: Vec<(i32, LevelGeometryRef)>,
}

impl Settled {
    pub(crate) fn shape(&self) -> Option<&ObjectShape> {
        self.geometry.shape(1)
    }

    pub(super) fn on_floor(&self, floor: i32) -> bool {
        self.entries.iter().any(|&(on, _)| on == floor)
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
                let at = ids.iter().position(|&known| known == entry.geometry_id);
                let floor = space.floor.checked_add(shift);
                let floor = floor
                    .filter(|&floor| target.levels.iter().any(|other| other.floor == floor))
                    .ok_or("other_level")?;
                entries.push((
                    floor,
                    LevelGeometryRef {
                        geometry_id: at.ok_or("references")? as u32 + 1,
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
    /// Shapes registered on another lot or level than their saved ones.
    pub(crate) fn settled(&self) -> &HashMap<u64, Settled> {
        &self.settled
    }

    /// The registered shape of the owner is on this level of the lot.
    #[cfg(native_stubs)]
    pub(crate) fn registered_at(&self, owner: u64, lot: u64, level: i32) -> bool {
        match self.settled.get(&owner) {
            Some(settled) => (settled.lot, settled.level) == (lot, level),
            None => self.shape_spaces.get(&lot).is_some_and(|spaces| {
                !spaces.owned(owner).is_empty() && !spaces.contradicts_placement_level(owner, level)
            }),
        }
    }
}
