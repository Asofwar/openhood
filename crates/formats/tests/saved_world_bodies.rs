use std::collections::BTreeMap;

use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot,
    save_native::{
        self,
        route::{self, ROUTE_GOAL_TYPE, ROUTE_TYPE},
        sacs::{self, DRIVER_TYPE},
    },
    types,
};

/// A body that cannot be read stops the whole load, so the test reads every
/// body and names all that fail instead of the first.
#[test]
#[ignore = "requires the .nhd of any save in OPENHOOD_TEST_NHD"]
fn reads_every_placement_and_native_body_of_a_save() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::var_os("OPENHOOD_TEST_NHD").ok_or("set OPENHOOD_TEST_NHD")?;
    let package = Package::open(path)?;
    let mut failures = Vec::new();
    let mut placements = 0;
    for entry in package
        .entries()
        .iter()
        .filter(|entry| (entry.tgi.type_id, entry.tgi.group) == (types::LOT_OBJECTS, 0))
    {
        let key = Tgi {
            type_id: types::LOT_KEYS,
            group: 0x00f0_b54d,
            instance: entry.tgi.instance,
        };
        let keys = package.entries().iter().find(|other| other.tgi == key);
        let keys = package.read(keys.ok_or("placement key table")?)?;
        let bytes = package.read(entry)?;
        let read = lot::parse_placements(&bytes).and_then(|group| {
            group.read_records(&lot::parse_key_table(&keys)?, |_| placements += 1)
        });
        if let Err(error) = read {
            failures.push(format!("group {:016X}: {error}", entry.tgi.instance));
        }
    }

    let table = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == save_native::NATIVE_PAYLOAD_KEY);
    let bytes = package.read(table.ok_or("native payload table")?)?;
    let mut kinds = BTreeMap::<u32, usize>::new();
    for (ordinal, payload) in save_native::parse(&bytes)?.iter() {
        *kinds.entry(payload.type_id).or_default() += 1;
        let error = match payload.type_id {
            ROUTE_TYPE => route::parse_route(payload.bytes)
                .err()
                .map(|e| e.to_string()),
            ROUTE_GOAL_TYPE => route::parse_goal(payload.bytes)
                .err()
                .map(|e| e.to_string()),
            DRIVER_TYPE => sacs::parse_driver(payload).err().map(|e| e.to_string()),
            _ => Some("unknown type".to_owned()),
        };
        if let Some(error) = error {
            failures.push(format!("body {ordinal} {:08X}: {error}", payload.type_id));
        }
    }
    println!("{placements} placements, native bodies {kinds:08X?}");
    assert!(failures.is_empty(), "{} {failures:#?}", failures.len());
    Ok(())
}
