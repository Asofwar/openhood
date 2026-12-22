//! The footprint areas of a mounted save answer the three script calls.

use std::collections::{BTreeMap, HashSet};

use super::{
    enable, is_enabled, overlap, Lookup, ObjectFootprint, ENABLE, ENABLE_CHANGED, IS_ENABLED,
    READERS,
};

/// The platform of the P01 save whose outer lane is the first one that a
/// Sim crosses in a session, and the name of that lane's slot.
const FIRST_LANE: (u64, u32) = (0x880F_00E0_8440_6780, 0x420E_4178);

fn refused(entry: &str) -> u64 {
    let readers = READERS.lock().unwrap();
    let calls = &readers.active.as_ref().unwrap().unimplemented;
    calls.get(entry).map_or(0, |&count| count as u64)
}

/// The area names of an object, which its first query has loaded.
fn names(guid: u64) -> Vec<u32> {
    is_enabled(guid, 0);
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let state = match reader.footprints.get(&guid) {
        Some(ObjectFootprint::Loaded(state)) => Some(state),
        _ => reader.lanes.get(&guid),
    };
    let mut names: Vec<u32> = state.map_or_else(Vec::new, |state| {
        let areas = state.named_flags().into_iter().flatten();
        areas.map(|(name, _)| name).collect()
    });
    names.sort_unstable();
    names.dedup();
    names
}

/// Switches each area of one object of every catalog key to and fro and asks
/// which Sims stand on it. All objects of the save take a quarter of an hour.
pub(crate) fn switch_every_kind() {
    let (owner, lane) = FIRST_LANE;
    assert_eq!(enable(owner, lane, true), ENABLE_CHANGED);
    assert_eq!(is_enabled(owner, lane), 1);
    assert_eq!(enable(owner, lane, false), ENABLE_CHANGED);

    let owners: Vec<u64> = {
        let readers = READERS.lock().unwrap();
        let world = &readers.active.as_ref().unwrap().world;
        let mut kinds = HashSet::new();
        let objects = world
            .iter()
            .filter(|object| object.spatial.footprint && kinds.insert(object.catalog));
        objects.map(|object| object.guid).collect()
    };
    let mut refusals: BTreeMap<&str, Vec<(u64, u32)>> = BTreeMap::new();
    let mut areas = 0;
    for &guid in &owners {
        for name in names(guid) {
            areas += 1;
            let open = is_enabled(guid, name) != 0;
            for to in [!open, open] {
                if enable(guid, name, to) != ENABLE_CHANGED {
                    refusals.entry("unchanged").or_default().push((guid, name));
                }
            }
            for expansion in [0., 0.123] {
                // The managed lookup refuses a Sim left uncertain.
                let known = match overlap::candidates(guid, name, expansion) {
                    Lookup::Known(hits) => hits.uncertain.is_empty(),
                    _ => false,
                };
                if !known {
                    refusals
                        .entry(overlap::ENTRY)
                        .or_default()
                        .push((guid, name));
                }
            }
        }
    }
    println!(
        "{} footprints, {areas} named areas, refused {:?}",
        owners.len(),
        refusals
            .iter()
            .map(|(&kind, at)| (kind, at.len()))
            .collect::<Vec<_>>()
    );
    for (kind, at) in &refusals {
        println!("{kind}: {:X?}", &at[..at.len().min(12)]);
    }
    assert!(areas > 0);
    assert_eq!([ENABLE, IS_ENABLED, overlap::ENTRY].map(refused), [0; 3]);
    assert!(refusals.is_empty());
}
