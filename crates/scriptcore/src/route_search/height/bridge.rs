//! Height along the bridge profile defined by the three routing slots.

#[cfg(native_stubs)]
use crate::{route_plan::Unsupported, saved_native_reader::footprints::ObjectFootprint};
#[cfg(native_stubs)]
use oh_world::native_objects::NativeObjects;

#[cfg(native_stubs)]
const NAMES: [u32; 3] = [0x5D21_45D9, 0x9D23_E960, 0x9D1B_9A27];

/// Positions of the three named route slots after applying the object pose.
#[cfg(native_stubs)]
pub(crate) fn routing_slots(
    objects: &NativeObjects,
    object: u64,
) -> Result<Option<[[f32; 3]; 3]>, Unsupported> {
    let Some(key) = objects
        .handle_for_guid(object)
        .and_then(|id| objects.get(id))
        .and_then(|obj| obj.slot_resource)
    else {
        return Ok(None);
    };
    let Some(table) = crate::slots::find_slot_resource(key, |bytes| {
        Ok(oh_formats::lot::parse_routing_slots(bytes)?)
    })
    .map_err(|_| Unsupported)?
    else {
        return Ok(None);
    };
    placed_slots(objects, object, &table)
}

/// A bridge can have a road shape without a usable set of deck slots.
#[cfg(native_stubs)]
pub(super) fn placed_slots(
    objects: &NativeObjects,
    object: u64,
    rows: &[oh_formats::lot::StaticSlot],
) -> Result<Option<[[f32; 3]; 3]>, Unsupported> {
    if rows.len() != NAMES.len() {
        return Ok(None);
    }
    let pose = objects.world_pose(object).ok_or(Unsupported)?;
    let mut slots = [[0.; 3]; 3];
    for (point, name) in slots.iter_mut().zip(NAMES) {
        let Some(row) = rows.iter().find(|slot| slot.name_hash == name) else {
            return Ok(None);
        };
        let local = crate::route_search::world_slots::local_matrix(row);
        let matrix = [0, 1, 2].map(|i| local.map(|axis| axis[i]));
        *point = pose.transform_affine(matrix).map(|row| row[3]);
    }
    Ok(Some(slots))
}

/// Test the bridge object's current routing outlines past a spline end.
#[cfg(native_stubs)]
pub(crate) fn footprint_holds(
    objects: &NativeObjects,
    footprints: &std::collections::HashMap<u64, ObjectFootprint>,
    object: u64,
    point: [f32; 2],
) -> Result<bool, Unsupported> {
    let Some(state) = objects
        .handle_for_guid(object)
        .and_then(|id| objects.get(id))
    else {
        return Ok(false);
    };
    if !state.spatial.footprint && !footprints.contains_key(&object) {
        return Ok(false);
    }
    let pose = objects.world_pose(object).ok_or(Unsupported)?;
    let loaded;
    let state = match footprints.get(&object).ok_or(Unsupported)? {
        ObjectFootprint::Loaded(state) => state,
        ObjectFootprint::Unavailable => return Err(Unsupported),
        ObjectFootprint::Saved(saved) => {
            loaded = crate::footprints::load(saved.clone())
                .map_err(|_| Unsupported)?
                .ok_or(Unsupported)?;
            &loaded
        }
        ObjectFootprint::Created(keys, _) => {
            loaded = crate::footprints::load_created(*keys)
                .map_err(|_| Unsupported)?
                .ok_or(Unsupported)?;
            &loaded
        }
    };
    Ok(crate::saved_native_reader::ponds::outline_holds(
        state, &pose, point,
    ))
}

/// Height of an accepted bridge, or `None` if the ground beneath it must
/// be sampled instead. The road spline selects the bridge, not its height.
pub(crate) fn deck_height([start, middle, end]: [[f32; 3]; 3], point: [f32; 2]) -> Option<f32> {
    let distance = |a: [f32; 2], b: [f32; 2]| {
        let dx = f64::from(a[0]) - f64::from(b[0]);
        let dz = f64::from(a[1]) - f64::from(b[1]);
        (dx * dx + dz * dz).sqrt()
    };
    let from = [start[0], start[2]];
    let length = distance(from, [end[0], end[2]]) as f32;
    if length <= 0.0 {
        return None;
    }
    let normal = [-(end[2] - start[2]), end[0] - start[0]];
    let inverse = (1.0 / distance(normal, [0.; 2])) as f32;
    let margin = normal.map(|c| c * inverse * 6.0);
    let a = [0, 1].map(|i| from[i] - margin[i]);
    let b = [0, 1].map(|i| from[i] + margin[i]);
    let direction = [0, 1].map(|i| b[i] - a[i]);
    if direction.iter().all(|c| c.abs() <= f32::EPSILON) {
        return None;
    }
    let dot = |v: [f32; 2]| v[0] * direction[0] + v[1] * direction[1];
    let ratio = (dot(point) - dot(a)) / dot(direction);
    let projected = [0, 1].map(|i| a[i] + direction[i] * ratio);
    let along = distance(point, projected) as f32;
    if along > length {
        return None;
    }

    let t = along / length;
    let t2 = t * t;
    let t3 = t2 * t;
    let (left, right) = (start[1], end[1]);
    let drop = (middle[1] - left) * 8.0;
    let slope = (right - left) * 0.5;
    let m0 = (left - (left - drop)) * 0.5 + slope;
    let m1 = slope + ((right - drop) - right) * 0.5;
    Some(
        left * (2. * t3 - 3. * t2 + 1.)
            + m0 * (t3 - 2. * t2 + t)
            + m1 * (t3 - t2)
            + right * (3. * t2 - 2. * t3),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_uses_distance_from_the_start_cross_section() {
        let slots = [[4., 3., 6.], [8., 5., 9.], [12., 3., 12.]];
        // The rounded projection is (3.9999995, 6.0000005), just off
        // the origin of this rotated bridge.
        assert_eq!(
            deck_height(slots, [4., 6.]),
            Some(f32::from_bits(0x4040_0002))
        );
        assert_eq!(deck_height(slots, [8., 9.]), Some(5.));
        assert_eq!(deck_height(slots, [5., 13.]), Some(5.));
        assert_eq!(deck_height(slots, [12., 12.]), Some(3.));
        assert_eq!(deck_height(slots, [16., 15.]), None);
        assert_eq!(deck_height([slots[0]; 3], [4., 6.]), None);
    }

    #[test]
    fn the_middle_slot_sets_tangents_but_not_the_normalized_distance() {
        let slots = [[0., 4., 0.], [9., 6., 3.], [16., 8., 0.]];
        // The endpoint tangents are +10 and -6. The first quarter is
        // 4*0.84375 + 10*0.140625 - 6*(-0.046875) + 8*0.15625.
        assert_eq!(deck_height(slots, [4., 1.]), Some(6.3125));
        assert_eq!(deck_height(slots, [-4., -1.]), Some(6.3125));
        assert_eq!(deck_height(slots, [8., 3.]), Some(8.));
        assert_eq!(deck_height(slots, [16., 1.]), Some(8.));
    }

    #[cfg(native_stubs)]
    #[test]
    fn an_absent_bridge_object_has_neither_routing_slots_nor_outlines() {
        let objects = oh_world::native_objects::NativeObjects::from_saved([]).unwrap();
        assert_eq!(routing_slots(&objects, 1), Ok(None));
        assert_eq!(
            footprint_holds(&objects, &Default::default(), 1, [3., 4.]),
            Ok(false)
        );
    }

    #[cfg(native_stubs)]
    #[test]
    fn transformed_slot_positions_follow_names_and_offsets() {
        use crate::route_search::world::tests::object;
        use oh_formats::lot::StaticSlot;
        let objects = NativeObjects::from_saved([object(17, [11., 5., -3.], None)]).unwrap();
        let mut slots = [2, 0, 1].map(|i| StaticSlot {
            name_hash: NAMES[i],
            bone_hash: 0,
            flags: None,
            matrix: [
                [1., 0., 0., 4. * i as f32],
                [0., 1., 0., 0.],
                [0., 0., 1., 0.],
            ],
            offset: None,
        });
        slots[2].offset = Some([0., 2., 0., 0., 0., 0.]);
        assert_eq!(
            placed_slots(&objects, 17, &slots),
            Ok(Some([[11., 5., -3.], [15., 7., -3.], [19., 5., -3.]]))
        );
        slots[1].name_hash = slots[0].name_hash;
        assert_eq!(placed_slots(&objects, 17, &slots), Ok(None));
        assert_eq!(placed_slots(&objects, 17, &slots[..2]), Ok(None));
    }

    #[cfg(native_stubs)]
    #[test]
    fn a_bridge_outline_follows_the_world_pose_and_enabled_state() {
        use crate::{footprints::FootprintState, route_search::world::tests::object};
        use oh_formats::footprint::{Area, Footprint};
        let mut state = object(17, [10., 5., 7.], None);
        state.spatial.footprint = true;
        let objects = NativeObjects::from_saved([state]).unwrap();
        let ftpt = Footprint {
            version: 6,
            slots: vec![],
            areas: vec![Area {
                name: 9,
                priority: 0,
                flags: 6,
                points: vec![[0., 0.], [2., 0.], [2., 2.], [0., 2.]],
                intersection: 0,
                surface_type: 0,
                extra_mask: None,
                surface_attributes: 0,
                level_offset: 0,
                height: None,
                bounds: [0.; 4],
            }],
        };
        let state = FootprintState::created([None; 2], [Some(&ftpt), None]).unwrap();
        let mut saved = std::collections::HashMap::from([(17, ObjectFootprint::Loaded(state))]);
        let holds = |saved: &std::collections::HashMap<_, _>, point| {
            footprint_holds(&objects, saved, 17, point)
        };
        assert_eq!(holds(&saved, [1., 1.]), Ok(false));
        assert_eq!(holds(&saved, [11., 8.]), Ok(true));
        assert_eq!(holds(&saved, [12.001, 8.]), Ok(true));
        assert_eq!(holds(&saved, [12.002, 8.]), Ok(false));
        let Some(ObjectFootprint::Loaded(active)) = saved.get_mut(&17) else {
            unreachable!()
        };
        assert!(active.enable(9, false));
        assert_eq!(holds(&saved, [11., 8.]), Ok(false));
        saved.insert(17, ObjectFootprint::Unavailable);
        assert_eq!(holds(&saved, [11., 8.]), Err(Unsupported));
    }
}
