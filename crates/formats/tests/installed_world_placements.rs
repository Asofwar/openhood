use std::path::{Path, PathBuf};

use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, types};

const KEYS_GROUP: u32 = 0x00f0_b54d;
const NO_RECORD: u32 = u32::MAX;
/// SACS drivers, and the two route objects of the global layer.
const KNOWN: [u32; 3] = [0x2860_b6d5, 0x0535_970a, 0x0535_96fb];

fn worlds(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            worlds(&path, found);
        } else if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("world"))
        {
            found.push(path);
        }
    }
}

/// Only the global layer names a managed group. Other scripts have a class to
/// create, or neither class nor record, and each SACS driver is in the table of its container.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_USER_DIR for store worlds and the animation controllers of p01/all-saved-controllers"]
fn installed_worlds_keep_native_tables_and_new_scripts_per_container() {
    let game = std::env::var_os("OPENHOOD_GAME_DIR").expect("set OPENHOOD_GAME_DIR");
    let mut paths = Vec::new();
    worlds(Path::new(&game), &mut paths);
    // Worlds from the store are installed in the player's folder.
    if let Some(user) = std::env::var_os("OPENHOOD_USER_DIR") {
        worlds(&Path::new(&user).join("InstalledWorlds"), &mut paths);
    }
    paths.sort();
    assert!(!paths.is_empty(), "no installed world");
    for path in paths {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let package = Package::open(&path).unwrap();
        let read = |key: Tgi| {
            let entry = package.entries().iter().find(|entry| entry.tgi == key);
            package.read(entry.unwrap()).unwrap()
        };
        let (mut containers, mut groups, mut placements) = (0, Vec::new(), 0);
        let (mut created, mut bare, mut bound, mut drivers) = (0, 0, 0, 0);
        for entry in package.entries() {
            if (entry.tgi.type_id, entry.tgi.group) != (types::LOT_OBJECTS, 0) {
                continue;
            }
            let id = entry.tgi.instance;
            let bytes = package.read(entry).unwrap();
            let container = lot::parse_placements(&bytes)
                .unwrap_or_else(|error| panic!("{name} {id:016X}: {error}"));
            let natives = container
                .native_payloads()
                .unwrap_or_else(|error| panic!("{name} {id:016X}: {error}"))
                .expect("an installed container has its own native table");
            for (_, payload) in natives.iter() {
                assert!(
                    KNOWN.contains(&payload.type_id),
                    "{name} {id:016X}: {:08X}",
                    payload.type_id
                );
            }
            containers += 1;
            groups.extend(container.group_record);
            let global = container.group_record.is_some();
            let key_bytes = read(Tgi {
                type_id: types::LOT_KEYS,
                group: KEYS_GROUP,
                instance: id,
            });
            let keys = lot::parse_key_table(&key_bytes).unwrap();
            container
                .read_records(&keys, |object| {
                    placements += 1;
                    for driver in &object.sacs_drivers {
                        let payload = usize::try_from(*driver).ok().and_then(|at| natives.get(at));
                        assert_eq!(
                            payload.map(|payload| payload.type_id),
                            Some(KNOWN[0]),
                            "{name} {id:016X}: driver {driver} of {:016X}",
                            object.prefix.id
                        );
                        drivers += 1;
                    }
                    let Some(script) = object.script else { return };
                    if script.managed_record == NO_RECORD {
                        assert_eq!(script.task_stack_index, -1, "{name} {id:016X}");
                        if script.class_name.is_empty() {
                            bare += 1;
                        } else {
                            created += 1;
                        }
                    } else {
                        assert!(global, "{name} {id:016X} binds a record");
                        bound += 1;
                    }
                })
                .unwrap_or_else(|error| panic!("{name} {id:016X}: {error}"));
        }
        println!(
            "{name}: {containers} containers, {placements} placements, {created} scripts to create, {bare} without a class, {bound} bound, {drivers} drivers of components"
        );
        assert_eq!(groups, [0], "{name}");
    }
}
