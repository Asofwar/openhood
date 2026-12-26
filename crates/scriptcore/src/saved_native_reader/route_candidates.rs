//! Queries made by a routing job that already borrows the mounted reader.

use super::{with_query_cache, QueryCandidates, RangeMatch, RangeRecord, Reader};
use crate::route_plan::Unsupported;

mod ray;
pub(super) use ray::placement::PlacementBodies;
#[cfg(test)]
pub(crate) use ray::sweep;
pub(super) use ray::visibility::refused as refused_sight;
#[cfg(test)]
pub(super) use ray::visibility::{
    assert_scene_follows, assert_sight_follows, fresh_sight, kept_places, open_scene, open_sight,
    plant_shapes,
};
pub(crate) use ray::visibility::{can_see_point, can_see_sky};
#[cfg(all(test, native_stubs))]
pub(crate) use ray::Buildings;
pub(crate) use ray::RouteScene;
pub(super) use ray::Tree;

fn choose(
    hits: &mut Vec<RangeMatch>,
    ignored: &[u64],
    slot_reference: Option<u64>,
    (kind, steering): (u32, u32),
    entry: RangeMatch,
) -> Result<(), Unsupported> {
    if !eligible(ignored, slot_reference, (kind, steering), &entry) {
        return Ok(());
    }
    if entry.1.ok_or(Unsupported)? {
        hits.push(entry);
    }
    Ok(())
}

/// Whether the range answer of `entry` decides the query at all.
fn eligible(
    ignored: &[u64],
    slot_reference: Option<u64>,
    (kind, steering): (u32, u32),
    &(id, _, visible, _): &RangeMatch,
) -> bool {
    let classes = if slot_reference.is_some() { 0x60 } else { 0x40 };
    !(ignored.contains(&id)
        || slot_reference == Some(id)
        || !visible
        || kind & classes == 0
        || (slot_reference.is_some() && steering != 1))
}

fn first(hits: Vec<RangeMatch>, ordered: bool) -> Result<Option<u64>, Unsupported> {
    if !ordered || hits.len() < 2 {
        return Ok(hits.first().map(|entry| entry.0));
    }
    // A slot reports the first blocker. Reuse the saved range query's
    // traversal, including reverse insertion order within one node.
    let mut candidates = QueryCandidates::default();
    candidates.add_range_matches(hits);
    if !candidates.uncertain.is_empty() {
        return Err(Unsupported);
    }
    Ok(candidates.confirmed.first().copied())
}

impl Reader {
    pub(crate) fn route_model_width(&self, guid: u64) -> Result<f32, Unsupported> {
        let object = self
            .world
            .handle_for_guid(guid)
            .and_then(|handle| self.world.get(handle))
            .ok_or(Unsupported)?;
        if !object.spatial.model {
            return Ok(0.);
        }
        let [min, max] = super::sight::bridge::object_bounds(self, object)?.ok_or(Unsupported)?;
        Ok(max[0] - min[0])
    }

    fn route_person_kind(&self, guid: u64) -> (u32, u32) {
        let Some(object) = self
            .world
            .handle_for_guid(guid)
            .and_then(|h| self.world.get(h))
        else {
            return (0, 0);
        };
        let kind = if object.spatial.sim || self.spatial_shapes.contains_key(&guid) {
            0x40
        } else if object.spatial.model && object.spatial.steering {
            0x20
        } else {
            0
        };
        (kind, object.spatial.steering_kind)
    }

    /// The filter tests membership, while a slot with a reference (even
    /// zero) also needs to identify the first eligible steering body.
    pub(crate) fn route_person(
        &self,
        center: [f32; 3],
        radius: f32,
        owner: u64,
        slot_reference: Option<u64>,
    ) -> Result<Option<u64>, Unsupported> {
        self.route_person_except(center, radius, &[owner], slot_reference)
    }

    pub(super) fn route_person_except(
        &self,
        center: [f32; 3],
        radius: f32,
        ignored: &[u64],
        slot_reference: Option<u64>,
    ) -> Result<Option<u64>, Unsupported> {
        with_query_cache(self, |cache| {
            let range = cache.range(self);
            let mut hits = Vec::new();
            let mut visit = |index: usize| {
                let entry = range.evaluate(index, center, radius);
                choose(
                    &mut hits,
                    ignored,
                    slot_reference,
                    self.route_person_kind(entry.0),
                    entry,
                )
            };
            match range.grid.candidates(center, radius) {
                Some(indices) => indices.into_iter().try_for_each(|i| visit(i as usize))?,
                None => (0..range.records.len()).try_for_each(visit)?,
            }
            let mut joined = Vec::new();
            for (&id, object) in &self.dynamic {
                if object.manager.is_none()
                    || range.spatial.contains_key(&id)
                    || ignored.contains(&id)
                    || slot_reference == Some(id)
                {
                    continue;
                }
                let kind = self.route_person_kind(id);
                if kind.0 == 0 {
                    continue;
                }
                joined.push((object.manager_order, id, kind));
            }
            joined.sort_unstable();
            for (_, id, kind) in joined {
                let visible = self
                    .world
                    .handle_for_guid(id)
                    .and_then(|h| self.world.get(h))
                    .is_some_and(|state| state.spatial.query_visible);
                let (near, node) = RangeRecord::new(self, id).answer(center, radius);
                choose(
                    &mut hits,
                    ignored,
                    slot_reference,
                    kind,
                    (id, near, visible, node),
                )?;
            }
            first(hits, slot_reference.is_some())
        })
    }

    /// The first record that makes [`Self::route_person_except`] (without a
    /// slot reference) refuse, in the same order, with its distance from
    /// `center` when OpenHood can measure one. Diagnostics only.
    pub(super) fn uncertain_route_person(
        &self,
        center: [f32; 3],
        radius: f32,
        ignored: &[u64],
    ) -> Option<(u64, Option<f32>)> {
        with_query_cache(self, |cache| {
            let range = cache.range(self);
            let open = |entry: &RangeMatch| {
                entry.1.is_none() && eligible(ignored, None, self.route_person_kind(entry.0), entry)
            };
            let indices: Vec<usize> = match range.grid.candidates(center, radius) {
                Some(indices) => indices.into_iter().map(|i| i as usize).collect(),
                None => (0..range.records.len()).collect(),
            };
            if let Some(index) = indices
                .into_iter()
                .find(|&index| open(&range.evaluate(index, center, radius)))
            {
                return Some((range.guids[index], range.records[index].distance(center)));
            }
            let mut joined: Vec<_> = self
                .dynamic
                .iter()
                .filter(|(id, object)| {
                    object.manager.is_some()
                        && !range.spatial.contains_key(id)
                        && !ignored.contains(id)
                })
                .map(|(&id, object)| (object.manager_order, id))
                .collect();
            joined.sort_unstable();
            joined.into_iter().find_map(|(_, id)| {
                let visible = self
                    .world
                    .handle_for_guid(id)
                    .and_then(|h| self.world.get(h))
                    .is_some_and(|state| state.spatial.query_visible);
                let record = RangeRecord::new(self, id);
                let (near, node) = record.answer(center, radius);
                open(&(id, near, visible, node)).then(|| (id, record.distance(center)))
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_queries_filter_visibility_kind_and_excluded_owner_before_uncertainty() {
        let mut hits = Vec::new();
        let mut accept = |id, kind, visible, near| {
            choose(
                &mut hits,
                &[11, 17],
                None,
                (kind, 0),
                (id, near, visible, None),
            )
        };
        assert_eq!(accept(11, 0x40, true, None), Ok(()));
        assert_eq!(accept(17, 0x40, true, None), Ok(()));
        assert_eq!(accept(12, 0x40, false, None), Ok(()));
        assert_eq!(accept(13, 0x20, true, None), Ok(()));
        assert_eq!(accept(14, 0x40, true, Some(false)), Ok(()));
        assert_eq!(accept(15, 0x40, true, Some(true)), Ok(()));
        assert_eq!(accept(16, 0x40, true, None), Err(Unsupported));
        assert_eq!(first(hits, false), Ok(Some(15)));
    }

    #[test]
    fn slot_occupants_filter_steering_before_range_then_use_node_and_insertion_order() {
        use super::super::IndexNode;

        let mut hits = Vec::new();
        for (guid, steering) in [(11, 1), (12, 1), (13, 3)] {
            assert_eq!(
                choose(
                    &mut hits,
                    &[11],
                    Some(12),
                    (0x40, steering),
                    (guid, None, true, None)
                ),
                Ok(())
            );
        }
        assert!(hits.is_empty());
        for (guid, kind, node) in [
            (20, 0x40, vec![1]),
            (21, 0x20, vec![0]),
            (22, 0x40, vec![0]),
            (23, 0x40, vec![0, 1]),
        ] {
            let entry = (guid, Some(true), true, Some(IndexNode(node)));
            choose(&mut hits, &[11], Some(12), (kind, 1), entry).unwrap();
        }
        assert_eq!(first(hits, true), Ok(Some(22)));
        let unknown = (3, Some(true), true, None);
        assert_eq!(first(vec![unknown.clone()], true), Ok(Some(3)));
        assert_eq!(
            first(vec![unknown, (4, Some(true), true, None)], true),
            Err(Unsupported)
        );
    }
}
