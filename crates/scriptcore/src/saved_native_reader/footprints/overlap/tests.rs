use super::super::{extents::tests::object, ObjectFootprint};
use super::*;
use crate::saved_native_reader::{
    physics_bodies::{body, BodySource, BodyState},
    SavedNativeReader, SavedPlacedLocation, SavedSpatialShape, READERS, TEST_WORLD,
};
use oh_formats::footprint::{self, Footprint};
use oh_world::native_objects::{NativeObjects, NativeParent, SlotAttachment};

const POSE: NativeTransform = NativeTransform {
    position: [10., 3., 20.],
    rotation: [0., 0., 0., 1.],
    parent: None,
};

fn shape(level: i8, bounds: [f32; 4]) -> footprint::Area {
    footprint::Area {
        name: 7,
        priority: 0,
        flags: 0,
        points: vec![[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]],
        intersection: 0,
        surface_type: 0,
        extra_mask: None,
        surface_attributes: 0,
        level_offset: level,
        height: None,
        bounds,
    }
}

fn footprint(areas: Vec<footprint::Area>, slots: Vec<footprint::Area>) -> FootprintState {
    let ftpt = Footprint {
        version: 6,
        areas,
        slots,
    };
    FootprintState::created([None; 2], [Some(&ftpt); 2]).unwrap()
}

#[test]
fn broad_phase_reads_stored_bounds_and_uses_the_last_even_empty_offset() {
    let mut empty = shape(-3, [-100.; 4]);
    empty.points.clear();
    let mut other = shape(3, [-50.; 4]);
    other.name = 8;
    let state = footprint(vec![shape(0, [-4., -3., -2., -1.]), other], vec![empty]);
    let area = Area::new(&state, 7, POSE, -126, &[]).unwrap();
    assert_eq!(area.level, -129);
    assert_eq!(area.center, [8., 3., 18.5]);
    assert_eq!(area.radius, 2.5);
    assert!(area.contains(POSE.position, 0.));
    assert!(Area::new(&state, 0, POSE, 0, &[]).is_none());
    let only_slots = footprint(vec![], vec![shape(-3, [0.; 4])]);
    let mut blank = shape(0, [0.; 4]);
    blank.points.clear();
    assert!(Area::new(&footprint(vec![blank], vec![]), 7, POSE, 0, &[]).is_none());
    assert_eq!(
        Area::new(&only_slots, 7, POSE, i32::MAX, &[])
            .unwrap()
            .level,
        -3
    );
}

#[test]
fn only_positive_expansion_adds_the_edges_and_round_corners_in_owner_space() {
    let state = footprint(vec![], vec![shape(0, [-1., -1., 1., 1.])]);
    let area = Area::new(&state, 7, POSE, 0, &[]).unwrap();
    assert!(area.contains([9., 3., 20.], -1.));
    assert!(!area.contains([11., 3., 20.], 0.));
    assert!(!area.contains([11.125, 3., 20.], -0.125));
    assert!(area.contains([11.125, 3., 20.], 0.125));
    assert!(!area.contains([11.125, 3., 21.125], 0.125));
    let tilted = NativeTransform {
        rotation: [0.5; 4],
        ..POSE
    };
    let area = Area::new(&state, 7, tilted, 0, &[]).unwrap();
    assert!(area.contains([10., 3., 23.], 0.));
    assert!(!area.contains([10., 5., 20.], 0.));
}

#[test]
fn radius_includes_the_body_and_measures_both_capsule_heights() {
    let state = footprint(vec![shape(0, [0.; 4])], vec![]);
    let area = Area::new(&state, 7, POSE, 0, &[]).unwrap();
    let at = |position| BodyState {
        position,
        rotation: POSE.rotation,
        shown: true,
        visible_for_los: false,
    };
    let capsule = |p| body(BodySource::Human, at(p)).unwrap();
    assert_eq!(area.touches(&capsule([11.25, 3., 20.]), true), Some(true));
    assert_eq!(area.touches(&capsule([11.26, 3., 20.]), true), Some(false));
    assert_eq!(area.touches(&capsule([10., 1., 20.]), true), Some(true));
    assert_eq!(area.touches(&capsule([10., 4.5, 20.]), true), Some(false));
    let pet = body(
        BodySource::Species {
            centre: [0., 0.5, 0.],
            half: [0.25, 0., 0.],
        },
        at(POSE.position),
    )
    .unwrap();
    assert_eq!(area.touches(&pet, true), Some(false));
    assert!(area.contains([11.26, 3., 20.], 2.));
    assert!(!visits(&IndexNode(vec![0]), [2561., 3., 2000.], 1.));
    assert!(visits(&IndexNode(vec![0]), [2561., 3., 2000.], 1.01));
    assert!(!visits(&IndexNode(vec![0]), [2563., 3., 2564.], 5.));
}

#[test]
#[allow(unsafe_code)]
fn named_queries_keep_input_order_and_report_each_hit() -> anyhow::Result<()> {
    use super::super::contains;
    use std::ffi::c_void;
    extern "system" {
        fn CoTaskMemFree(block: *mut c_void);
    }
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut far = object(3);
    far.transform.as_mut().unwrap().position[0] = 20.;
    let mounted = SavedNativeReader::mount(
        NativeObjects::from_saved([object(1), object(2), far])?,
        [],
        vec![],
        42,
        vec![],
        [(
            1,
            SavedPlacedLocation {
                lot: 42,
                level: i32::MAX,
                room: None,
            },
        )]
        .into(),
        None,
    )?;
    {
        let mut readers = READERS.lock().unwrap();
        let state = footprint(
            vec![shape(1, [-1., -1., 1., 1.]), shape(2, [-1., -1., 1., 1.])],
            vec![],
        );
        readers
            .active
            .as_mut()
            .unwrap()
            .footprints
            .insert(1, ObjectFootprint::Loaded(state));
    }
    assert_eq!(contains::point(1, 7, [10., 80., 20.]), 1);
    assert_eq!(contains::point(1, 7, [12., 3., 20.]), 0);
    assert_eq!(contains::point(1, 8, POSE.position), 0);
    let mut ids = 3_i32.to_le_bytes().to_vec();
    ids.extend([2_u64, 3, 2].into_iter().flat_map(u64::to_le_bytes));
    let mut block: *mut c_void = std::ptr::null_mut();
    let out = (&mut block as *mut *mut c_void).cast::<c_void>();
    // SAFETY: ids is a packed, counted array and out points at a native pointer.
    unsafe {
        assert_eq!(contains::points(1, 8, ids.as_ptr().cast(), out), 0);
        assert!(block.is_null());
        assert_eq!(contains::points(1, 7, ids.as_ptr().cast(), out), 1);
        assert!(!block.is_null());
        let count = block.cast::<u32>().read();
        let actual =
            std::slice::from_raw_parts(block.cast::<u32>().add(1), count as usize).to_vec();
        CoTaskMemFree(block);
        assert_eq!(actual, [0, 0, 2, 2]);
    }
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn the_index_filters_by_sim_and_visibility_before_unordered_rejection() -> anyhow::Result<()> {
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut objects = vec![object(1)];
    let location = |level| SavedPlacedLocation {
        lot: 42,
        level,
        room: None,
    };
    let mut locations = std::collections::HashMap::from([(1, location(i32::MAX))]);
    for guid in 2..=9 {
        let mut sim = object(guid);
        sim.managed_record = Some(guid as u32);
        sim.spatial.sim = guid != 6;
        sim.spatial.model = guid == 6;
        sim.spatial.steering = guid == 6;
        sim.spatial.query_visible = guid != 5;
        sim.spatial.physics_visible_for_los = Some(false);
        if guid == 7 {
            sim.transform.as_mut().unwrap().position[1] = 10.;
        }
        if guid == 8 {
            sim.location = None;
        }
        if guid == 9 {
            sim.transform.as_mut().unwrap().position[0] += 1.125;
        }
        locations.insert(guid, location(if guid == 4 { 1 } else { 0 }));
        objects.push(sim);
    }
    locations.get_mut(&9).unwrap().lot = 43;
    let mounted = SavedNativeReader::mount(
        NativeObjects::from_saved(objects)?,
        [],
        vec![],
        42,
        vec![],
        locations,
        None,
    )?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        for guid in [2, 3, 4, 5, 7, 8, 9] {
            reader.spatial_shapes.insert(guid, SavedSpatialShape::Human);
        }
        let state = footprint(vec![shape(0, [-1., -1., 1., 1.])], vec![]);
        reader
            .footprints
            .insert(2, ObjectFootprint::Loaded(state.clone()));
        reader.footprints.insert(1, ObjectFootprint::Loaded(state));
    }
    let ids = |name, expansion| {
        let Lookup::Known(hits) = candidates(1, name, expansion) else {
            panic!("missing selection")
        };
        assert!(hits.uncertain.is_empty());
        hits.confirmed
    };
    assert!(ids(77, 1.).is_empty());
    assert_eq!(ids(7, 0.), [2, 3]);
    assert_eq!(ids(7, 0.125), [9, 2, 3]);
    let Lookup::Known(self_query) = candidates(2, 7, 0.) else {
        panic!("missing Sim owner")
    };
    assert_eq!(self_query.confirmed, [2, 3]);
    let mut tables =
        crate::simulator_table::SimulatorTables::after_pending_adds(mounted.handle(), &[2, 3])
            .unwrap();
    tables.add_created(9).unwrap();
    tables.destroy(2);
    crate::simulator_table::install(tables);
    assert_eq!(ids(7, 0.125), [9, 3]);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A Sim that moved in during play sits in a slot of the object asked about,
/// and another one stands beside it.
#[test]
fn a_sim_created_in_play_counts_at_the_slot_that_holds_it() -> anyhow::Result<()> {
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let sim = |guid| {
        let mut sim = object(guid);
        sim.managed_record = (guid == 2).then_some(guid as u32);
        sim.spatial.sim = true;
        sim.spatial.query_visible = true;
        sim.spatial.physics_visible_for_los = Some(false);
        sim
    };
    let mut chair = object(1);
    chair.spatial.slots = true;
    let mut world = NativeObjects::from_saved([chair, sim(2)])?;
    let mut sitting = sim(3);
    sitting.transform.as_mut().unwrap().position = [0.; 3];
    world.insert_dynamic(sitting)?;
    let parent = NativeParent {
        guid: 1,
        slot_hash: 7,
        flags: [1, 0],
    };
    let seat = [[1., 0., 0., 0.5], [0., 1., 0., 0.], [0., 0., 1., 0.]];
    assert_eq!(
        world.attach_to_slot(3, parent, seat, true),
        Some(SlotAttachment::Attached)
    );
    let location = || SavedPlacedLocation {
        lot: 42,
        level: 0,
        room: None,
    };
    let mounted = SavedNativeReader::mount(
        world,
        [],
        vec![],
        42,
        vec![],
        [1, 2, 3].map(|guid| (guid, location())).into(),
        None,
    )?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        for guid in [2, 3] {
            reader.spatial_shapes.insert(guid, SavedSpatialShape::Human);
        }
        reader.spatial_guids.push(3);
        let state = footprint(vec![shape(0, [-1., -1., 1., 1.])], vec![]);
        reader.footprints.insert(1, ObjectFootprint::Loaded(state));
    }
    let mut tables =
        crate::simulator_table::SimulatorTables::after_pending_adds(mounted.handle(), &[2])
            .unwrap();
    tables.add_created(3).unwrap();
    crate::simulator_table::install(tables);
    let Lookup::Known(mut hits) = candidates(1, 7, 0.) else {
        panic!("one Sim in a slot leaves the whole question open")
    };
    hits.confirmed.sort_unstable();
    assert_eq!(hits.confirmed, [2, 3]);
    assert!(hits.uncertain.is_empty());
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}
