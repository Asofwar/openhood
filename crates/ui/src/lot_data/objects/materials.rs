//! Material bindings retain MLOD group ordinals across per-instance draw batches.

use super::{Arc, BTreeMap, ColorLod, LotObjects, Placement, Tgi};

/// The selected diffuse map for an authored group in a specific MLOD.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectMaterial {
    pub guid: u64,
    pub lod: Tgi,
    pub group: usize,
    pub diffuse: Tgi,
}

type DiffuseMaps = Arc<BTreeMap<usize, Tgi>>;

/// Bindings participate in grouping until the texture cache supplies the final keys.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Surface {
    pub(super) diffuse: Option<Tgi>,
    selected: Option<DiffuseMaps>,
}

impl Surface {
    pub(super) fn sources<'a>(
        &self,
        lod: &ColorLod,
        part: usize,
        placement_diffuse: bool,
        candidates: &'a [Tgi],
    ) -> impl Iterator<Item = Tgi> + 'a {
        let selected = self.selected.as_ref().and_then(|maps| {
            let group = lod.source_groups.get(part)?.as_ref()?;
            maps.get(group).copied()
        });
        // If the named state selects the original TXTC, its saved placement
        // still owns the composed image. A different map replaces it entirely.
        let (primary, tail) = match selected {
            Some(key) if !placement_diffuse || candidates.first() != Some(&key) => {
                (Some(key), &[][..])
            }
            _ => (self.diffuse.filter(|_| placement_diffuse), candidates),
        };
        primary.into_iter().chain(tail.iter().copied())
    }
}

#[derive(Clone, Default)]
pub(super) struct Bindings {
    owners: Vec<u64>,
    selected: BTreeMap<(u64, Tgi), DiffuseMaps>,
}

impl Bindings {
    pub(super) fn surface(&self, placement: &Placement, lod: Tgi) -> Surface {
        Surface {
            diffuse: placement.diffuse,
            selected: placement
                .native_id
                .and_then(|id| self.selected.get(&(id, lod)))
                .cloned(),
        }
    }

    pub(super) fn bind(&mut self, owners: impl Iterator<Item = u64>) {
        self.owners.clear();
        self.owners.extend(owners);
        self.owners.sort_unstable();
        self.owners.dedup();
        self.selected.clear();
    }
}

impl LotObjects {
    pub(in crate::lot_data) fn material_owners(&self) -> &[u64] {
        &self.materials.owners
    }

    pub(in crate::lot_data) fn set_object_materials(&mut self, rows: &[ObjectMaterial]) {
        let selected = &mut self.materials.selected;
        selected.clear();
        for row in rows {
            let groups = selected.entry((row.guid, row.lod)).or_default();
            Arc::make_mut(groups).insert(row.group, row.diffuse);
        }
    }
}

#[cfg(test)]
mod tests;
