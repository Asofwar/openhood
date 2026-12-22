//! Reads every installed world the way a save of it is read.

use std::path::PathBuf;

use super::*;
use crate::route_search::world_portals::LotPortals;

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
