//! Shapes that stand on another lot or level than the one they were saved on.

use std::collections::HashMap;

use oh_formats::lot_routing::{Geometry, LevelGeometryRef, ShapeGroup};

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

#[cfg(test)]
impl Settled {
    pub(crate) fn shape(&self) -> Option<&oh_formats::lot_routing::ObjectShape> {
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
