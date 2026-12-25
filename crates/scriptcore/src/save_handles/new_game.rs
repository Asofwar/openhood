//! Places the objects of an installed world for a game without a save.
//!
//! The same steps as [`super::stage_native_world`]. What belongs to the
//! running scene (models of the Sims, weather, sounds) is not started here.

use super::*;
use crate::saved_world_objects::{
    deferred_scripts::{self, FollowedCatalog},
    new_world,
};

pub(crate) struct PlacedWorld {
    pub(crate) reader: SavedNativeReader,
    /// Objects whose script the game creates, in load order.
    pub(crate) to_create: Vec<(u64, Box<str>)>,
    /// Objects with a Script component but no class and no record.
    pub(crate) without_class: usize,
    /// Containers of the file that no manager list names.
    pub(crate) unlisted: usize,
    /// Objects with a known lot, level and room grid.
    pub(crate) located: usize,
}

pub(crate) fn stage(
    package: &oh_dbpf::Package,
    name: Option<&str>,
    graph: &save_objects::SavedObjects<'_>,
) -> Result<PlacedWorld> {
    let mut placed = new_world::read(package, graph)?;
    let signatures = resource_substitutions::player_signatures()
        .context("read the installed catalog signatures")?;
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

    let mut states = native_states(&placed.objects, &placed.frames, &described.frames)?;
    clear_street_places(&mut states, placed.global_group, &described.footprints);
    let slots = saved_static_slots(
        &placed.objects,
        |key| crate::slots::read_slot_resource(key, |bytes| Ok(lot::parse_slot_table(bytes)?)).ok(),
        saved_resting_bone,
    );
    let mut world = NativeObjects::from_saved_with_links(states, slots)?;
    restore_components(&mut world, &placed.objects);

    let routing = SavedWorldRouting::open_without(package, package, name, &placed.objects, removed)
        .context("read the world routing")?;
    let (locations, unplaced) = saved_placed_locations(
        package,
        &world,
        placed.global_group,
        &described.footprints,
        |saved| fits_saved_level(&routing, package, saved),
    );

    trace_unplaced(&world, &described.footprints, &unplaced);
    trace_levels(package, &world, &locations);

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

    let unlisted = placed.unlisted.len();
    let without_class = placed.scripts.iter().filter(|s| s.class.is_none()).count();
    let to_create = placed
        .scripts
        .into_iter()
        .filter_map(|script| Some((placed.objects[script.object].guid, script.class?)))
        .collect();
    Ok(PlacedWorld {
        reader,
        to_create,
        without_class,
        unlisted,
        located,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_native_reader::component_queries;
    use std::path::{Path, PathBuf};

    fn worlds(directory: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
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
            if let Some(known) = known {
                let counts = (world.reader.lots().len(), world.reader.object_count());
                assert_eq!(counts, known, "{name}");
            }
            placed += 1;
        }
        ensure!(placed > 0 && refused.is_empty(), "refused: {refused:#?}");
        Ok(())
    }
}
