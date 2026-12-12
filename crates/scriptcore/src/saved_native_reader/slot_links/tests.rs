use super::super::{
    detach_from_parent, parent_id, NativeLocation, NativeObjectState, NativeObjects,
    SavedNativeReader, SavedPlacedLocation, READERS, TEST_WORLD,
};
use oh_world::native_objects::{
    appearance::Appearance, NativeGroupFrame, NativeParent, NativeSpatialComponents,
    NativeTransform,
};

const FRAME: [[f32; 4]; 3] = [[1., 0., 0., 2.], [0., 1., 0., 1.], [0., 0., 1., 3.]];
const RIDER: u64 = 0x8000_0001_0000_0003;
const SEAT: u32 = 0x9012_0011;

fn object(guid: u64, parent: Option<u64>) -> NativeObjectState {
    NativeObjectState {
        guid,
        group: 42,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(NativeGroupFrame::default()),
        spatial: NativeSpatialComponents {
            slots: true,
            sim: guid == RIDER,
            ..Default::default()
        },
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        location: Some(NativeLocation {
            flags: 0,
            x: 0.,
            z: 0.,
            level: i32::MAX,
        }),
        transform: Some(NativeTransform {
            position: if parent.is_some() {
                [0.; 3]
            } else {
                [10., 1., 20.]
            },
            rotation: [0., 0., 0., 1.],
            parent: parent.map(|guid| NativeParent {
                guid,
                slot_hash: SEAT,
                flags: [1, 0],
            }),
        }),
    }
}

#[test]
fn detach_updates_script_queries_and_removes_inherited_state() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut world = NativeObjects::from_saved_with_slots(
        [
            object(1, None),
            object(RIDER, Some(1)),
            object(3, Some(RIDER)),
        ],
        [((1, SEAT), FRAME), ((RIDER, SEAT), FRAME)],
    )?;
    for id in [RIDER, 3] {
        world.restore_appearance(id, Appearance::from_catalog(true, true));
        assert!(world.restore_snow_reasons(id, false, true));
    }
    let locations = [RIDER, 3]
        .into_iter()
        .map(|id| {
            (
                id,
                SavedPlacedLocation {
                    lot: 17,
                    level: 2,
                    room: Some(4),
                },
            )
        })
        .collect();
    let mount = SavedNativeReader::mount(
        world,
        [],
        vec![],
        42,
        vec![],
        locations,
        #[cfg(native_stubs)]
        None,
    )?;
    assert_eq!(parent_id(RIDER), 1);
    #[cfg(native_stubs)]
    {
        assert_eq!(
            super::super::component_queries::contained_object(1, SEAT),
            RIDER
        );
        let readers = READERS.lock().unwrap();
        let world = &readers.active.as_ref().unwrap().world;
        assert_eq!(super::child_words(world, 1, SEAT), [3, 0x8000_0001]);
    }
    assert_eq!(detach_from_parent(RIDER), 1);
    assert_eq!(parent_id(RIDER), 0);
    assert_eq!(parent_id(3), RIDER);
    assert_eq!(detach_from_parent(1), 0);
    assert_eq!(detach_from_parent(RIDER), 0);
    #[cfg(native_stubs)]
    {
        assert_eq!(
            super::super::component_queries::contained_object(1, SEAT),
            0
        );
        assert!(super::children(1, SEAT).is_null());
    }
    {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        assert_eq!(reader.query_revision, 1);
        assert_eq!(
            reader.world.saved_world_transform(RIDER).unwrap().position,
            [12., 2., 23.]
        );
        for id in [RIDER, 3] {
            assert!(!reader.locations.contains_key(&id));
            assert_eq!(reader.world.snow_blocked(id), Some(false));
        }
    }
    assert!(mount.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn detached_owner_restores_its_own_lot_and_preserves_a_catalog_snow_block() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut owner = object(2, Some(1));
    owner.group = 17;
    owner.location.as_mut().unwrap().level = 3;
    let mut world = NativeObjects::from_saved_with_slots(
        [object(1, None), owner, object(3, Some(2))],
        [((1, SEAT), FRAME), ((2, SEAT), FRAME)],
    )?;
    for id in [2, 3] {
        world.restore_appearance(id, Appearance::from_catalog(true, true));
        assert!(world.restore_snow_reasons(id, id == 2, true));
    }
    let _mount = SavedNativeReader::mount(
        world,
        [],
        vec![],
        42,
        vec![super::super::SavedLotBinding {
            id: 17,
            editable: 1,
            reserved: 0,
        }],
        Default::default(),
        #[cfg(native_stubs)]
        None,
    )?;
    assert_eq!(detach_from_parent(2), 1);
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    for id in [2, 3] {
        let placed = &reader.locations[&id];
        assert_eq!((placed.lot, placed.level), (17, 3));
        assert_eq!(reader.world.snow_blocked(id), Some(true));
    }
    Ok(())
}

#[cfg(native_stubs)]
#[test]
#[ignore = "requires the installed bicycle slot table"]
fn installed_bicycle_seat_has_a_resolved_static_pose() -> anyhow::Result<()> {
    use anyhow::Context;
    use oh_formats::lot;
    use oh_vfs::{GameInstall, Vfs};
    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
    let installation = GameInstall::discover(std::path::Path::new(&root))?;
    let vfs = Vfs::new(installation.sources().to_vec())?;
    let key = oh_dbpf::Tgi {
        type_id: lot::RSLT_TYPE,
        group: 0,
        instance: 0xe7a0_639c_d737_0b8b,
    };
    let slot = 0xa820_f8a7;
    let bytes = vfs.read(&vfs.get(&key).context("missing RSLT")?)?;
    let frame = lot::parse_slot_table(&bytes)?
        .static_placement_matrix(slot)
        .context("unresolved bicycle slot")?;
    let mut rider = object(RIDER, Some(1));
    rider
        .transform
        .as_mut()
        .unwrap()
        .parent
        .as_mut()
        .unwrap()
        .slot_hash = slot;
    let mut world =
        NativeObjects::from_saved_with_slots([object(1, None), rider], [((1, slot), frame)])?;
    let pose = world
        .saved_world_transform(RIDER)
        .context("missing rider pose")?;
    assert_eq!(world.detach_from_parent(RIDER), Some(true));
    assert_eq!(world.saved_world_transform(RIDER), Some(pose));
    Ok(())
}
