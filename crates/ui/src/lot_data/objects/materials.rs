//! Material bindings retain MLOD group ordinals across per-instance draw batches.

use super::{Arc, BTreeMap, ColorLod, LotObjects, Placement, PreparedTexture, Tgi};
use oh_render::preview::SOLID;

/// The selected diffuse map for an authored group in a specific MLOD.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectMaterial {
    pub guid: u64,
    pub lod: Tgi,
    pub group: usize,
    pub diffuse: Tgi,
}

type DiffuseMaps = Arc<BTreeMap<usize, Tgi>>;

/// A model-wide fixup (no group) or the complete overlay of a selected MTST group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectOverlay {
    pub guid: u64,
    pub group: Option<(Tgi, usize)>,
    pub diffuse: Option<Tgi>,
    pub specular: Option<Tgi>,
}

#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Overlays {
    scratch: Option<Tgi>,
    selected: BTreeMap<(Tgi, usize), Option<Tgi>>,
}

/// Bindings participate in grouping until the texture cache supplies the final keys.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Surface {
    pub(super) burned_glass: bool,
    pub(super) media: Option<u64>,
    pub(super) sculpture: Option<(Tgi, bool, [u32; 4])>,
    pub(super) normal: Option<Tgi>,
    pub(super) video: Option<Tgi>,
    pub(super) diffuse: Option<Tgi>,
    /// Name of the geometry state its scripts selected.
    pub(super) geometry: Option<u32>,
    /// Name of the material state its scripts selected.
    pub(super) material: Option<u32>,
    selected: Option<DiffuseMaps>,
    overlays: Option<Arc<Overlays>>,
}

impl Surface {
    /// Only DirtOverlay is sampled by the minimum profile's diffuse path.
    /// An explicitly empty MTST group clears the default MATD parameter.
    pub(super) fn overlay(&self, lod: &ColorLod, part: usize) -> Option<Tgi> {
        let slot = lod.overlay_slots.get(part)?.as_ref()?;
        let Some(overlays) = &self.overlays else {
            return slot.authored;
        };
        let base = lod
            .source_groups
            .get(part)
            .and_then(|group| overlays.selected.get(&(lod.key, (*group)?)))
            .copied()
            .unwrap_or(slot.authored);
        overlays
            .scratch
            .filter(|key| base.is_none_or(|current| current.type_id == key.type_id))
            .or(base)
    }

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
    pub(super) images: BTreeMap<Tgi, Arc<PreparedTexture>>,
    designs: BTreeMap<u64, Tgi>,
    stairs: BTreeMap<u32, Tgi>,
    owners: Vec<u64>,
    suppressed: std::collections::BTreeSet<u64>,
    faded: BTreeMap<u64, f32>,
    geometry: BTreeMap<u64, u32>,
    states: BTreeMap<u64, u32>,
    hide_unbound: bool,
    selected: BTreeMap<(u64, Tgi), DiffuseMaps>,
    overlays: BTreeMap<u64, Arc<Overlays>>,
}

impl Bindings {
    pub(super) fn suppressed(&self, owner: Option<u64>) -> bool {
        owner.map_or(self.hide_unbound, |id| self.suppressed.contains(&id))
    }

    /// The opacity the world gives a placement, one unless it is fading.
    pub(super) fn opacity(&self, owner: Option<u64>) -> f32 {
        owner
            .and_then(|id| self.faded.get(&id).copied())
            .unwrap_or(1.)
    }

    pub(super) fn surface(&self, placement: &Placement, lod: Tgi) -> Surface {
        Surface {
            burned_glass: false,
            media: None,
            sculpture: None,
            normal: None,
            video: None,
            diffuse: self
                .stairs
                .get(&placement.id)
                .copied()
                .filter(|key| self.images.contains_key(key))
                .or_else(|| {
                    placement
                        .native_id
                        .and_then(|id| self.designs.get(&id).copied())
                })
                .or(placement.diffuse),
            geometry: placement
                .native_id
                .and_then(|id| self.geometry.get(&id).copied()),
            material: placement
                .native_id
                .and_then(|id| self.states.get(&id).copied()),
            overlays: placement
                .native_id
                .and_then(|id| self.overlays.get(&id))
                .cloned(),
            selected: placement
                .native_id
                .and_then(|id| self.selected.get(&(id, lod)))
                .cloned(),
        }
    }

    /// The owners and stair designs of the rebuilt lot. The live materials stay.
    pub(super) fn replace_owners(&mut self, new: Self) {
        self.owners = new.owners;
        self.stairs = new.stairs;
        self.images.extend(new.images);
    }

    pub(super) fn bind(&mut self, owners: impl Iterator<Item = u64>) {
        self.owners.clear();
        self.suppressed.clear();
        self.faded.clear();
        self.geometry.clear();
        self.states.clear();
        self.owners.extend(owners);
        self.owners.sort_unstable();
        self.owners.dedup();
        self.selected.clear();
        self.overlays.clear();
        self.designs.clear();
        self.images.clear();
    }
}

impl LotObjects {
    /// Placements without a native owner cannot belong to a CAS channel.
    pub(in crate::lot_data) fn hide_unbound(&mut self, hide: bool) {
        self.materials.hide_unbound = hide;
    }

    pub(in crate::lot_data) fn design_stairs(&mut self) -> &mut BTreeMap<u32, Tgi> {
        &mut self.materials.stairs
    }

    pub(in crate::lot_data) fn design_images(
        &mut self,
    ) -> &mut BTreeMap<Tgi, Arc<PreparedTexture>> {
        &mut self.materials.images
    }

    pub(in crate::lot_data) fn set_suppressed_models(&mut self, ids: &[u64]) {
        self.materials.suppressed.clear();
        self.materials.suppressed.extend(ids.iter().copied());
    }

    pub(in crate::lot_data) fn set_faded_models(&mut self, rows: &[(u64, f32)]) {
        self.materials.faded.clear();
        let half_transparent = rows.iter().copied().filter(|row| row.1 < SOLID);
        self.materials.faded.extend(half_transparent);
    }

    pub(in crate::lot_data) fn set_geometry_states(&mut self, rows: &[(u64, u32)]) {
        self.materials.geometry = rows.iter().copied().collect();
    }

    /// The names of the selected material states. The images of a state come
    /// with [`Self::set_object_materials`].
    pub(in crate::lot_data) fn set_material_states(&mut self, rows: &[(u64, u32)]) {
        self.materials.states = rows.iter().copied().collect();
    }

    pub(in crate::lot_data) fn material_owners(&self) -> &[u64] {
        &self.materials.owners
    }

    pub(in crate::lot_data) fn set_object_overlays(&mut self, rows: &[ObjectOverlay]) {
        let overlays = &mut self.materials.overlays;
        overlays.clear();
        for row in rows {
            let state = Arc::make_mut(overlays.entry(row.guid).or_default());
            if let Some(group) = row.group {
                state.selected.insert(group, row.diffuse);
            } else {
                state.scratch = row.diffuse;
            }
        }
    }

    pub(in crate::lot_data) fn set_object_materials(&mut self, rows: &[ObjectMaterial]) {
        let selected = &mut self.materials.selected;
        selected.clear();
        self.materials.designs.clear();
        for row in rows {
            if row.lod.type_id == 0 {
                if self.materials.images.contains_key(&row.diffuse) {
                    self.materials.designs.insert(row.guid, row.diffuse);
                }
                continue;
            }
            let groups = selected.entry((row.guid, row.lod)).or_default();
            Arc::make_mut(groups).insert(row.group, row.diffuse);
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[test]
fn temporary_room_channel_excludes_only_unbound_or_suppressed_models() {
    let mut selection = Bindings::default();
    selection.suppressed.insert(1);
    assert!(!selection.suppressed(None));
    selection.hide_unbound = true;
    assert!(selection.suppressed(None));
    assert!(selection.suppressed(Some(1)));
    assert!(!selection.suppressed(Some(2)));
    selection.hide_unbound = false;
    assert!(!selection.suppressed(None));
}
