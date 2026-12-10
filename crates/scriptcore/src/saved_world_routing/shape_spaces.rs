use std::collections::{HashMap, HashSet};

use anyhow::{ensure, Result};
use oh_formats::lot_routing::{Geometry, LevelGeometryRef, LevelMaskNode, LotRouting};

pub(super) struct ShapeSpace {
    pub(super) floor: i32,
    pub(super) entries: Vec<LevelGeometryRef>,
    pub(super) candidates: Vec<u32>,
}

pub(super) struct LotShapeSpaces {
    pub(super) geometry: Geometry,
    pub(super) levels: Vec<ShapeSpace>,
    // Each registered shape refers to the live lock on its owning ECS entity.
    pub(super) locks: HashMap<u32, u64>,
}

impl LotShapeSpaces {
    pub(super) fn read(lot: &LotRouting<'_>) -> Result<Self> {
        let geometry = lot.geometry()?;
        let levels: Vec<_> = lot
            .levels(&geometry)?
            .into_iter()
            .map(|level| {
                let mut candidates = Vec::new();
                for node in &level.nodes {
                    if let LevelMaskNode::Leaf(leaf) = node {
                        candidates.extend(leaf.references().map(|reference| {
                            level.geometry[reference.level_index as usize].geometry_id
                        }));
                    }
                }
                candidates.sort_unstable();
                candidates.dedup();
                ShapeSpace {
                    floor: level.floor,
                    entries: level.geometry,
                    candidates,
                }
            })
            .collect();
        let mut floors = HashSet::with_capacity(levels.len());
        ensure!(
            levels.iter().all(|space| floors.insert(space.floor)),
            "multiple level records for the same routing space"
        );
        Ok(Self {
            geometry,
            levels,
            locks: HashMap::new(),
        })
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

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use oh_dbpf::Package;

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
