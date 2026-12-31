//! Places the objects of an installed world for a game without a save.
//!
//! [`stage`] takes the same steps as [`super::stage_native_world`]. [`start`]
//! then hands the world to the scripts.

use std::sync::Arc;

use oh_world::native_objects::{NativeObjectState, NEW_SCRIPT_RECORD};

use super::*;
use crate::saved_world_objects::{
    deferred_scripts::{self, FollowedCatalog},
    new_world,
};

/// A script that the game creates by its class.
pub(crate) struct NewScript {
    pub(crate) guid: u64,
    pub(crate) class: Box<str>,
    /// How many objects before it bind to a record.
    pub(crate) bindings_before: usize,
}

pub(crate) struct PlacedWorld {
    pub(crate) reader: SavedNativeReader,
    /// Containers besides the lots and the global layer.
    pub(crate) layers: Vec<u64>,
    /// Objects whose script the game creates, in load order.
    pub(crate) to_create: Vec<NewScript>,
    /// Objects with a Script component but no class and no record.
    pub(crate) without_class: usize,
    /// Containers of the file that no manager list names.
    pub(crate) unlisted: usize,
    /// Objects with a known lot, level and room grid.
    pub(crate) located: usize,
    /// What the running scene and the lots ask for later.
    pub(crate) objects: Vec<SavedWorldObject>,
    /// The native objects of all containers in one table, for a save.
    pub(crate) natives: Result<Vec<u8>>,
}

/// The files of a world that [`stage`] does not read.
pub(crate) struct WorldFacts {
    pub(crate) file_name: String,
    pub(crate) identity: crate::world_name::WorldIdentity,
    pub(crate) title: Option<Arc<[u16]>>,
    pub(crate) sky_times: crate::sky_time::SkyTimes,
}

/// What the first save of a new game needs besides the running world.
pub(super) struct FirstSave {
    /// The name of the world in a save: that of the installed file and its number.
    pub(super) file: String,
    /// The native table that the numbers of the running objects count in.
    pub(super) natives: Result<Vec<u8>>,
}

/// The original adds the number of the world to the name of its file.
fn saved_file_name(path: &Path, identity: crate::world_name::WorldIdentity) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    format!("{stem}_0x{:08x}.nhd", identity.name)
}

/// Runs the first start of the placed world. Its resources stay mounted while
/// the game runs in it.
pub(crate) fn start(
    path: &Path,
    package: Arc<oh_dbpf::Package>,
    facts: WorldFacts,
    graph: Vec<u8>,
    placed: PlacedWorld,
) -> Result<()> {
    let PlacedWorld {
        reader,
        layers,
        to_create,
        objects,
        natives,
        ..
    } = placed;
    let first_save = FirstSave {
        file: saved_file_name(path, facts.identity),
        natives,
    };
    let handle = reader.handle();
    start_sky(
        &package,
        None,
        path.file_stem().and_then(|name| name.to_str()),
    );
    start_sims(handle, &package, &objects);
    drop(objects);
    let stream = SaveStream::open(graph)
        .map_err(|status| anyhow!("could not open the stream of the script objects ({status})"))?;
    let identity = Some(facts.identity);
    let mount =
        save_resource_scope::mount_saved_world(package.clone(), identity, Some(facts.sky_times))?;
    mount.start_from_world(&package);
    save_resource_scope::set_file_name(Some(facts.file_name));
    save_resource_scope::set_world_name_key(facts.title);
    crate::saved_native_reader::camera::flight::load(handle, &package, None);
    crate::saved_native_reader::world_weather::load_profiles(handle, &package, None);
    crate::saved_native_reader::lot_state::tuning::load(handle, &package, None);
    if let Err(error) = reader.initialize_grid(&package, identity) {
        let _ = writeln!(
            io::stderr().lock(),
            "Water routing of the new game unavailable: {error:#}"
        );
    }
    reader.shape_decks();
    // No world lock is held across managed reentry.
    let status = save_stream_bridge::read_new_game(&stream, &reader, &layers, &to_create)?;
    let managed = (status == save_stream_bridge::WORLD_PREPARED).then(|| ManagedSaveLease(handle));
    let mut verification = verify_managed_load(&reader, status);
    if status == save_stream_bridge::WORLD_PREPARED && save_stream_bridge::oh_live_continue() == 1 {
        // A scouting run names every refusal, so the first one does not end it.
        if let Err(error) = std::mem::replace(&mut verification, Ok(())) {
            let _ = writeln!(io::stderr().lock(), "LIVE_CONTINUE {error:#}");
        }
    }
    let Some(managed) = managed else {
        verification?;
        bail!("the scripts of the world did not start");
    };
    *PREPARED_SAVE.lock().unwrap_or_else(PoisonError::into_inner) = Some(PreparedSave {
        source: path.to_owned(),
        household_lot: 0,
        managed,
        reader,
        objn_substitutions: None,
        first_save: Some(first_save),
        _resources: mount,
    });
    if let Err(error) = verification {
        ensure!(
            unload_prepared_world(handle),
            "{error:#}, and the world still awaits its unload"
        );
        return Err(error);
    }
    Ok(())
}

/// Whether a world is still loaded, so another one cannot start.
pub(crate) fn world_is_prepared() -> bool {
    PREPARED_SAVE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some()
}

pub(crate) fn stage(
    package: &oh_dbpf::Package,
    name: Option<&str>,
    graph: &save_objects::SavedObjects<'_>,
) -> Result<PlacedWorld> {
    let mut placed = new_world::read(package, graph)?;
    let signatures = resource_substitutions::player_signatures()
        .context("read the installed catalog signatures")?;
    let substitutions = resource_substitutions::audit(
        &placed.substitution_requests,
        package,
        resources::player_vfs()?,
        signatures,
    )
    .context("check the installed catalog signatures")?;
    resource_substitutions::substitute(&mut placed.objects, &substitutions);
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tChecked the products of a new game ({} direct, {} refreshed, {} substitutions, {} unresolved)",
        substitutions.matching_signatures,
        substitutions.refreshed_catalogs,
        substitutions.substitutions.len(),
        substitutions.unresolved
    );
    let FollowedCatalog {
        unchanged,
        renamed,
        dropped,
        unresolved,
    } = deferred_scripts::follow_catalog(
        &mut placed,
        package,
        resources::player_vfs()?,
        signatures,
    );
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tChecked the script classes of a new game ({unchanged} unchanged, {renamed} with another class, {dropped} without a script in the catalog, {unresolved} unresolved)"
    );

    // The original reads a record of a world as it reads one of a save, so the
    // list of the record and its signatures decide here as well.
    let animation = refreshed_animation::resolve(
        &mut placed.objects,
        signatures,
        deferred_scripts::catalog_reader(package, resources::player_vfs()?),
    );
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tChecked the Animation components of a new game ({animation})"
    );

    let mut described = DescribedLots::read(package)?;
    let removed = &placed.unlisted;
    described.ids.retain(|id| !removed.contains(id));
    described.frames.retain(|id, _| !removed.contains(id));
    described.footprints.retain(|id, _| !removed.contains(id));
    ensure!(
        placed.lot_added.len() == described.ids.len()
            && placed.lot_added.iter().all(|id| described.ids.contains(id)),
        "the lot list of the world and its lot descriptions disagree"
    );
    if let Some((id, _)) = described.frames.iter().find(|(_, frame)| frame.is_none()) {
        bail!("the description of lot {id:016X} cannot be read");
    }
    let lots = placed
        .lot_added
        .iter()
        .map(|&id| SavedLotBinding {
            id,
            editable: 1,
            reserved: 0,
        })
        .collect();

    let to_create = scripts_to_create(&placed);
    // A save names the class that the game creates, not the one of the file.
    for script in &placed.scripts {
        placed.objects[script.object].script_class = script.class.as_deref().map(Into::into);
    }
    let mut states = native_states(&placed.objects, &placed.frames, &described.frames)?;
    expect_scripts(&mut states, &to_create);
    clear_street_places(&mut states, placed.global_group, &described.footprints);
    follow_sims(&mut states, &described.footprints);
    free_lost_children(&mut states, slot_table);
    let water = sea_from(
        &states,
        SavedWorldRouting::saved_sea_level(package, package)?,
    );
    let slots = saved_static_slots(&placed.objects, &water, slot_table, saved_resting_bone);
    let mut world = NativeObjects::from_saved_with_links(states, slots)?;
    restore_components(&mut world, &placed.objects);

    let routing = SavedWorldRouting::open_without(package, package, name, &placed.objects, removed)
        .context("read the world routing")?;
    let planted = planted_depths(&placed.objects);
    let (locations, unplaced) = saved_placed_locations(
        package,
        &world,
        placed.global_group,
        &described.footprints,
        |saved| fits_saved_level(&routing, package, &planted, saved),
    );
    trace_unplaced(&world, &described.footprints, &unplaced);
    let mut checks = std::collections::BTreeMap::new();
    for (_, check) in &unplaced {
        *checks.entry(check).or_insert(0) += 1;
    }
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tObjects of a new game without a place, by check {checks:?}"
    );

    trace_levels(package, &world, &locations, planted);

    // A lamp of the street has a place of its own without a lot.
    let located = locations.values().filter(|place| place.lot != 0).count();

    let owners = saved_world_objects::driver_owners(&placed.objects);
    let mut payloads = Vec::new();
    for natives in placed.natives() {
        let (first, table) = natives?;
        payloads.extend(saved_native_payloads::stage_container(
            &table, first, &world, &owners,
        )?);
    }

    let reader = SavedNativeReader::mount(
        world,
        placed.script_bindings(),
        payloads,
        placed.global_group,
        lots,
        locations,
        Some(routing),
    )?;
    set_visual_bindings(&reader, &placed.objects, signatures)?;
    set_component_records(&reader, &placed.objects)?;
    reader.set_footprints(saved_footprints(&placed.objects))?;
    reader.set_refreshed_lots(refreshed_lots(
        &placed.group_signatures,
        Some(signatures),
        Some(&substitutions),
    ))?;

    let natives = placed.joined_natives();
    let unlisted = placed.unlisted.len();
    let without_class = placed.scripts.iter().filter(|s| s.class.is_none()).count();
    Ok(PlacedWorld {
        reader,
        layers: placed.layers,
        objects: placed.objects,
        natives,
        to_create,
        without_class,
        unlisted,
        located,
    })
}

/// Marks the objects whose script the game makes later as scripted from the start.
pub(crate) fn expect_scripts(states: &mut [NativeObjectState], scripts: &[NewScript]) {
    let created: std::collections::HashSet<_> = scripts.iter().map(|new| new.guid).collect();
    for state in states.iter_mut().filter(|s| created.contains(&s.guid)) {
        state.managed_record = Some(NEW_SCRIPT_RECORD);
    }
}

/// The scripts that the game creates, each with its place among the restored.
pub(crate) fn scripts_to_create(placed: &new_world::NewWorldObjects) -> Vec<NewScript> {
    let (mut counted, mut bindings_before) = (0, 0);
    placed
        .scripts
        .iter()
        .filter_map(|script| {
            let class = script.class.clone()?;
            bindings_before += placed.objects[counted..script.object]
                .iter()
                .filter(|object| object.script.is_some())
                .count();
            counted = script.object;
            Some(NewScript {
                guid: placed.objects[script.object].guid,
                class,
                bindings_before,
            })
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::saved_native_reader::component_queries;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_saved_world_has_the_number_of_the_town_in_its_name() {
        let identity = |name| crate::world_name::WorldIdentity {
            name,
            world_type: 0,
        };
        let name = |path: &str, number| saved_file_name(Path::new(path), identity(number));
        let town = name("Worlds/Sunset Valley.world", 0x0859_db3c);
        assert_eq!(town, "Sunset Valley_0x0859db3c.nhd");
        assert_eq!(name("My.Town.world", 0), "My.Town_0x00000000.nhd");
    }

    pub(crate) fn worlds(directory: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
        for entry in std::fs::read_dir(directory)? {
            let path = entry?.path();
            if path.is_dir() {
                worlds(&path, found)?;
            } else if path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("world"))
            {
                found.push(path);
            }
        }
        Ok(())
    }

    /// Prints one line per world. Set `OPENHOOD_TEST_WORLD` to part of a file
    /// name to place only those.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_USER_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn every_installed_world_is_placed_for_a_new_game() -> Result<()> {
        let _guard = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        resources::configure_for_tests()?;
        let folder = |name| std::env::var_os(name).map(PathBuf::from).context(name);
        let mut paths = Vec::new();
        worlds(&folder("OPENHOOD_GAME_DIR")?, &mut paths)?;
        worlds(
            &folder("OPENHOOD_USER_DIR")?.join("InstalledWorlds"),
            &mut paths,
        )?;
        paths.sort();
        let only = std::env::var("OPENHOOD_TEST_WORLD").unwrap_or_default();
        let (mut placed, mut refused) = (0, Vec::new());
        for path in paths {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            if !name.contains(&only) {
                continue;
            }
            let package = oh_dbpf::Package::open(&path)?;
            let key = crate::save_slot::SAVE_OBJECTS_KEY;
            let entry = package.entries().iter().find(|entry| entry.tgi == key);
            let bytes = package.read(entry.context("no script graph")?)?;
            let world = match stage(&package, Some(&name), &save_objects::parse(&bytes)?) {
                Ok(world) => world,
                Err(error) => {
                    refused.push(format!("{name}: {error:#}"));
                    continue;
                }
            };
            let mounted = Arc::new(oh_dbpf::Package::open(&path)?);
            let identity = Some(crate::world_name::for_world(&mounted, &name)?);
            let _mount = save_resource_scope::mount_saved_world(mounted.clone(), identity, None)?;
            // Without the grid every route of the world is refused.
            let grid = world.reader.initialize_grid(&mounted, identity);
            grid.with_context(|| format!("water routes of {name}"))?;
            world.reader.shape_decks();
            // The stairs of a test world have other areas than words.
            let unknown = crate::saved_native_reader::placement::tests::unanswered_areas();
            let stairs = 0x6C11_0021_FBCB_6AC0;
            assert!(
                unknown.iter().all(|&id| id == stairs),
                "{name} {unknown:X?}"
            );
            let [present, absent, unknown] = component_queries::count_animations();
            assert_eq!(present + absent + unknown, world.reader.object_count());
            println!(
                "PLACED\t{name}\t{} lots\t{} objects\t{} located\t{} restored\t{} to create\t{} without class\t{} unlisted\tAnimation {present} present {absent} absent {unknown} unknown",
                world.reader.lots().len(),
                world.reader.object_count(),
                world.located,
                world.reader.bindings().len(),
                world.to_create.len(),
                world.without_class,
                world.unlisted
            );
            // Two objects of Moonlight Falls name a catalog object that neither
            // the world nor the installation has.
            let undecided = if name == "Moonlight Falls" { 2 } else { 0 };
            assert_eq!(unknown, undecided, "{name}");
            // Counted before by a separate reading of the file.
            let known = match &*name {
                "SWE7UniversityTest" => Some((19, 1602)),
                "GPE8_Future" => Some((31, 1499)),
                "Sunset Valley" => Some((92, 10522)),
                "AppaloosaPlains" => Some((69, 9589)),
                _ => None,
            };
            // A plant that the file keeps on the ground, with a shape in the
            // basement. It stands 0.19 metres deep.
            if name == "AppaloosaPlains" {
                let level = crate::saved_native_reader::object_level(0x08F3_0042_C86D_7480);
                assert_eq!(level, 0);
            }
            if let Some(known) = known {
                let counts = (world.reader.lots().len(), world.reader.object_count());
                assert_eq!(counts, known, "{name}");
            }
            placed += 1;
        }
        ensure!(placed > 0 && refused.is_empty(), "refused: {refused:#?}");
        Ok(())
    }

    /// A car of the traffic leaves from any point of the streets to a hidden
    /// place 100 m away. Some streets run through a lot. Set
    /// `OPENHOOD_TEST_WORLD` as above.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_USER_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn a_car_finds_a_street_in_every_installed_world() -> Result<()> {
        use crate::saved_native_reader::offscreen_road;
        const OBJD: u32 = 0x319E_4F1D;
        let _guard = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        resources::configure_for_tests()?;
        let folder = |name| std::env::var_os(name).map(PathBuf::from).context(name);
        let mut paths = Vec::new();
        worlds(&folder("OPENHOOD_GAME_DIR")?, &mut paths)?;
        worlds(
            &folder("OPENHOOD_USER_DIR")?.join("InstalledWorlds"),
            &mut paths,
        )?;
        paths.sort();
        let only = std::env::var("OPENHOOD_TEST_WORLD").unwrap_or_default();
        let sedan = resources::guid_by_name(Some("CarServiceSedan"));
        let sedan = resources::player_vfs()?.instance_matches(OBJD, sedan);
        let sedan = sedan.first().context("no service car")?.tgi();
        let (mut searched, mut refused) = (0, Vec::new());
        for path in paths {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            if !name.contains(&only) {
                continue;
            }
            let package = Arc::new(oh_dbpf::Package::open(&path)?);
            let key = crate::save_slot::SAVE_OBJECTS_KEY;
            let entry = package.entries().iter().find(|entry| entry.tgi == key);
            let bytes = package.read(entry.context("no script graph")?)?;
            let world = stage(&package, Some(&name), &save_objects::parse(&bytes)?)?;
            let identity = Some(crate::world_name::for_world(&package, &name)?);
            let _mount = save_resource_scope::mount_saved_world(package.clone(), identity, None)?;
            world.reader.initialize_grid(&package, identity)?;
            world.reader.shape_decks();
            let car = crate::object_factory::create_without_script(sedan).context("no car")?;
            let (mut found, mut nowhere, mut on_lots) = (0, 0, 0);
            for at in offscreen_road::street_points() {
                match offscreen_road::object_place(car, at, 0, 100.) {
                    Some(Some(place)) => {
                        found += 1;
                        on_lots += usize::from(offscreen_road::inside_a_lot(place));
                    }
                    Some(None) => nowhere += 1,
                    None => refused.push(format!("{name}: {at:?}")),
                }
            }
            println!(
                "STREETS\t{name}\t{found} found\t{on_lots} on lots\t{nowhere} without a place"
            );
            ensure!(found > 0 || nowhere == 0, "{name}: no place at all");
            searched += found + nowhere;
        }
        ensure!(searched > 0 && refused.is_empty(), "refused: {refused:#?}");
        Ok(())
    }

    /// The fog emitters of the diving lots are saved in the state that hides
    /// their marker ball. The script selects the same state at startup. The
    /// plate of a tombstone is saved with the picture of a death by fire.
    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with Island Paradise"]
    fn the_saved_looks_of_isla_paradiso_are_drawn() -> Result<()> {
        use crate::saved_native_reader::{self as reader, scene_entry};
        const EMITTER: u64 = 0x0098_9ED8;
        const EMITTER_INVISIBLE: u32 = 0x4402_10E2;
        const TOMBSTONE: u64 = 0x04FC_0054_53ED_C2F0;
        let _guard = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        resources::configure_for_tests()?;
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("OPENHOOD_GAME_DIR")?;
        let path =
            Path::new(&game).join("EP10/GameData/Shared/NonPackaged/Worlds/IslaParadiso.world");
        let package = Arc::new(oh_dbpf::Package::open(&path)?);
        let key = crate::save_slot::SAVE_OBJECTS_KEY;
        let entry = package.entries().iter().find(|entry| entry.tgi == key);
        let graph = package.read(entry.context("no script graph")?)?;
        let name = "IslaParadiso";
        let _world = stage(&package, Some(name), &save_objects::parse(&graph)?)?;
        // Delivers the scene messages, as every frame of the game does.
        reader::process_sound_completions();

        let mut emitters = Vec::new();
        for entry in package.entries() {
            if entry.tgi.type_id != types::LOT_OBJECTS || entry.tgi.group != 0 {
                continue;
            }
            let keys = Tgi {
                type_id: types::LOT_KEYS,
                group: saved_world_objects::LOT_KEYS_GROUP,
                ..entry.tgi
            };
            let keys = package.entries().iter().find(|entry| entry.tgi == keys);
            let keys = package.read(keys.context("no placement keys")?)?;
            let keys = oh_formats::lot::parse_key_table(&keys)?;
            let data = package.read(entry)?;
            let placements = oh_formats::lot::parse_placements(&data)?;
            placements.read_records(&keys, |placement| {
                let product = keys.keys.get(&placement.prefix.catalog_ref);
                if product.is_some_and(|key| key.instance == EMITTER) {
                    emitters.push(placement.prefix.id);
                }
            })?;
        }
        let drawn = scene_entry::geometry_states(&emitters).context("no reader")?;
        assert_eq!((emitters.len(), drawn.len()), (19, 19));
        assert!(drawn.iter().all(|row| row.name == EMITTER_INVISIBLE));
        // Two mesh groups in two levels of detail.
        let plate = scene_entry::object_materials(&[TOMBSTONE]).context("no reader")?;
        assert_eq!(plate.iter().filter(|row| row.lod_type != 0).count(), 4);
        Ok(())
    }

    /// The speedboat of the played household in the sessions of 28 December.
    /// Its shape in the world file is a contour that a script takes away when
    /// the boat casts off. Afterwards routes near that place were refused.
    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with Island Paradise"]
    fn a_boat_of_isla_paradiso_casts_off_without_refusing_routes() -> Result<()> {
        use crate::saved_native_reader::{self as reader, placement::tests::refuses_routes};
        use oh_world::native_objects::DynamicFootprintKind;
        const BOAT: u64 = 0x04FC_0055_BF1F_61F0;
        let _guard = reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        resources::configure_for_tests()?;
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("OPENHOOD_GAME_DIR")?;
        let path =
            Path::new(&game).join("EP10/GameData/Shared/NonPackaged/Worlds/IslaParadiso.world");
        let package = Arc::new(oh_dbpf::Package::open(&path)?);
        let key = crate::save_slot::SAVE_OBJECTS_KEY;
        let entry = package.entries().iter().find(|entry| entry.tgi == key);
        let graph = package.read(entry.context("no script graph")?)?;
        let name = "IslaParadiso";
        let world = stage(&package, Some(name), &save_objects::parse(&graph)?)?;
        let identity = Some(crate::world_name::for_world(&package, name)?);
        let _mount = save_resource_scope::mount_saved_world(package.clone(), identity, None)?;
        world.reader.initialize_grid(&package, identity)?;
        world.reader.shape_decks();

        assert_eq!(reader::detach_from_parent(BOAT), 1);
        let contour = DynamicFootprintKind::Discourage {
            high_impassable: true,
            placement: false,
        };
        // At the diving lot of `sea-isla7`, then on lot 08F3005353628250,
        // which the other sessions name.
        for [x, z] in [[1171., 1392.], [660., 1550.]] {
            reader::set_object_position(BOAT, [x, 27.381319, z]);
            let around = [[-2., -4.], [2., -4.], [2., 4.], [-2., 4.]];
            let around = around.map(|[u, v]| [x + u, 27.381319, z + v]);
            let added = Some((around.to_vec(), true));
            assert!(reader::change_dynamic_footprint(BOAT, contour, added));
            assert!(reader::change_dynamic_footprint(BOAT, contour, None));
            assert!(!refuses_routes([x + 20., z]), "{x} {z}");
            reader::set_object_position(BOAT, [410.691, 27.381319, 787.2607]);
            // The first two are where routes were refused.
            for at in [[1171.5858, 1392.0067], [641., 1486.625], [x, z]] {
                assert!(!refuses_routes(at), "{x} {z} {at:?}");
            }
        }
        Ok(())
    }
}
