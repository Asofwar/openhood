//! Sim-specific creation data is applied before the managed constructor runs.

use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{sim_presets, types};
use oh_world::native_objects::NativeSpatialComponents;

use super::{component_queries::SavedComponents, shape_for_flags, Reader, StagedObject, READERS};
use crate::{resources, sim_models};

/// Only components present on the catalog entry receive these properties.
pub(crate) struct CreatedSim {
    pub(crate) rig: Option<Tgi>,
    pub(crate) outfit: Option<Tgi>,
    pub(crate) animation: bool,
    pub(crate) steering: Option<u32>,
    pub(crate) model: bool,
    pub(crate) sacs: bool,
    pub(crate) physics: bool,
}

/// The original keeps an absent outfit's key and still creates the Sim, so
/// creation succeeds without one. The body is then the human capsule.
/// Steering takes its age and species from the rig, with or without an outfit.
/// A placeholder for a carried child or pet names neither: its Sim component
/// keeps an empty key and its Animation has no rig.
pub(crate) fn stage_sim(object: StagedObject, sim: CreatedSim) -> Result<()> {
    let Some(requested) = sim.outfit else {
        return stage_found(object, sim, None, None, resources::rig_steering_flags);
    };
    let found = resources::find_outfit(requested)?;
    let loaded = found
        .map(|key| {
            resources::with_outfit(key, |bytes| {
                let outfit = sim_presets::parse_simo(bytes)?;
                Ok((bytes.to_vec(), outfit.appearance.age_gender_species()))
            })
        })
        .transpose()?;
    stage_found(
        object,
        sim,
        Some(found.unwrap_or(requested)),
        loaded,
        resources::rig_steering_flags,
    )
}

/// `loaded` holds the outfit bytes and their age, gender and species flags;
/// `rig_flags` resolves the steering flags of a rig.
fn stage_found(
    object: StagedObject,
    sim: CreatedSim,
    outfit: Option<Tgi>,
    loaded: Option<(Vec<u8>, u32)>,
    rig_flags: impl FnOnce(Tgi) -> Result<u32, resources::SteeringRefusal>,
) -> Result<()> {
    let flags = loaded.as_ref().map(|(_, flags)| *flags);
    let rig = if sim.animation {
        let key = sim
            .rig
            .filter(|key| key.type_id != 0 || key.group != 0 || key.instance != 0)
            .or_else(|| flags.and_then(resources::outfit_rig));
        ensure!(
            key.is_some() || outfit.is_none(),
            "no rig for the created Sim"
        );
        if let Some(key) = key {
            ensure!(key.type_id == types::RIG, "invalid Sim rig {key}");
        }
        key
    } else {
        None
    };
    // Physics picks the body from the outfit and builds the capsule without one.
    let shape = if sim.physics {
        Some(shape_for_flags(flags).context("no spatial body for the created Sim")?)
    } else {
        None
    };

    let mut readers = READERS
        .lock()
        .map_err(|_| anyhow!("native reader lock was poisoned"))?;
    let reader = readers
        .active
        .as_mut()
        .filter(|reader| reader.handle == object.reader)
        .context("the Sim's world has changed")?;
    let guid = object.guid;
    ensure!(
        reader
            .dynamic
            .get(&guid)
            .is_some_and(|dynamic| !dynamic.published)
            && reader.world.handle_for_guid(guid) == Some(object.handle)
            && reader
                .components
                .get(&guid)
                .map_or(true, |c| *c == SavedComponents::from_catalog(false)),
        "the Sim is not a new reservation"
    );
    let components = NativeSpatialComponents {
        sim: true,
        model: sim.model,
        steering: sim.steering.is_some(),
        steering_kind: sim.steering.unwrap_or_default(),
        physics_visible_for_los: sim.physics.then_some(true),
        query_visible: true,
        ..Default::default()
    };
    ensure!(
        reader
            .world
            .configure_dynamic_sim(object.handle, components, sim.sacs),
        "cannot bind Sim components"
    );
    let bytes = loaded.map(|(bytes, _)| bytes);
    super::set_sim_flags(guid, bytes.as_deref().and_then(super::outfit_flags));
    // A Sim's Steering reads the row of the Animation component's rig, never the outfit.
    if sim.steering == Some(1) {
        super::set_steering_flags(guid, rig, rig_flags);
    }
    if sim.model {
        sim_models::add(
            reader.handle,
            sim_models::SavedSim {
                guid,
                outfit,
                bytes,
            },
        )?;
    }
    reader
        .components
        .insert(guid, SavedComponents::catalog_sim(outfit, sim.animation));
    if let Some(rig) = rig {
        reader.animation_rigs.insert(guid, (rig, false));
    }
    if let Some(shape) = shape {
        reader.spatial_shapes.insert(guid, shape);
    }
    reader.touch(guid);
    Ok(())
}

/// The reservation may have acquired tracks or drivers during managed construction.
pub(super) fn remove(reader: &mut Reader, guid: u64) {
    if reader.components.remove(&guid).is_none() {
        return;
    }
    reader.animation_rigs.remove(&guid);
    reader.spatial_shapes.remove(&guid);
    super::forget_sim_flags(guid);
    super::release_sacs_drivers(reader, guid);
    // Not only a Sim has a model here: Create a Sim shows a plain object.
    sim_models::forget(guid);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_native_reader as reader;
    use oh_assets::{character_assembly, AssetServer};
    use oh_world::native_objects::{appearance::Appearance, NativeObjects};
    use std::sync::{Arc, PoisonError};

    const OUTFIT: Tgi = Tgi {
        type_id: types::SIMO,
        group: 24,
        instance: 340,
    };
    const RIG: Tgi = Tgi {
        type_id: types::RIG,
        group: 81,
        instance: 97,
    };

    fn request() -> CreatedSim {
        CreatedSim {
            rig: Some(RIG),
            outfit: Some(OUTFIT),
            animation: true,
            steering: Some(1),
            model: true,
            sacs: true,
            physics: true,
        }
    }

    fn reserve() -> Result<StagedObject> {
        let catalog = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 33,
        };
        let visual = Tgi {
            type_id: types::VPXY,
            ..catalog
        };
        reader::stage_object(
            catalog,
            Some(visual),
            None,
            None,
            true,
            Appearance {
                model_source: Some(visual),
                ..Appearance::from_catalog(true, true)
            },
        )
    }

    #[test]
    fn created_outfit_reaches_the_frame_and_is_removed_on_rollback_or_destroy() -> Result<()> {
        let _world = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _models = sim_models::SERIAL
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let fixture = sim_models::tests::outfit_package(OUTFIT)?;
        let root = tempfile::tempdir()?;
        let package = root.path().join("parts.package");
        std::fs::write(&package, &fixture)?;
        let data = Arc::new(oh_dbpf::Package::from_bytes(fixture)?);
        let _mount = crate::save_resource_scope::mount_saved_world(data, None, None)?;
        let world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            Vec::new(),
            77,
            Vec::new(),
            Default::default(),
            None,
        )?;
        let owner = world.handle();
        let jobs = sim_models::begin(owner, [18]);
        let guids = || sim_models::snapshot(owner, |guid, _| Some(guid));

        let failed = reserve()?;
        let wrong = CreatedSim {
            rig: Some(OUTFIT),
            ..request()
        };
        assert!(stage_sim(failed, wrong).is_err());
        assert!(jobs.try_recv().is_err());
        reader::rollback_object(failed);
        let cancelled = reserve()?;
        stage_sim(cancelled, request())?;
        assert_eq!(reader::static_slot_rig(cancelled.guid), Some(RIG));
        assert_eq!(guids(), [18, cancelled.guid]);
        let staged = resources::with_outfit(OUTFIT, |bytes| Ok(reader::outfit_flags(bytes)))?;
        assert!(staged.is_some_and(|flags| flags != 0));
        // No Species Definitions table is mounted here to look the rig up in.
        assert_eq!(
            reader::steering_source(cancelled.guid),
            Err(resources::SteeringRefusal::SpeciesTable)
        );
        assert!(reader::steering_flags(cancelled.guid).is_err());
        reader::rollback_object(cancelled);
        assert_eq!(reader::steering_flags(cancelled.guid), Ok(0));
        assert_eq!(guids(), [18]);
        assert_eq!(reader::static_slot_rig(cancelled.guid), None);

        let outfit = Tgi {
            instance: 341,
            ..OUTFIT
        };
        let part = Tgi {
            type_id: types::CASP,
            group: 0,
            instance: 5,
        };
        crate::outfit_cache::tests::store_model_outfit(outfit, part)?;
        let key = resources::managed_key_bytes(Some(outfit));
        let handle = resources::sim_outfit_load(key);
        assert_ne!(handle, 0);
        resources::sim_outfit_free(handle);
        let actor = reserve()?;
        let guid = actor.guid;
        stage_sim(
            actor,
            CreatedSim {
                outfit: Some(outfit),
                ..request()
            },
        )?;
        // The pending model owns its snapshot even after explicit removal.
        assert_eq!(crate::outfit_cache::uncache(key), 1);
        reader::scene_entry::configure(
            actor,
            reader::scene_entry::Receivers {
                physics: request().physics,
                audio: false,
                effect: false,
                tree: false,
                allow_hiding: true,
                model_flags: 0,
                lite: None,
                stays_afar: false,
                sim_pose: false,
                realtime: false,
            },
        )?;
        assert_eq!(
            resources::managed_key(reader::component_queries::outfit(guid)),
            outfit
        );
        assert_eq!(reader::set_human_spatial(guid), 1);
        assert_eq!(reader::component_queries::has_animation(guid, 2), 0);
        assert!(reader::publish_object(actor));
        assert!(stage_sim(actor, request()).is_err());
        assert_eq!(guids(), [18, guid]);
        assert!(reader::sim_frame(23).unwrap().is_empty());
        let vfs = oh_vfs::Vfs::with_cache(
            vec![oh_vfs::Source::new(package, 0)],
            &root.path().join("idx"),
        )?;
        let mut server = AssetServer::new(vfs, 1, 1 << 20)?;
        character_assembly::register(&mut server)?;
        // Deliver even the cancelled work to check that a late completion is harmless.
        let queued = [jobs.try_recv()?.sim, jobs.try_recv()?.sim];
        assert!(queued.iter().all(|job| job.bytes.is_some()));
        assert_eq!(sim_models::assemble(&server, owner, &queued).built, 2);
        assert_eq!(guids(), [18, guid]);
        // The menu can render its own Sim before the world has a location for it.
        let private = reader::private_sim_frame(&[cancelled.guid, guid]).unwrap();
        assert_eq!(private.len(), 1);
        assert_eq!(private[0].guid, guid);
        assert_eq!(private[0].rig, Some(RIG));
        assert_eq!(private[0].world.unwrap()[3], [0.; 3]);
        assert!(matches!(private[0].state, sim_models::State::Built(_)));
        let position = [3., 4., 5.];
        assert_eq!(
            reader::add_object_to_managers(guid, 77, position, [0., 0., 1.]),
            1
        );
        reader::world_object_set_position(guid, reader::DETACHED_POSITION, 0);
        {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            assert!(!reader.spatial_guids.contains(&guid));
            assert!(reader.spatial_shapes.contains_key(&guid));
        }
        assert_eq!(
            reader::add_object_to_managers(guid, 77, position, [0., 0., 1.]),
            1
        );
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            assert!(reader.spatial_guids.contains(&guid));
            reader.locations.insert(
                guid,
                reader::SavedPlacedLocation {
                    lot: 23,
                    level: 2,
                    room: Some(1),
                },
            );
        }
        assert!(reader::sim_frame(23).unwrap().is_empty());
        let pump = || {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.world.advance_material_blends(0.);
            reader::report_unmanaged(reader);
            assert!(reader.scene_entries.is_empty());
            assert!(reader.unimplemented.is_empty());
        };
        pump();
        let nodes_handle = reader::sim_frame(23).unwrap()[0].handle;
        assert!(reader::scene_entry::frame(23).unwrap().is_empty());
        reader::add_object_to_scene(guid);
        pump();
        assert_eq!(reader::object_manager_id(guid), 77);
        let hide = |flags| {
            reader::set_object_hidden(guid, flags);
            let mut readers = READERS.lock().unwrap();
            readers
                .active
                .as_mut()
                .unwrap()
                .world
                .advance_material_blends(0.);
        };
        hide(1);
        assert!(reader::sim_frame(23).unwrap().is_empty());
        // A portrait asks for the Sim, wherever it is and whether it is seen.
        let portraits = reader::portrait_sims(&[guid, 99]).unwrap();
        assert_eq!(portraits.len(), 1);
        assert_eq!(portraits[0].handle, nodes_handle);
        assert!(matches!(portraits[0].state, sim_models::State::Built(_)));
        hide(0);
        let fade = |target, duration, seconds| {
            use oh_world::native_objects::appearance::Command;
            let command = Command::Opacity { target, duration };
            reader::update_appearance(guid, Some(command), "World_ObjectSetOpacity");
            let mut readers = READERS.lock().unwrap();
            let world = &mut readers.active.as_mut().unwrap().world;
            world.advance_material_blends(0.);
            world.advance_material_blends(seconds);
        };
        // The game hides an unwatched Sim at home by fading it out.
        fade(0., 1., 0.5);
        let opacity = || reader::sim_frame(23).unwrap()[0].opacity;
        assert!((opacity() - 0.5).abs() < 0.01);
        fade(1., 0., 0.);
        assert_eq!(opacity(), 1.);
        fade(0., 0., 0.);
        assert_eq!(opacity(), 0.);
        assert_eq!(reader::portrait_sims(&[guid]).unwrap().len(), 1);
        fade(1., 0., 0.);
        let nodes = reader::sim_frame(23).unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].rig, Some(RIG));
        assert_eq!(nodes[0].level, 2);
        assert_eq!(nodes[0].world.unwrap()[3], position);
        assert!(matches!(nodes[0].state, sim_models::State::Built(_)));
        // The ghost look goes along with every frame, both ways.
        assert_eq!(nodes[0].ghost, [0; 2]);
        reader::object_set_ghost_state(guid, 5, 0x2010);
        assert_eq!(reader::sim_frame(23).unwrap()[0].ghost, [5, 0x2010]);
        reader::object_set_ghost_state(guid, 0, 0x2010);
        assert_eq!(reader::sim_frame(23).unwrap()[0].ghost, [0, 0x2010]);
        // So do the occult looks, which the scripts add and take away.
        let occult = || reader::sim_frame(23).unwrap()[0].occult;
        let set = |kind| reader::set_visual_override(guid, kind, Some(None));
        assert_eq!(occult(), 0);
        for (kind, look) in [
            (2, crate::sim_frame::VAMPIRE),
            (4, crate::sim_frame::GENIE),
            (5, crate::sim_frame::WEREWOLF),
            (6, crate::sim_frame::ALIEN),
        ] {
            assert_eq!(set(kind), 1);
            assert_eq!(occult(), look);
            assert_eq!(set(0), 1);
            assert_eq!(occult(), 0);
        }
        // The heat vision of a vampire is no look of the Sim itself.
        assert_eq!(set(3), 1);
        assert_eq!(occult(), 0);
        assert_eq!(reader::destroy_dynamic(guid), Some(true));
        assert_eq!(guids(), [18]);
        assert!(reader::sim_frame(23).unwrap().is_empty());
        assert!(reader::private_sim_frame(&[guid]).unwrap().is_empty());
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        for id in [guid, cancelled.guid] {
            assert!(!reader.components.contains_key(&id));
            assert!(!reader.animation_rigs.contains_key(&id));
            assert!(!reader.spatial_shapes.contains_key(&id));
            assert!(!reader.spatial_guids.contains(&id));
        }
        Ok(())
    }

    /// The Sim component reads one property list, where the creation data
    /// comes before the OBJK.
    #[test]
    fn a_sim_takes_its_outfit_from_the_catalog_unless_the_creation_data_names_one() -> Result<()> {
        use crate::object_factory::tests::{create_entry, creation_data, objk_naming};
        let _world = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _models = sim_models::SERIAL
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let other = Tgi {
            instance: 341,
            ..OUTFIT
        };
        let package = oh_dbpf::Package::from_bytes(sim_models::tests::outfit_package(OUTFIT)?)?;
        let _mount = crate::save_resource_scope::mount_saved_world(package.into(), None, None)?;
        let world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            Vec::new(),
            77,
            Vec::new(),
            Default::default(),
            None,
        )?;
        let _jobs = sim_models::begin(world.handle(), []);
        let data = objk_naming(&[0x54CB_7EBB, 0x2270_6EFA], "simOutfitKey", OUTFIT);
        let part = Tgi {
            type_id: types::CASP,
            group: 0,
            instance: 5,
        };
        crate::outfit_cache::tests::store_model_outfit(other, part)?;
        for (creation, outfit) in [
            (Vec::new(), OUTFIT),
            (creation_data(&[("simOutfitKey", other)]), other),
        ] {
            let guid = create_entry(&data, &creation)?.context("no Sim")?;
            assert_eq!(
                resources::managed_key(reader::component_queries::outfit(guid)),
                outfit
            );
            assert!(!reader::can_get_proxy(guid, true));
            crate::object_factory::destroy(guid);
            assert_eq!(reader::object_is_valid(guid), 0);
        }
        assert!(world.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// The scripts put a carried child down through a placeholder: the entry of
    /// the Sim with another class and no key of an outfit or a rig.
    #[test]
    fn a_sim_entry_without_an_outfit_and_a_rig_still_makes_an_object() -> Result<()> {
        use crate::object_factory::tests::{create_entry, objk_naming};
        const ANIMATION: u32 = 0xEE17_C6AD;
        let _world = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _models = sim_models::SERIAL
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            Vec::new(),
            77,
            Vec::new(),
            Default::default(),
            None,
        )?;
        let _jobs = sim_models::begin(world.handle(), []);
        let data = objk_naming(&[0x54CB_7EBB, 0x2270_6EFA, ANIMATION], "otherKey", OUTFIT);
        let guid = create_entry(&data, &[])?.context("no placeholder")?;
        assert_eq!(
            resources::managed_key(reader::component_queries::outfit(guid)),
            Tgi {
                type_id: 0,
                group: 0,
                instance: 0
            }
        );
        assert_eq!(reader::static_slot_rig(guid), None);
        assert_eq!(reader::steering_flags(guid), Ok(0));
        crate::object_factory::destroy(guid);
        assert_eq!(reader::object_is_valid(guid), 0);
        assert!(world.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    fn a_sim_with_an_absent_outfit_gets_the_capsule_and_steers_by_its_rig() -> Result<()> {
        let _world = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _models = sim_models::SERIAL
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let world = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            Vec::new(),
            77,
            Vec::new(),
            Default::default(),
            None,
        )?;
        let jobs = sim_models::begin(world.handle(), []);
        let capsule = |guid| {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            (
                reader.spatial_shapes.get(&guid).copied(),
                reader::sim_shape(reader, guid),
            )
        };
        let human = Some(reader::SavedSpatialShape::Human);

        // Without an explicit rig the age and species that would choose one are unknown.
        let unrigged = reserve()?;
        let error = stage_found(
            unrigged,
            CreatedSim {
                rig: None,
                ..request()
            },
            Some(OUTFIT),
            None,
            |_| Ok(0x120),
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("no rig"), "{error:#}");
        reader::rollback_object(unrigged);

        let actor = reserve()?;
        let guid = actor.guid;
        stage_found(actor, request(), Some(OUTFIT), None, |rig| {
            assert_eq!(rig, RIG);
            Ok(0x110)
        })?;
        assert_eq!(
            resources::managed_key(reader::component_queries::outfit(guid)),
            OUTFIT
        );
        assert_eq!(reader::static_slot_rig(guid), Some(RIG));
        assert!(jobs.try_recv()?.sim.bytes.is_none());
        // Steering reads the rig; the body and the standing size read the
        // missing outfit, which gives the human capsule and point check.
        assert_eq!(reader::steering_flags(guid), Ok(0x110));
        assert_eq!(reader::steering_sides(guid), Ok(None));
        assert_eq!(capsule(guid), (human, human));
        assert_eq!(reader::set_human_spatial(guid), 1);
        reader::rollback_object(actor);
        assert_eq!(reader::steering_flags(guid), Ok(0));

        // Rows that share the rig but differ leave only steering unknown.
        let shared = reserve()?;
        let guid = shared.guid;
        stage_found(shared, request(), Some(OUTFIT), None, |_| {
            Err(resources::SteeringRefusal::SharedRig)
        })?;
        assert_eq!(
            reader::steering_source(guid),
            Err(resources::SteeringRefusal::SharedRig)
        );
        assert!(reader::steering_flags(guid).is_err());
        assert_eq!(reader::steering_sides(guid), Ok(None));
        assert_eq!(capsule(guid), (human, human));
        reader::route_avoidance::snorkel(guid, true);
        {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            assert_eq!(
                reader
                    .unimplemented
                    .get("RouteManager_SetAvoidanceFieldForSnorkeling"),
                Some(&1)
            );
        }
        reader::rollback_object(shared);

        // Without an Animation component the Steering component finds no rig.
        let still = reserve()?;
        let guid = still.guid;
        stage_found(
            still,
            CreatedSim {
                animation: false,
                ..request()
            },
            Some(OUTFIT),
            None,
            |_| unreachable!("no rig to read"),
        )?;
        assert_eq!(reader::steering_flags(guid), Ok(0));
        assert_eq!(capsule(guid), (human, human));
        reader::rollback_object(still);

        // With an outfit Steering still reads the rig, whatever age the outfit names.
        let elder = reserve()?;
        let guid = elder.guid;
        stage_found(
            elder,
            request(),
            Some(OUTFIT),
            Some((Vec::new(), 0x2140)),
            |rig| {
                assert_eq!(rig, RIG);
                Ok(0x120)
            },
        )?;
        assert_eq!(reader::steering_flags(guid), Ok(0x120));
        reader::rollback_object(elder);
        assert_eq!(reader::steering_flags(guid), Ok(0));

        // Only the Sim kind of Steering looks its rig up.
        let car = reserve()?;
        let guid = car.guid;
        stage_found(
            car,
            CreatedSim {
                steering: Some(2),
                ..request()
            },
            Some(OUTFIT),
            None,
            |_| unreachable!("not a Sim controller"),
        )?;
        assert_eq!(reader::steering_flags(guid), Ok(0));
        reader::rollback_object(car);
        Ok(())
    }

    #[test]
    fn a_created_boat_with_sim_steering_reads_its_rig() -> Result<()> {
        let _world = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let _mounted = reader::SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            Vec::new(),
            77,
            Vec::new(),
            Default::default(),
            None,
        )?;
        let catalog = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 34,
        };
        let stage = |steering, rig| {
            reader::stage_catalog_object(
                catalog,
                reader::CatalogModel {
                    visual: None,
                    slots: None,
                    footprint: None,
                    has_transform: true,
                    appearance: Appearance::from_catalog(false, false),
                    steering: Some(steering),
                    lighting: None,
                },
                reader::CatalogAnimation {
                    sacs: false,
                    animation_rig: Some(rig),
                },
            )
        };
        // The record holds the rig, not a settled zero: with no table mounted
        // here the flags are unknown, and a world save would refuse them.
        let boat = stage(1, Some(RIG))?;
        assert_eq!(
            reader::steering_source(boat.guid),
            Err(resources::SteeringRefusal::SpeciesTable)
        );
        // A clone copies the kind alone and never asks for the rig's row.
        let clone = reader::object_clone::Preview::new(boat.guid).context("clone the boat")?;
        {
            let readers = reader::READERS.lock().unwrap();
            let active = readers.active.as_ref().context("no mounted world")?;
            let state = active
                .world
                .handle_for_guid(clone.guid())
                .and_then(|handle| active.world.get(handle))
                .context("the clone is not in the world")?;
            assert!(state.spatial.steering);
            assert_eq!(state.spatial.steering_kind, 1);
            assert_eq!(active.animation_rigs[&clone.guid()].0, RIG);
        }
        assert_eq!(reader::steering_source(clone.guid()), Ok(0));
        drop(clone);
        reader::rollback_object(boat);
        assert_eq!(reader::steering_source(boat.guid), Ok(0));
        // Other kinds and an Animation component without a rig keep zero.
        for (steering, rig) in [(4, Some(RIG)), (1, None)] {
            let other = stage(steering, rig)?;
            assert_eq!(reader::steering_source(other.guid), Ok(0));
            reader::rollback_object(other);
        }
        Ok(())
    }

    #[test]
    fn saved_steering_keeps_its_flags_and_older_records_read_the_rig() {
        let _world = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        reader::set_saved_sim_flags([(1, Some(0x1520))].into());
        reader::set_saved_steering_flags([
            (1, Some(0x540), Some(RIG)),
            (2, None, Some(RIG)),
            (3, None, None),
        ]);
        // The saved word wins over both the outfit and the rig.
        assert_eq!(reader::steering_flags(1), Ok(0x540));
        // A record without the word asks the table, which is not mounted here.
        assert_eq!(
            reader::steering_source(2),
            Err(resources::SteeringRefusal::SpeciesTable)
        );
        assert_eq!(reader::steering_flags(3), Ok(0));
        assert_eq!(
            resources::SteeringRefusal::SpeciesTable.reason(),
            "species_table"
        );
        assert_eq!(resources::SteeringRefusal::SharedRig.reason(), "shared_rig");
        reader::set_saved_sim_flags(Default::default());
        assert_eq!(reader::steering_flags(1), Ok(0));
    }
}
