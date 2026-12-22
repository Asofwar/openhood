use std::collections::{HashMap, HashSet};

use anyhow::{ensure, Result};
use oh_formats::lot_routing::{Geometry, LevelGeometryRef, LotRouting};

#[cfg(native_stubs)]
use super::SavedWorldRouting;

pub(super) struct ShapeSpace {
    pub(super) floor: i32,
    pub(super) entries: Vec<LevelGeometryRef>,
    #[cfg(test)]
    pub(super) candidates: Vec<u32>,
}

pub(super) struct LotShapeSpaces {
    pub(super) geometry: Geometry,
    pub(super) levels: Vec<ShapeSpace>,
    // A conflicting floor across the owner's registered shapes has no usable answer.
    placement_levels: HashMap<u64, Option<i32>>,
    /// Register IDs of each owner's object shapes.
    pub(super) owned: HashMap<u64, Vec<u32>>,
    // Each registered shape refers to the live lock on its owning ECS entity.
    pub(super) locks: HashMap<u32, u64>,
}

/// The records that the leaves of a floor's tree refer to.
#[cfg(test)]
fn leaf_candidates(level: &oh_formats::lot_routing::RoutingLevel<'_>) -> Vec<u32> {
    let mut candidates = Vec::new();
    for node in &level.nodes {
        if let oh_formats::lot_routing::LevelMaskNode::Leaf(leaf) = node {
            candidates.extend(
                leaf.references()
                    .map(|reference| level.geometry[reference.level_index as usize].geometry_id),
            );
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    candidates
}

impl LotShapeSpaces {
    pub(super) fn read(lot: &LotRouting<'_>) -> Result<Self> {
        let geometry = lot.geometry()?;
        let levels: Vec<_> = lot
            .levels(&geometry)?
            .into_iter()
            .map(|level| ShapeSpace {
                floor: level.floor,
                #[cfg(test)]
                candidates: leaf_candidates(&level),
                entries: level.geometry,
            })
            .collect();
        let mut floors = HashSet::with_capacity(levels.len());
        ensure!(
            levels.iter().all(|space| floors.insert(space.floor)),
            "multiple level records for the same routing space"
        );
        let shapes: HashMap<_, _> = geometry
            .object_shapes()
            .filter(|shape| shape.lot == lot.placement().id() && shape.owner != 0)
            .map(|shape| (shape.index, (shape.owner, shape.level_offset)))
            .collect();
        let placement_levels = registered_placement_levels(&levels, &shapes);
        let mut owned = HashMap::<_, Vec<_>>::new();
        for shape in geometry.object_shapes() {
            owned.entry(shape.owner).or_default().push(shape.index);
        }
        Ok(Self {
            owned,
            placement_levels,
            geometry,
            levels,
            locks: HashMap::new(),
        })
    }

    /// Register IDs of the owner's object shapes.
    pub(super) fn owned(&self, owner: u64) -> &[u32] {
        self.owned.get(&owner).map_or(&[], Vec::as_slice)
    }

    pub(super) fn contradicts_placement_level(&self, owner: u64, level: i32) -> bool {
        self.placement_levels
            .get(&owner)
            .is_some_and(|&registered| registered != Some(level))
    }

    /// The level the owner's saved shapes were registered on.
    pub(super) fn saved_level(&self, owner: u64) -> Option<i32> {
        self.placement_levels.get(&owner).copied().flatten()
    }

    fn first_owner_shape(&self, owner: u64) -> Option<u32> {
        for space in &self.levels {
            let mut found = None;
            for entry in &space.entries {
                let id = entry.geometry_id;
                if self.geometry.owner(id)? == owner {
                    // The native hash table's tie order only matters for distinct shapes.
                    if found.is_some_and(|previous| previous != id) {
                        return None;
                    }
                    found = Some(id);
                }
            }
            if found.is_some() {
                return found;
            }
        }
        None
    }

    pub(super) fn update_lock(&mut self, owner: u64, created: bool) -> bool {
        let Some(index) = self.first_owner_shape(owner) else {
            return false;
        };
        if !self
            .geometry
            .record(index)
            .is_some_and(|shape| shape.kind == 4)
        {
            return false;
        }
        if created {
            self.locks.insert(index, owner);
        }
        self.locks.get(&index) == Some(&owner)
    }
}

/// The polygon of a generated area and whether it is the step of a stair.
#[cfg(native_stubs)]
pub(crate) type GeneratedArea<'a> = (&'a [[f32; 2]], bool);

#[cfg(native_stubs)]
impl SavedWorldRouting {
    /// The enabled routing areas that the game generated for `owner`, in lot
    /// coordinates on `floor`.
    ///
    /// Such areas are in no package; the saved shapes keep their polygons.
    /// The first group holds the areas without flag `0x8`, the second, the
    /// steps of a stair, those with it. `None` when the shapes are not the
    /// ones that the saved placement `words` describe.
    pub(crate) fn generated_areas(
        &self,
        lot: u64,
        owner: u64,
        floor: i32,
        words: &[u32],
    ) -> Option<Vec<GeneratedArea<'_>>> {
        if self.stale_shapes.contains(&owner)
            || self.owner_removed(owner)
            || self.settled.contains_key(&owner)
        {
            return None;
        }
        let spaces = self.shape_spaces.get(&lot)?;
        let on_floor: HashSet<u32> = spaces
            .levels
            .iter()
            .filter(|space| space.floor == floor)
            .flat_map(|space| space.entries.iter().map(|entry| entry.geometry_id))
            .collect();
        let mut found = [0; 2];
        let mut areas = Vec::new();
        for shape in spaces.geometry.object_shapes() {
            if shape.owner != owner {
                continue;
            }
            if self.outlines.contains_key(&(lot, shape.index)) {
                return None;
            }
            for ((group, count), step) in shape.groups.iter().zip(&mut found).zip([false, true]) {
                if !group.cached {
                    return None;
                }
                *count += group.contours.len();
                if on_floor.contains(&shape.index) {
                    areas.extend(group.contours.iter().map(|c| (c.as_slice(), step)));
                }
            }
        }
        let count = |bits| words.iter().filter(|&word| word & 0xE == bits).count();
        (found == [count(0x6), count(0xE)]).then_some(areas)
    }
}

fn registered_placement_levels(
    spaces: &[ShapeSpace],
    shapes: &HashMap<u32, (u64, i8)>,
) -> HashMap<u64, Option<i32>> {
    let mut levels = HashMap::new();
    for space in spaces {
        for entry in &space.entries {
            let Some(&(owner, offset)) = shapes.get(&entry.geometry_id) else {
                continue;
            };
            let level = space.floor.checked_sub(i32::from(offset));
            levels
                .entry(owner)
                .and_modify(|previous| {
                    if *previous != level {
                        *previous = None;
                    }
                })
                .or_insert(level);
        }
    }
    levels
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use oh_dbpf::Package;

    #[test]
    fn registered_shapes_agree_on_the_owner_level_after_offsets() {
        let space = |floor, ids: &[u32]| ShapeSpace {
            floor,
            entries: ids
                .iter()
                .map(|&geometry_id| LevelGeometryRef {
                    geometry_id,
                    metadata: 0,
                })
                .collect(),
            candidates: Vec::new(),
        };
        let shapes = HashMap::from([(1, (7, 0)), (2, (7, 1)), (3, (8, 0)), (4, (9, 1))]);
        let spaces = [
            space(-1, &[1, 1, 3, 42]),
            space(0, &[2, 3]),
            space(i32::MIN, &[4]),
        ];
        assert_eq!(
            registered_placement_levels(&spaces, &shapes),
            HashMap::from([(7, Some(-1)), (8, None), (9, None)])
        );
    }

    #[test]
    #[ignore = "requires OPENHOOD_SAVED_LOT_NHD pointing to the Aurora Skies P01 save"]
    fn binds_door_lock_to_the_level_instance_only_when_created() -> Result<()> {
        let package =
            Package::open(std::env::var_os("OPENHOOD_SAVED_LOT_NHD").context("missing NHD")?)?;
        let entry = package
            .entries()
            .iter()
            .find(|entry| {
                entry.tgi.type_id == oh_formats::types::LOT_LOCATION
                    && entry.tgi.instance == 0xae66_0050_4969_0af0
            })
            .context("missing household lot location")?;
        let bytes = package.read(entry)?;
        let mut spaces = LotShapeSpaces::read(&oh_formats::lot_routing::parse(&bytes)?)?;
        let owner = 0x880f_00e0_9464_10b0;
        assert_eq!(spaces.first_owner_shape(owner), Some(955));
        assert!(!spaces.update_lock(owner, false));
        assert!(spaces.update_lock(owner, true));
        assert!(spaces.update_lock(owner, false));
        assert_eq!(spaces.locks.len(), 1);
        assert_eq!(spaces.locks[&955], owner);
        assert!(spaces.levels.iter().any(|level| level.floor == 1
            && level
                .entries
                .iter()
                .filter(|entry| entry.geometry_id == 955)
                .count()
                == 3));
        Ok(())
    }
}
