//! Passages of doors that were placed, moved or sold in play.

use super::{created_shapes::open_ground, edited_lots, *};
use crate::{
    footprints::FootprintState,
    object_factory::override_id,
    saved_native_reader::{
        add_object_to_managers, footprints::ObjectFootprint, motion::set_object_rotation,
        publish_object, remove_object_from_manager, set_object_hidden, set_object_position,
        stage_catalog_object, tool_edit, CatalogModel, DETACHED_POSITION,
    },
};
use oh_formats::footprint::{Area, Footprint};
use oh_world::native_objects::appearance::Appearance;

const DOOR_SLOTS: Tgi = Tgi {
    instance: 201,
    ..SLOTS
};
const HERE: [f32; 3] = [1.5, 5., 2.5];
const THERE: [f32; 3] = [4.5, 5., 1.5];

/// Routing slots at these places of the object.
fn slot_table(slots: &[(&str, [f32; 3])]) -> Vec<u8> {
    let mut chunk = b"RSLT".to_vec();
    chunk.extend(words(&[4, slots.len() as u32, 0, 0, 0, 0]));
    chunk.extend(words(
        &slots.iter().map(|s| override_id(s.0)).collect::<Vec<_>>(),
    ));
    chunk.extend(words(&vec![0; slots.len()]));
    for (_, [x, y, z]) in slots {
        let rows = [1., 0., 0., *x, 0., 1., 0., *y, 0., 0., 1., *z];
        chunk.extend(words(&rows.map(f32::to_bits)));
    }
    chunk.extend(words(&[0]));
    let kind = lot::RSLT_TYPE;
    let mut table = words(&[3, 1, 0, 0, 1, 1, 0, kind, 0, 44, chunk.len() as u32]);
    table.extend(chunk);
    table
}

fn with_doors(slots: &[(&str, [f32; 3])], run: impl FnOnce()) {
    let mut replaced = open_ground();
    replaced.push((DOOR_SLOTS, slot_table(slots)));
    let scene = Scene {
        generated: true,
        unshaped: true,
        replaced,
        ..Scene::default()
    };
    with_lot_scene([0., 5., 0., 0.], false, &scene, |_| {
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.lot_ids.insert(LOT);
            let routing = reader.routing.as_mut().unwrap();
            routing.set_footing(LOT, [6, 4], 0);
        }
        run();
    });
}

const SINGLE: [(&str, [f32; 3]); 2] = [
    ("RoutingSlot_Door0_Front", [0., 0., 0.5]),
    ("RoutingSlot_Door0_Rear", [0., 0., -0.5]),
];

/// A created object of this catalog record, still outside every lot.
fn created(catalog: Tgi) -> u64 {
    let model = CatalogModel {
        visual: None,
        slots: Some(Some(DOOR_SLOTS)),
        footprint: Some([None; 2]),
        has_transform: true,
        appearance: Appearance::from_catalog(true, true),
        steering: None,
        lighting: None,
    };
    let staged = stage_catalog_object(catalog, model, Default::default()).unwrap();
    assert!(publish_object(staged));
    let managed = add_object_to_managers(staged.guid, 0, DETACHED_POSITION, [0., 0., 1.]);
    assert_eq!(managed, 1);
    let area = Area {
        name: 0xB2,
        priority: 0,
        flags: 6,
        intersection: 0,
        surface_type: 1,
        extra_mask: None,
        surface_attributes: 0,
        level_offset: 0,
        height: None,
        bounds: [-0.4, -0.1, 0.4, 0.1],
        points: vec![[-0.4, -0.1], [0.4, -0.1], [0.4, 0.1], [-0.4, 0.1]],
    };
    let resource = Footprint {
        version: 6,
        areas: vec![area],
        slots: vec![],
    };
    let mut state = FootprintState::created([None; 2], [Some(&resource); 2]).unwrap();
    state.registered = true;
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let state = ObjectFootprint::Loaded(state);
    reader.footprints.insert(staged.guid, state);
    staged.guid
}

/// X and Z of the start and the end of each passage of the object.
fn passages(owner: u64) -> Vec<[f32; 4]> {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    assert!(
        reader.unimplemented.is_empty(),
        "{:?}",
        reader.unimplemented
    );
    let routing = reader.routing.as_ref().unwrap();
    assert!(routing.refused().is_empty(), "{:?}", routing.refused());
    let owned = routing.portals_for_owner(LOT, owner);
    owned
        .map(|p| {
            assert_eq!((p.cost, p.start.level, p.end.level), (1., 0, 0));
            let ends = [p.start.x, p.start.z, p.end.x, p.end.z];
            ends.map(|v| (v * 1000.).round() / 1000.)
        })
        .collect()
}

#[test]
fn a_door_has_its_passage_where_it_stands() {
    with_doors(&SINGLE, || {
        let door = created(DOOR_MODEL);
        assert_eq!(passages(door), [[0.; 4]; 0]);
        set_object_position(door, HERE);
        assert_eq!(passages(door), [[1.5, 3., 1.5, 2.]]);
        set_object_position(door, THERE);
        assert_eq!(passages(door), [[4.5, 2., 4.5, 1.]]);
        set_object_rotation(door, std::f32::consts::PI);
        assert_eq!(passages(door), [[4.5, 1., 4.5, 2.]]);
    });
}

/// TS3W takes an object out of the tile lists of its lot and puts it at
/// their end whenever its place is set, and a wall asks the first window.
#[test]
fn a_door_goes_to_the_end_of_its_tile_lists_whenever_its_place_is_set() {
    with_doors(&SINGLE, || {
        let [first, second] = [created(DOOR_MODEL), created(DOOR_MODEL)];
        let order = || {
            let readers = READERS.lock().unwrap();
            let listed = &readers.active.as_ref().unwrap().listed;
            listed[&first].cmp(&listed[&second])
        };
        set_object_position(first, HERE);
        set_object_position(second, THERE);
        assert!(order().is_lt());
        // The same place again counts, and so does a turn.
        set_object_position(first, HERE);
        assert!(order().is_gt());
        set_object_rotation(second, 0.);
        assert!(order().is_lt());
        let suspended = tool_edit::suspend(first);
        tool_edit::restore_suspended(suspended);
        assert!(order().is_gt());
    });
}

#[test]
fn a_double_door_has_two_passages_and_another_object_has_none() {
    let slots = [
        ("RoutingSlot_Door1_Rear", [0.5, 0., -0.5]),
        ("RoutingSlot_Door0_Front", [-0.5, 0., 0.5]),
        ("RoutingSlot_Door0_Rear", [-0.5, 0., -0.5]),
        ("RoutingSlot_Door1_Front", [0.5, 0., 0.5]),
        // Without a number two this pair is never reached.
        ("RoutingSlot_Door3_Front", [0., 0., 0.5]),
        ("RoutingSlot_Door3_Rear", [0., 0., -0.5]),
    ];
    with_doors(&slots, || {
        let [door, chair] = [created(DOOR_MODEL), created(MOVABLE_MODEL)];
        set_object_position(door, HERE);
        set_object_position(chair, THERE);
        assert_eq!(passages(door), [[1., 3., 1., 2.], [2., 3., 2., 2.]]);
        assert_eq!(passages(chair), [[0.; 4]; 0]);
    });
}

#[test]
fn a_door_that_leaves_its_lot_takes_its_passage_along() {
    with_doors(&SINGLE, || {
        let door = created(DOOR_MODEL);
        set_object_position(door, HERE);
        let placed = [[1.5, 3., 1.5, 2.]];
        assert_eq!(passages(door), placed);
        // Undone and redone, or sold and undone.
        for _ in 0..2 {
            let suspended = tool_edit::suspend(door);
            assert_eq!(passages(door), [[0.; 4]; 0]);
            tool_edit::restore_suspended(suspended);
            assert_eq!(passages(door), placed);
        }
        // Hiding the footprint does not take the object off the lot.
        set_object_hidden(door, 2);
        assert_eq!(passages(door), placed);
        set_object_hidden(door, 0);
        assert_eq!(passages(door), placed);
        remove_object_from_manager(door);
        assert_eq!(passages(door), [[0.; 4]; 0]);
    });
}

/// The table of this lot cannot be built, so loading leaves it alone.
#[test]
fn a_loaded_door_changes_nothing_on_a_lot_that_cannot_be_built() {
    with_doors(&SINGLE, || {
        let door = created(DOOR_MODEL);
        set_object_position(door, HERE);
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let routing = reader.routing.as_mut().unwrap();
            assert!(routing.remove_portals(LOT, door));
            reader.portal_edits.forget_lot(LOT);
        }
        let edited = edited_lots::rebuild_after(&[door]);
        assert_eq!(edited.refused, [LOT]);
        assert!(edited.doors.is_empty());
        assert_eq!(passages(door), [[0.; 4]; 0]);
    });
}

/// The script of a garage door adds the passages when it opens.
#[test]
fn a_closed_garage_door_has_no_passage() {
    with_doors(&SINGLE, || {
        let door = created(GARAGE_MODEL);
        set_object_position(door, HERE);
        assert_eq!(passages(door), [[0.; 4]; 0]);
        set_object_position(door, THERE);
        assert_eq!(passages(door), [[0.; 4]; 0]);
        let sold = tool_edit::suspend(door);
        tool_edit::restore_suspended(sold);
        assert_eq!(passages(door), [[0.; 4]; 0]);
    });
}
