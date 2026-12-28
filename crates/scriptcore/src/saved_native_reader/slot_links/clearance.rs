//! Sibling clearance first compares world boxes, then tests placement
//! outlines in the stationary sibling's own horizontal coordinates.

use super::super::{footprints::ObjectFootprint, map_tag, placement_pqi, Reader};
use crate::{
    footprints::{self, FootprintState},
    route_search::planner::world_grid::{bounds, overlap},
};
use anyhow::{anyhow, ensure, Context, Result};
use oh_formats::lot::SlotTable;
use oh_world::native_objects::{
    rotate_vector, slot_rotation, NativeObjectState, NativeParent, NativeTransform, NativeWorldPose,
};
use std::borrow::Cow;

type Point = [f32; 3];

struct Candidate {
    matrix: [[f32; 4]; 3],
    offset: Option<NativeTransform>,
}

impl Candidate {
    fn new(
        reader: &Reader,
        link: NativeParent,
        offset: Option<NativeTransform>,
        table: &SlotTable,
    ) -> Result<Self> {
        let owner = reader
            .world
            .transform_pose(link.guid)
            .context("missing slot owner frame")?;
        let row = table
            .attachment_slot(link.slot_hash)?
            .context("missing slot frame")?;
        // The original tests the static frames; an animated joint moves only
        // what the scene shows.
        let matrix = owner.transform_affine(row.frame());
        ensure!(
            matrix.iter().flatten().all(|x| x.is_finite()),
            "invalid world slot frame"
        );
        Ok(Self { matrix, offset })
    }
    fn point(&self, mut p: Point) -> Point {
        if let Some(local) = self.offset {
            let v = rotate_vector(local.rotation, p);
            p = std::array::from_fn(|i| v[i] + local.position[i]);
        }
        self.matrix
            .map(|[x, y, z, t]| p[0] * x + p[1] * y + p[2] * z + t)
    }
    fn axis(&self, i: usize) -> Point {
        let mut axis = [0.; 3];
        axis[i] = 1.;
        let v = self
            .offset
            .map_or(axis, |x| rotate_vector(x.rotation, axis));
        self.matrix
            .map(|[x, y, z, _]| v[0] * x + v[1] * y + v[2] * z)
    }
}

/// The free containment slots by the distance of their static anchor to the
/// hit, or in the order of their table when `after` names one: from the next
/// row around to the one before it.
pub(in crate::saved_native_reader) fn tool_slots(
    reader: &Reader,
    owner: u64,
    child: u64,
    point: Point,
    after: Option<u32>,
) -> Option<Vec<NativeTransform>> {
    let world = &reader.world;
    let object = world.get(world.handle_for_guid(owner)?)?;
    if object.spatial.sim || child == owner {
        return None;
    }
    let table = crate::slots::find_slot_resource(object.slot_resource?, |bytes| {
        Ok(oh_formats::lot::parse_slot_table(bytes)?)
    })
    .ok()??;
    let mut slots = Vec::new();
    let rows = &table.containment;
    let from = after.and_then(|hash| rows.iter().position(|row| row.name_hash == hash));
    let (before, next) = rows.split_at(from.unwrap_or(0));
    let next = next.get(usize::from(from.is_some())..).unwrap_or(&[]);
    for row in next.iter().chain(before) {
        let hash = row.name_hash;
        if !world.slot_enabled(owner, hash)
            || world
                .slot_occupant(owner, hash)
                .is_some_and(|id| id != child)
        {
            continue;
        }
        let link = NativeParent {
            guid: owner,
            slot_hash: hash,
            flags: [1, 0],
        };
        let Ok(frame) = Candidate::new(reader, link, None, &table) else {
            continue;
        };
        let position = frame.point([0.; 3]);
        let distance = position
            .iter()
            .zip(point)
            .map(|(&a, b)| (a - b).powi(2))
            .sum::<f32>();
        slots.push((
            distance,
            NativeTransform {
                position,
                rotation: slot_rotation(frame.axis(0), frame.axis(1), frame.axis(2)),
                parent: Some(link),
            },
        ));
    }
    if from.is_none() {
        slots.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    Some(slots.into_iter().map(|(_, pose)| pose).collect())
}

// A sibling may itself be in a scaled hierarchy.
fn relative(pose: NativeWorldPose, world: Point) -> Result<[f32; 2]> {
    let cross = |[x, y, z]: Point, [a, b, c]: Point| [y * c - z * b, z * a - x * c, x * b - y * a];
    let dot = |[x, y, z]: Point, [a, b, c]: Point| x * a + y * b + z * c;
    let x = cross(pose.up, pose.z_axis());
    let z = cross(pose.x_axis(), pose.up);
    let det = dot(x, pose.x_axis());
    ensure!(det != 0. && det.is_finite(), "singular sibling transform");
    let delta = std::array::from_fn(|i| world[i] - pose.position[i]);
    Ok([dot(x, delta) / det, dot(z, delta) / det])
}

fn footprint(reader: &Reader, id: u64) -> Result<Cow<'_, FootprintState>> {
    let resolved = match reader.footprints.get(&id) {
        Some(ObjectFootprint::Loaded(state)) => return Ok(Cow::Borrowed(state)),
        Some(ObjectFootprint::Created(keys, _)) => footprints::load_created(*keys)?,
        Some(ObjectFootprint::Saved(state)) => footprints::load(state.clone())?,
        _ => None,
    };
    Ok(Cow::Owned(
        resolved.context("unreadable sibling footprint")?,
    ))
}

fn local_bounds(reader: &Reader, object: &NativeObjectState) -> Result<Option<map_tag::Bounds>> {
    if object.spatial.model {
        return map_tag::local_bounds(reader, object).map(Some);
    }
    if object.spatial.tree {
        let tree = reader
            .tree_bounds
            .get(&object.guid)
            .and_then(|group| group.local_bounds());
        return tree.context("missing tree group bounds").map(Some);
    }
    Ok(None)
}

fn boxes_overlap([a, b]: map_tag::Bounds, [c, d]: map_tag::Bounds) -> bool {
    (0..3).all(|i| b[i] >= c[i] && d[i] >= a[i])
}

fn polygons_intersect(
    frame: &Candidate,
    other_pose: NativeWorldPose,
    a: &FootprintState,
    b: &FootprintState,
) -> Result<bool> {
    for shape in a.slot_obstacles() {
        let moved = shape
            .points
            .iter()
            .map(|&[x, z]| relative(other_pose, frame.point([x, 0., z])))
            .collect::<Result<Vec<_>>>()?;
        let Some(limits) = bounds(&moved) else {
            continue;
        };
        if b.slot_obstacles()
            .any(|other| overlap(&moved, limits, &other.points, other.bounds))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn intersects(
    reader: &Reader,
    subject: &NativeObjectState,
    link: NativeParent,
    offset: Option<NativeTransform>,
    table: &SlotTable,
) -> Result<bool> {
    let world = &reader.world;
    let mut siblings = table
        .containment
        .iter()
        .filter(|s| s.name_hash != link.slot_hash)
        .filter_map(|s| world.slot_occupant(link.guid, s.name_hash))
        .filter(|&id| id != subject.guid)
        .peekable();
    if siblings.peek().is_none() {
        return Ok(false);
    }
    let Some(model) = local_bounds(reader, subject)? else {
        return Ok(false);
    };
    let candidate = Candidate::new(reader, link, offset, table)?;
    let height = candidate.point([0.; 3])[1];
    let moved = map_tag::transformed(model, |p| candidate.point(p));
    for id in siblings {
        let other = world
            .handle_for_guid(id)
            .and_then(|h| world.get(h))
            .context("unresolved slot occupant")?;
        if other.transform.is_none() {
            continue;
        }
        let pose = world.transform_pose(id).context("missing sibling pose")?;
        if (pose.position[1] - height).abs() >= 0.05 {
            continue;
        }
        let Some(bounds) = local_bounds(reader, other)? else {
            continue;
        };
        if !boxes_overlap(
            moved,
            map_tag::transformed(bounds, |p| pose.transform_point(p)),
        ) {
            continue;
        }
        if !subject.spatial.footprint || !other.spatial.footprint {
            return Ok(true);
        }
        let a = footprint(reader, subject.guid)?;
        let b = footprint(reader, id)?;
        if polygons_intersect(&candidate, pose, &a, &b)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn lot(
    reader: &Reader,
    subject: &NativeObjectState,
    link: NativeParent,
    offset: Option<NativeTransform>,
    table: &SlotTable,
    ignore_ancestors: bool,
) -> Result<i32> {
    use crate::road_network::RoadPlace;
    let frame = Candidate::new(reader, link, offset, table)?;
    let pose = RoadPlace {
        position: frame.point([0.; 3]),
        rotation: slot_rotation(frame.axis(0), frame.axis(1), frame.axis(2)),
    };
    let mut ignored = vec![link.guid, subject.guid];
    let mut i = 0;
    while i < ignored.len() {
        let parent = ignored[i];
        for child in reader.world.children(parent) {
            if !ignored.contains(&child.guid) {
                ignored.push(child.guid)
            }
        }
        i += 1;
    }
    if ignore_ancestors {
        let mut node = link.guid;
        while let Some(parent) = reader
            .world
            .handle_for_guid(node)
            .and_then(|h| reader.world.get(h)?.transform?.parent)
        {
            if ignored.contains(&parent.guid) {
                break;
            }
            node = parent.guid;
            ignored.push(node);
        }
    }
    let package =
        crate::save_resource_scope::active_package()?.context("missing lot for slot placement")?;
    let allowed = placement_pqi::place(reader, &package, subject, 0, &ignored, pose)
        .map_err(|_| anyhow!("unresolved lot placement"))?;
    Ok(if allowed { 0 } else { 12 })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds_may_touch_but_must_meet_on_all_three_axes() {
        let cube = [[0.; 3], [1.; 3]];
        assert!(boxes_overlap(cube, [[1.; 3], [2.; 3]]));
        for i in 0..3 {
            let mut lower = [0.; 3];
            lower[i] = 1.001;
            assert!(!boxes_overlap(cube, [lower, [2.; 3]]));
        }
    }
    #[test]
    fn local_offset_precedes_the_parent_frame() {
        let frame = Candidate {
            matrix: [[0., 0., 1., 2.], [0., 1., 0., 4.], [-1., 0., 0., 6.]],
            offset: Some(NativeTransform {
                position: [1., 2., 3.],
                rotation: [0., 1., 0., 0.],
                parent: None,
            }),
        };
        assert_eq!(frame.point([0.; 3]), [5., 6., 5.]);
        assert_eq!(frame.point([1., 2., 3.]), [2., 8., 6.]);
        assert_eq!(frame.axis(0), [0., 0., 1.]);
    }

    /// One containment row naming a bone; its record matrix lifts by 2.5.
    fn bone_row_table(name: u32, bone: u32) -> Result<SlotTable> {
        let mut chunk = b"RSLT".to_vec();
        for word in [4u32, 0, 1, 0, 0, 0, name, bone, 0] {
            chunk.extend(word.to_le_bytes());
        }
        for value in [1.0f32, 0., 0., 0., 0., 1., 0., 2.5, 0., 0., 1., 0.] {
            chunk.extend(value.to_le_bytes());
        }
        chunk.extend(0u32.to_le_bytes());
        let mut bytes = Vec::new();
        let header = [3, 1, 0, 0, 1, 1, 0, oh_formats::lot::RSLT_TYPE, 0, 44];
        for word in header.into_iter().chain([chunk.len() as u32]) {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(chunk);
        Ok(oh_formats::lot::parse_slot_table(&bytes)?)
    }

    #[test]
    fn a_bone_row_of_a_parent_without_a_rig_uses_the_record_frame() -> Result<()> {
        use super::super::super::{
            add_object_to_managers, stage_object, SavedNativeReader, READERS, TEST_WORLD,
        };
        use oh_world::native_objects::{appearance::Appearance, NativeObjects};
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _mounted = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        let owner = stage_object(
            oh_dbpf::Tgi {
                type_id: oh_formats::types::OBJK,
                group: 0,
                instance: 18,
            },
            None,
            Some(None),
            None,
            true,
            Appearance::from_catalog(false, false),
        )?
        .guid;
        assert_eq!(
            add_object_to_managers(owner, 1, [4., 6., 2.], [0., 0., 1.]),
            1
        );
        let table = bone_row_table(7, 42)?;
        let link = NativeParent {
            guid: owner,
            slot_hash: 7,
            flags: [1, 0],
        };
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().context("missing reader")?;
        let frame = Candidate::new(reader, link, None, &table)?;
        assert_eq!(frame.point([0.; 3]), [4., 8.5, 2.]);
        drop(readers);

        // The slot stands at its record frame with a rig too: an animated
        // joint moves only what the scene shows, so its rig is not even read.
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().context("missing reader")?;
        let rig = oh_dbpf::Tgi {
            type_id: oh_formats::types::RIG,
            group: 0,
            instance: 0x8081,
        };
        reader.animation_rigs.insert(owner, (rig, false));
        let frame = Candidate::new(reader, link, None, &table)?;
        assert_eq!(frame.point([0.; 3]), [4., 8.5, 2.]);
        Ok(())
    }
}
