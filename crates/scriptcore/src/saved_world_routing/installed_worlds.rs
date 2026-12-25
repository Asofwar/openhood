//! Reads every installed world the way a save of it is read.

use std::{collections::BTreeMap, path::PathBuf};

use super::*;
use crate::route_search::world_portals::LotPortals;
use oh_formats::lot;

fn world_files() -> Vec<PathBuf> {
    let folder = |name| PathBuf::from(std::env::var_os(name).expect(name));
    let mut pending = vec![
        folder("OPENHOOD_GAME_DIR"),
        folder("OPENHOOD_USER_DIR").join("InstalledWorlds"),
    ];
    let mut files = Vec::new();
    while let Some(dir) = pending.pop() {
        for file in std::fs::read_dir(dir).unwrap() {
            let path = file.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("world"))
            {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR"]
fn every_installed_world_opens_its_routing() {
    let mut refused = Vec::new();
    let files = world_files();
    for path in &files {
        let name = path.file_stem().unwrap().to_string_lossy();
        let world = Package::open(path).unwrap();
        match SavedWorldRouting::open_packages(&world, &world, Some(&name), &[]) {
            Ok(routing) => {
                println!(
                    "{name}: {} vertices, {} lots, {} ponds, sea {:?}, roads {}",
                    routing.graph.nodes.len(),
                    routing.lots.len(),
                    routing.ponds.len(),
                    routing.sea_level,
                    routing.roads.is_some()
                );
                for lot in routing.lots.iter().map(|lot| lot.id()) {
                    if !routing.shape_spaces.contains_key(&lot) {
                        refused.push(format!("{name}: shapes of lot {lot:016X}"));
                    }
                }
                for entry in world.entries() {
                    if entry.tgi.type_id == types::LOT_LOCATION
                        && LotPortals::read(&world.read(entry).unwrap(), false).is_none()
                    {
                        refused.push(format!("{name}: portal tables of {}", entry.tgi));
                    }
                }
            }
            Err(error) => refused.push(format!("{name}: {error:#}")),
        }
    }
    println!("{} worlds", files.len());
    assert!(!files.is_empty() && refused.is_empty(), "{refused:#?}");
}

/// Reads the placements of all groups, naming each different error once.
fn placements(world: &Package) -> (usize, usize, BTreeMap<String, usize>) {
    let (mut groups, mut objects, mut errors) = (0, 0, BTreeMap::new());
    for entry in world.entries() {
        if (entry.tgi.type_id, entry.tgi.group) != (types::LOT_OBJECTS, 0) {
            continue;
        }
        groups += 1;
        let key = Tgi {
            type_id: types::LOT_KEYS,
            group: 0x00f0_b54d,
            instance: entry.tgi.instance,
        };
        let mut read = || -> Result<()> {
            let keys = world.entries().iter().find(|entry| entry.tgi == key);
            let keys = world.read(keys.context("no key table")?)?;
            let bytes = world.read(entry)?;
            let group = lot::parse_placements(&bytes)?;
            group.read_records(&lot::parse_key_table(&keys)?, |_| objects += 1)?;
            Ok(())
        };
        if let Err(error) = read() {
            *errors.entry(format!("{error:#}")).or_default() += 1;
        }
    }
    (groups, objects, errors)
}

/// The objects of a new game come from the world file, not from a save.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR"]
fn every_object_of_the_installed_worlds_is_read() {
    let mut refused = Vec::new();
    let files = world_files();
    for path in &files {
        let name = path.file_stem().unwrap().to_string_lossy();
        let world = Package::open(path).unwrap();
        let version = |type_id| {
            resource(&world, &world, type_id).map_or_else(
                |_| "-".to_owned(),
                |bytes| u16::from_le_bytes([bytes[0], bytes[1]]).to_string(),
            )
        };
        let (groups, objects, errors) = placements(&world);
        println!(
            "WORLD\t{name}\tdescription {}\tgraph {}\troads {}\t{groups} groups\t{objects} objects\t{errors:?}",
            version(WORLD_DESCRIPTION),
            version(world_routing::TYPE_ID),
            version(world_roads::TYPE_ID),
        );
        if !errors.is_empty() {
            refused.push(name.into_owned());
        }
    }
    assert!(!files.is_empty() && refused.is_empty(), "{refused:?}");
}
