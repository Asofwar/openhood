use super::*;
use crate::{
    saved_lot_groups::SavedLotBinding,
    saved_native_reader::{SavedNativeReader, TEST_WORLD},
};
use oh_world::native_objects::NativeObjects;

#[test]
fn roof_lights_visibility_and_mode_are_scoped_to_the_world() -> Result<()> {
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let id = (1 << 48) | 3;
    let mount = SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        42,
        vec![SavedLotBinding {
            id,
            editable: 1,
            reserved: 0,
        }],
        Default::default(),
        None,
    )?;
    holiday_lights(3, 1, 1, 2, [1.; 3]);
    assert_eq!(holiday_enabled(3), 0);
    holiday_lights(id, 1, 0, 0x102, [1., 0.5, 0.]);
    assert_eq!(holiday_enabled(id), 1);
    let lights = lot_state::read(id, |l| l.weather.lights);
    assert_eq!(lights.style, 2);
    assert_eq!(lights.rgb, [255, 128, 0]);
    visibility(id, false, true);
    assert_eq!(lot_state::read(id, |l| l.weather.hidden), [false, true]);
    refresh_visibility(id);
    assert_eq!(lot_state::read(id, |l| l.weather.hidden), [false, false]);
    regenerate(3);
    update(|r| assert!(r.presentation.imposter));
    regenerate(id);
    assert_eq!(lot_state::read(id, |l| l.weather.shell_revision), 1);
    holiday_lights(id, 0, 1, 0, [0.; 3]);
    assert_eq!(holiday_enabled(id), 0);
    drop(mount);
    assert_eq!(lot_state::read(id, |l| l.weather.shell_revision), 0);
    Ok(())
}

#[test]
fn strobe_rooms_do_not_inherit_fog_or_black_light_delays() -> Result<()> {
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let id = 7;
    let _mount = SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        42,
        vec![SavedLotBinding {
            id,
            editable: 1,
            reserved: 0,
        }],
        Default::default(),
        None,
    )?;
    update(|reader| {
        reader.room_markers.set(0, id, 1, 3);
        reader.room_markers.set(2, id, 2, 5);
        reader.room_markers.set(4, id, 3, 9);
    });
    strobe(id, 3, 7.);
    strobe(id, 5, 8.);
    strobe(id, 9, 0.3);
    update(|reader| {
        let lot = &reader.lot_state[&id].weather;
        assert_eq!(lot.strobes.len(), 1);
        assert_eq!(
            rooms(reader, id, lot),
            [
                Room {
                    id: 3,
                    fog: 1,
                    strobe: 0,
                    delay: 0.
                },
                Room {
                    id: 9,
                    fog: 0,
                    strobe: 1,
                    delay: 0.3
                },
            ]
        );
        marker(reader, 3, 4, false);
        assert!(reader.lot_state[&id].weather.strobes.is_empty());
    });
    Ok(())
}
