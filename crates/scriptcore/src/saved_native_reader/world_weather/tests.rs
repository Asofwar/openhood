use super::*;
use crate::{
    saved_lot_groups::SavedLotBinding,
    saved_native_reader::{SavedNativeReader, TEST_WORLD},
};
use oh_world::native_objects::NativeObjects;

#[test]
fn only_the_active_lot_can_keep_high_detail_in_imposter_mode() {
    let mut state = State {
        imposter: true,
        ..Default::default()
    };
    assert!(state.use_shell(10, Some(10), false));
    state.high_map_detail = true;
    assert!(!state.use_shell(10, Some(10), false));
    assert!(state.use_shell(11, Some(10), false));
    assert!(!state.use_shell(11, Some(10), true));
    assert!(state.use_shell(10, None, false));
}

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
    assert_eq!(
        lot_state::read(id, |l| l.weather.outside_override),
        Some(false)
    );
    refresh_visibility(id);
    assert_eq!(lot_state::read(id, |l| l.weather.outside_override), None);
    visibility(id, true, true);
    visibility(id, false, false);
    assert!(lot_state::read(id, |l| l.weather.hide_levels));
    assert_eq!(lot_state::read(id, |l| l.weather.outside_override), None);
    refresh_visibility(id);
    assert!(lot_state::read(id, |l| l.weather.hide_levels));
    highlight_color(id, [0.7; 3]);
    assert_eq!(lot_state::read(id, |l| l.weather.highlight), Some([0.7; 3]));
    highlight_color(id, [1., 1., 0.999]);
    assert_eq!(lot_state::read(id, |l| l.weather.highlight), None);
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
                    ..Default::default()
                },
                Room {
                    id: 5,
                    black_light: 1,
                    ..Default::default()
                },
                Room {
                    id: 9,
                    strobe: 1,
                    delay: 0.3,
                    ..Default::default()
                },
            ]
        );
        reader.room_markers.set(4, id, 4, 9);
        marker(reader, 3, 4, false);
        assert_eq!(reader.lot_state[&id].weather.strobes.get(&9), Some(&0.3));
        marker(reader, 4, 4, false);
        assert!(reader.lot_state[&id].weather.strobes.is_empty());
    });
    Ok(())
}

#[test]
fn rain_takes_the_ground_below_the_view_of_the_player() -> Result<()> {
    use crate::{saved_camera::SavedCameraView, saved_native_reader::camera};
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = NativeObjects::from_saved([])?;
    let _mount = SavedNativeReader::mount(world, [], vec![], 42, vec![], Default::default(), None)?;
    update(|reader| {
        reader.routing = Some(crate::saved_world_routing::routing_fixture(0, false));
    });
    let values = weather::with(|settings| settings.values());
    let ground = || {
        let readers = READERS.lock().unwrap();
        precipitation(readers.active.as_ref().unwrap(), &values).ground
    };
    // The scripts left their camera off the map.
    camera::set_position_and_target([-50., 9., 2.], [-50., 0., 0.]);
    assert_eq!(ground(), f32::MIN);
    let (eye, target) = ([3., 9., 2.], [3., 0., 0.]);
    camera::tests::publish(Some(SavedCameraView { eye, target }));
    let below = crate::saved_world_routing::routing_fixture(0, false)
        .heightmap
        .sample_height(eye[0], eye[2]);
    assert_eq!(Some(ground()), below);
    camera::tests::publish(None);
    assert_eq!(ground(), f32::MIN);
    Ok(())
}

#[test]
fn the_scene_learns_what_falls_and_how_hard() -> Result<()> {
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
    assert!(!snapshot(id)?.environment.precipitation.falls());
    let mut values = weather::with(|settings| settings.values());
    values[index::PRECIPITATION_TYPE] = 5.;
    values[index::PRECIPITATION_INTENSITY] = 0.25;
    assert!(weather::with(|settings| settings.set(&values)));
    let falling = snapshot(id)?.environment.precipitation;
    // Without a heightmap no layer of the rain counts as underground.
    assert_eq!(
        (falling.kind, falling.strength, falling.ground),
        (5, 0.25, f32::MIN)
    );
    // No world has told its sky yet, or the last one is still there.
    crate::clouds::read_sky(
        Default::default(),
        &crate::clouds::state_files(0, ""),
        |_| None,
        |_| None,
    );
    assert!(!snapshot(id)?.environment.haze.known());
    let ini = |name: &str| {
        let far = if name.contains("Clear") { 4500 } else { 1000 };
        let mut text = format!("[FogDistance1]\nstart=0\nend={far}\ntimeOfDay=12\n");
        for side in ["Dark", "Light"] {
            text += &format!("[Horizon{side}1]\nred=0\ngreen=0\nblue=255\ntimeOfDay=12\n");
        }
        Some(text.into_bytes())
    };
    crate::clouds::read_sky(
        Default::default(),
        &crate::clouds::state_files(0, ""),
        |_| None,
        ini,
    );
    crate::clouds::start([1., 0., 0., 0., 0.], 8.);
    values[index::PRECIPITATION_FOG] = 0.4;
    assert!(weather::with(|settings| settings.set(&values)));
    let rainy = snapshot(id)?.environment.haze;
    assert_eq!((rainy.distances[1], rainy.falling), (4500., 0.4));
    values[index::FOG] = 1.;
    assert!(weather::with(|settings| settings.set(&values)));
    assert_eq!(snapshot(id)?.environment.haze.distances[1], 1000.);
    weather::reset(0);
    let shown = snapshot(id)?.environment;
    assert!(!shown.precipitation.falls());
    // The water gets its colors as soon as the sky of the world has them.
    let day = |_: &str| {
        let tracks = [
            "WaterColor",
            "SunMoonColor",
            "HorizonDark",
            "HorizonLight",
            "SkyDark",
            "SkyLight",
            "SunMoonLight",
            "AmbientSkyTop",
            "AmbientSkyBottom",
        ];
        let track = |track| format!("[{track}1]\nred=51\ngreen=0\nblue=0\ntimeOfDay=12\n");
        let fog = "[FogDistance1]\nstart=0\nend=9\ntimeOfDay=12\n";
        Some((tracks.map(track).concat() + fog).into_bytes())
    };
    assert!(!snapshot(id)?.environment.water.known());
    crate::clouds::read_sky(
        Default::default(),
        &crate::clouds::state_files(0, ""),
        |_| None,
        day,
    );
    let water = snapshot(id)?.environment.water;
    assert!(water.known());
    assert_eq!(water.tint, [0.2, 0., 0.]);
    // So does everything else outdoors.
    let [now, next] = snapshot(id)?.environment.sky;
    assert_eq!((now.known, now.light), (1, [0.2, 0., 0.]));
    assert!(next.known == 1 && next.hour != now.hour);
    crate::clouds::read_sky(
        Default::default(),
        &crate::clouds::state_files(0, ""),
        |_| None,
        |_| None,
    );
    Ok(())
}

#[test]
fn a_world_takes_its_own_lighting_profile_when_it_loads() -> Result<()> {
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mount = SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        42,
        vec![],
        Default::default(),
        None,
    )?;
    let instance = crate::saved_native_reader::component_queries::localization_hash(
        &"LightingCommon".encode_utf16().collect::<Vec<_>>(),
    );
    let key = oh_dbpf::Tgi {
        type_id: 0x1f88_6ead,
        group: 0,
        instance,
    };
    let world = |ini: &str| -> Result<_> {
        let mut writer = oh_dbpf::PackageWriter::new();
        writer.add(key, ini.as_bytes(), false)?;
        Ok(oh_dbpf::Package::from_bytes(writer.finish()?)?)
    };
    let main = "[Lighting]\nSunlightScale=1.08\nAmbientProbeScale=0.77\n";
    let moon = "[Lighting1]\nSunlightScale=1.5\nAmbientProbeScale=0.70\n";
    // A new game has no saved world state.
    weather::reset(crate::lunar_cycle::starting_world_mode(None));
    load_profiles(mount.handle(), &world(&format!("{main}{moon}"))?, None);
    let settled = || {
        let mut scales = [0.; 2];
        update(|reader| {
            reader.presentation.advance(5.);
            let light = reader.presentation.lighting.current();
            scales = [light.sunlight, light.ambient];
        });
        scales
    };
    assert_eq!(settled(), [1.08, 0.77]);
    // The full moon of the scripts.
    lighting(1);
    assert_eq!(settled(), [1.5, 0.70]);
    lighting(0);
    assert_eq!(settled(), [1.08, 0.77]);
    // A world without a section for the full moon takes the built-in one.
    load_profiles(mount.handle(), &world(main)?, None);
    assert_eq!(settled(), [1.08, 0.77]);
    lighting(1);
    assert_eq!(settled(), [1.95, 0.30]);
    Ok(())
}
