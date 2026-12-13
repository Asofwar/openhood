use super::*;
use crate::saved_native_reader::{SavedNativeReader, READERS, TEST_WORLD};
use oh_world::native_objects::{
    vehicle::VehicleRouteUpdate, NativeObjectState, NativeObjects, NativeSpatialComponents,
};

#[test]
fn rear_offset_is_suppressed_after_direction_selection_only_on_an_attached_path() {
    let source = [3., -2., 0.5];
    let dimensions = |flags, options| Dimensions::new(source, flags, options);
    assert_eq!(dimensions(0, None).offsets, [3., -2.]);
    assert_eq!(dimensions(3, None).offsets, [3., -2.]);
    assert_eq!(dimensions(4, None).offsets, [-2., 3.]);
    assert_eq!(dimensions(4, Some(1 << 45)).offsets, [-2., 3.]);
    assert_eq!(dimensions(4, Some(1 << 44)).offsets, [-2., 0.]);
    assert_eq!(dimensions(0, Some(0)).offsets, [3., 0.]);
    assert_eq!(dimensions(7, Some(0)).radius, 0.5);
}

#[test]
fn simple_length_correction_uses_the_unreversed_rear_only_when_requested() {
    let mut animation = Animation::default();
    assert_eq!(animation.rear(), 0.);
    for flags in [0, 4] {
        for (options, expected) in [(None, 0.), (Some(0), 0.), (Some(1 << 45), -2.)] {
            animation.dimensions = Some(Dimensions::new([3., -2., 1.], flags, options));
            assert_eq!(animation.rear(), expected);
        }
    }
}

#[test]
fn bicycle_uses_live_steering_and_leaves_sacs_drivers_alone() {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let guid = 23;
    let mut world = NativeObjects::from_saved([NativeObjectState {
        guid,
        group: 13,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: None,
        spatial: NativeSpatialComponents {
            steering: true,
            steering_kind: 3,
            ..Default::default()
        },
        sacs: true,
        audio: false,
        lighting_dimmer: None,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        location: None,
        transform: None,
    }])
    .unwrap();
    world.update_vehicle_route(guid, VehicleRouteUpdate::Speed(6.25));
    world.update_vehicle_route(guid, VehicleRouteUpdate::Acceleration(3.75));
    let _mount =
        SavedNativeReader::mount(world, [], vec![], 13, vec![], Default::default(), None).unwrap();
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.sacs_drivers.insert(guid, vec![7, 11]);
    let mut state = Animation::default();
    assert_eq!(state.age_species(), 0);
    let spec = [0x0102_0304u32, 2, 0x2000, 0x400];
    let bytes = std::array::from_fn(|i| spec[i / 4].to_le_bytes()[i % 4]);
    assert_eq!(decode_spec(bytes), spec);
    apply(reader, guid, &mut state, bytes, 0, true, None).unwrap();
    assert_eq!(state.spec, spec);
    assert_eq!(state.age_species(), 0x402);
    assert_eq!(state.speed, 6.25);
    assert_eq!(state.acceleration, 3.75);
    reader
        .world
        .update_vehicle_route(guid, VehicleRouteUpdate::Speed(2.5));
    apply(reader, guid, &mut state, bytes, 7, false, Some(0)).unwrap();
    assert_eq!(state.speed, 2.5);
    set_body(reader, guid, false);
    clear_body(reader, guid);
    assert_eq!(animation_flags(reader, guid), None);
    assert_eq!(reader.sacs_drivers[&guid], [7, 11]);
    assert!(reader.runtime_drivers.is_empty());
    let previous = state.clone();
    assert_eq!(
        apply(reader, 0, &mut state, [0; 16], 0, false, None),
        Err(Unsupported)
    );
    assert_eq!(state, previous);
}
