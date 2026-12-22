use std::{collections::BTreeMap, path::PathBuf};

use oh_dbpf::Package;
use oh_formats::lot;

use super::*;
use crate::route_search::planner::connectivity::{Area, LotConnectivity};

const LOT: u64 = 0x77;
const OWNER: u64 = 24;

/// A portal as an older world stores it: 1.58 m along X, one level up.
fn bare(flags: u8) -> PortalObject {
    let end = |x, level| NodePoint { x, z: 2., level };
    PortalObject {
        id: 5,
        owner: OWNER,
        ends: [end(1., 0), end(2.58, 1)],
        cost: 5.,
        flags,
        permissions: u64::MAX,
        ..PortalObject::default()
    }
}

fn masks(fill: &Fill) -> Vec<u64> {
    fill.variants.iter().map(|variant| variant.mask).collect()
}

/// Water begins halfway between the ends.
fn completed(
    portal: &PortalObject,
    kind: Option<Kind>,
    record: Option<objd::Routing>,
) -> Result<Option<Fill>, Refusal> {
    let water = |_, p: End| Ok(p.x > 1.79);
    complete(portal, kind, || Ok(record), |door| door == 1, water)
}

#[test]
fn a_helper_passage_without_variants_receives_those_of_its_kind() {
    for (kind, permissions, expected) in [
        (Kind::Stairs, 0x7ff, &[0xdb_0780][..]),
        (Kind::Pool, 0x7ff, &[0x18_0780, 0xc0_0780]),
        (Kind::Fountain, 0, &[0x18_0780, 0xc0_0780]),
        (Kind::Ladder, 0x7ff, &[]),
    ] {
        let fill = completed(&bare(0), Some(kind), None).unwrap().unwrap();
        assert_eq!(fill.permissions, permissions, "{kind:?}");
        assert_eq!(masks(&fill), expected, "{kind:?}");
    }
}

#[test]
fn a_platform_passage_is_known_by_its_flag() {
    let record = Some(objd::Routing::default());
    let kind = Some(Kind::Platform);
    let fill = completed(&bare(PLATFORM), kind, record).unwrap().unwrap();
    assert_eq!(fill.permissions, 0x7ff);
    assert_eq!(masks(&fill), [0x18_0780, 0xc3_0780, 0x6780, 0x1780]);
    assert_eq!(completed(&bare(0), kind, record), Ok(None));
    assert_eq!(completed(&bare(PLATFORM), kind, None), Ok(None));
    // The set of a platform replaces that of a door.
    let door = objd::Routing {
        object_flags: 1 << 20,
        ..objd::Routing::default()
    };
    let both = completed(&bare(PLATFORM), None, Some(door)).unwrap();
    assert_eq!(both, Some(fill));
}

#[test]
fn a_door_opens_wider_to_horses_only_as_a_double_gate() {
    let gate = objd::Routing {
        build_categories: 1 << 3,
        passage_width: 2,
        ..objd::Routing::default()
    };
    let made = |record| completed(&bare(0), None, Some(record)).unwrap();
    let fill = made(gate).unwrap();
    assert_eq!(fill.permissions, 0xffff_ffff_c0e7_8fff);
    assert_eq!(masks(&fill), [0x18_0780, 0x100_7780, 0x2000_0780]);
    let along = fill.variants[2].points.map(|p| (p.x, p.level));
    for ((x, level), expected) in
        along
            .into_iter()
            .zip([(0.675, 0), (6.08, 1), (2.905, 1), (-2.5, 0)])
    {
        assert!((x - expected.0).abs() < 1e-3, "{along:?}");
        assert_eq!(level, expected.1);
    }
    for narrow in [
        objd::Routing {
            passage_width: 1,
            ..gate
        },
        objd::Routing {
            secondary_flags: 1 << 4,
            ..gate
        },
        objd::Routing {
            build_categories: 1 << 1,
            ..gate
        },
    ] {
        assert_eq!(masks(&made(narrow).unwrap()), [0x18_0780]);
    }
    let lift = objd::Routing {
        object_flags: 1 << 20,
        build_categories: 1 << 8,
        ..objd::Routing::default()
    };
    assert_eq!(made(lift).unwrap().permissions, 0xffff_ffff_c4e7_8fff);
    assert_eq!(made(objd::Routing::default()), None);
}

#[test]
fn what_is_not_established_is_refused_by_name() {
    let door = PortalObject {
        door: Some(1),
        ..bare(0)
    };
    // An ordinary door has a number too, but no horse slots.
    let ordinary = PortalObject {
        door: Some(0),
        ..bare(0)
    };
    let record = objd::Routing {
        object_flags: 1 << 20,
        ..objd::Routing::default()
    };
    assert_eq!(
        completed(&door, None, Some(record)),
        Err(Refusal::HorseEntries)
    );
    assert_eq!(
        completed(&ordinary, None, Some(record)),
        completed(&bare(0), None, Some(record))
    );
    let made = complete(
        &bare(0),
        Some(Kind::Pool),
        || Ok(None),
        |_| false,
        |_, _| Err(Unsupported),
    );
    assert_eq!(made, Err(Refusal::Water));
}

fn table(portal: PortalObject) -> LotPortals {
    let portal = Arc::new(portal);
    LotPortals {
        connectivity: Arc::new(LotConnectivity {
            lot_id: LOT,
            portal_list: vec![portal.clone()],
            areas: vec![
                Area {
                    portals: vec![Some(portal.clone())],
                    ..Area::default()
                },
                Area {
                    internal: vec![portal],
                    ..Area::default()
                },
            ],
            ..LotConnectivity::default()
        }),
        ..LotPortals::default()
    }
}

#[test]
fn the_lot_and_its_areas_share_the_completed_passage() {
    let fill = completed(&bare(0), Some(Kind::Stairs), None)
        .unwrap()
        .unwrap();
    let made = HashMap::from([((LOT, 5), fill)]);
    let mut lot = table(bare(0));
    replace(LOT, &mut lot, &made);
    let data = &lot.connectivity;
    let portal = &data.portal_list[0];
    assert_eq!(portal.permissions, 0x7ff);
    assert_eq!(portal.variants.len(), 1);
    assert!(Arc::ptr_eq(
        portal,
        data.areas[0].portals[0].as_ref().unwrap()
    ));
    assert!(Arc::ptr_eq(portal, &data.areas[1].internal[0]));

    // Another passage under the same number, or one saved with variants, is
    // left alone.
    let mut other = bare(0);
    other.ends[1].x += 1.;
    let mut own = bare(0);
    own.variants = vec![PortalVariant::default()];
    for kept in [other, own] {
        let mut lot = table(kept);
        let before = lot.clone();
        replace(LOT, &mut lot, &made);
        assert_eq!(lot, before);
    }
}

/// The placement container as a save holds it. Installed worlds append scenery
/// batches of any size, which the reader of saved lots does not accept.
fn without_scenery(mut bytes: Vec<u8>) -> Vec<u8> {
    let word = |bytes: &[u8], at: usize| {
        let word = bytes[at..at + 4].try_into().unwrap();
        usize::try_from(u32::from_le_bytes(word)).unwrap()
    };
    let mut at = 4;
    for _ in 0..2 {
        at += 12 + 12 * word(&bytes, at + 8);
    }
    at += 16;
    let start = word(&bytes, at);
    if start != 0 {
        assert_eq!(start + word(&bytes, at + 4), bytes.len());
        bytes.truncate(start);
        bytes[at..at + 8].fill(0);
    }
    bytes
}

/// The keys of the placed objects, in a save or an installed world, and the
/// lots with an object component of a version that is not read. The objects
/// after it are missing. `None` for a world with older key tables.
fn owners(package: &Package) -> Option<(HashMap<u64, Owner>, Vec<u64>)> {
    let mut owners = HashMap::new();
    let mut partial = Vec::new();
    for entry in package.entries() {
        if entry.tgi.type_id != types::LOT_OBJECTS {
            continue;
        }
        let keys = Tgi {
            type_id: types::LOT_KEYS,
            group: 0x00f0_b54d,
            ..entry.tgi
        };
        let keys = package.entries().iter().find(|e| e.tgi == keys).unwrap();
        let keys = package.read(keys).unwrap();
        let keys = match lot::parse_key_table(&keys) {
            Ok(keys) => keys,
            Err(lot::Error::Version { .. }) => return None,
            Err(error) => panic!("{}: {error}", entry.tgi),
        };
        let bytes = without_scenery(package.read(entry).unwrap().into_owned());
        let placements = lot::parse_placements(&bytes).unwrap();
        placements
            .read_records(&keys, |placement| {
                if let Some(&catalog) = keys.keys.get(&placement.prefix.catalog_ref) {
                    let slots = placement.slots_ref;
                    let slots = slots.and_then(|slots| keys.keys.get(&slots).copied());
                    owners.insert(placement.prefix.id, Owner { catalog, slots });
                }
            })
            .unwrap_or_else(|_| partial.push(entry.tgi.instance));
    }
    Some((owners, partial))
}

fn tables(package: &Package) -> (Vec<LotView>, Vec<(u64, LotPortals)>) {
    let mut lots = Vec::new();
    let mut tables = Vec::new();
    for entry in package.entries() {
        if entry.tgi.type_id != types::LOT_LOCATION {
            continue;
        }
        let bytes = package.read(entry).unwrap();
        let view = LotView::read(package, entry.tgi.instance).unwrap();
        if let Some(table) = LotPortals::read(&bytes, view.special) {
            tables.push((view.id, table));
        }
        lots.push(view);
    }
    (lots, tables)
}

fn without_variants(tables: &mut [(u64, LotPortals)]) {
    for (_, table) in tables {
        for portal in &mut table.connectivity_mut().portal_list {
            let portal = Arc::make_mut(portal);
            portal.variants.clear();
            portal.permissions = u64::MAX;
        }
    }
}

#[test]
#[ignore = "requires the installed game and the Aurora Skies P01 saved world"]
fn the_fill_reproduces_stored_passages_and_completes_the_installed_worlds() {
    extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
        std::ptr::null_mut()
    }
    crate::resources::oh_xml_enable(Some(no_xml));
    let game = PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").expect("game folder"));
    let save = PathBuf::from(std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("P01 world"));
    let mut worlds = vec![save];
    let packs = (1..=11).map(|pack| format!("EP{pack}/GameData"));
    for data in std::iter::once("GameData".to_owned()).chain(packs) {
        let folder = game.join(data).join("Shared/NonPackaged/Worlds");
        let Ok(files) = std::fs::read_dir(folder) else {
            continue;
        };
        worlds.extend(files.map(|file| file.unwrap().path()));
    }
    worlds.retain(|path| path.extension().is_some_and(|e| e == "world" || e == "nhd"));
    let mut left = Vec::new();
    let mut skipped = Vec::new();
    let mut opened = 0;
    for (index, path) in worlds.iter().enumerate() {
        let name = path.file_stem().unwrap().to_string_lossy();
        let package = Package::open(path).unwrap();
        let (lots, saved) = tables(&package);
        // The original builds the passages of an unreadable world anew.
        let owners = if saved.is_empty() {
            Some((HashMap::new(), Vec::new()))
        } else {
            owners(&package)
        };
        let Some((owners, partial)) = owners else {
            println!("{name}: skipped, older key tables");
            skipped.push(name.into_owned());
            continue;
        };
        let fills = PortalFills {
            owners,
            made: OnceLock::new(),
        };
        let mut filled = saved.clone();
        fills.apply(&mut filled, &lots);
        // Count what changed by the helper that owns it.
        let mut changed = BTreeMap::new();
        let (mut before_pass, mut open) = (0, [0; 2]);
        for ((lot, before), (_, after)) in saved.iter().zip(&filled) {
            let before = &before.connectivity.portal_list;
            let after = &after.connectivity.portal_list;
            for (before, after) in before.iter().zip(after) {
                if before != after {
                    let key = fills.owners.get(&after.owner).map(|owner| owner.catalog);
                    let kind = format!("{:?}", Kind::of_helper(key));
                    *changed.entry(kind).or_insert(0) += 1;
                }
                let helper = [5., 6., 296., 300.].contains(&after.cost);
                before_pass += usize::from(helper && before.permissions == u64::MAX);
                if helper && after.permissions == u64::MAX {
                    let read = usize::from(!partial.contains(lot));
                    open[read] += 1;
                }
            }
        }
        println!(
            "{name}: {} lots with tables, completed {changed:?}, open to every path type {before_pass} before and {} after, {} more on {} lots with unread objects",
            saved.len(),
            open[1],
            open[0],
            partial.len()
        );
        opened += before_pass;
        if open[1] != 0 {
            left.push(format!("{name}: {}", open[1]));
        }
        if index == 0 {
            assert!(changed.is_empty(), "P01 changed");
        }

        let mut bare = saved.clone();
        without_variants(&mut bare);
        let again = PortalFills {
            owners: fills.owners.clone(),
            made: OnceLock::new(),
        };
        again.apply(&mut bare, &lots);
        let (mut equal, mut different, mut refused) = (0, 0, 0);
        let mut worst = 0f32;
        for ((lot, before), (_, after)) in saved.iter().zip(&bare) {
            let before = &before.connectivity.portal_list;
            let after = &after.connectivity.portal_list;
            for (before, after) in before.iter().zip(after) {
                if before.variants.is_empty() {
                    continue;
                }
                if after.variants.is_empty() {
                    refused += 1;
                    if index == 0 {
                        let owner = fills.owners.get(&before.owner);
                        println!("not made: {lot:016X} {owner:?} {before:?}");
                    }
                    continue;
                }
                let variants = before.variants.iter().zip(&after.variants);
                let mut gap = 0f32;
                for (a, b) in variants.clone() {
                    for (a, b) in a.points.iter().zip(&b.points) {
                        gap = gap.max((a.x - b.x).hypot(a.z - b.z));
                    }
                }
                if before.permissions == after.permissions
                    && before.variants.len() == after.variants.len()
                    && variants.clone().all(|(a, b)| {
                        a.mask == b.mask
                            && a.points
                                .iter()
                                .zip(&b.points)
                                .all(|(a, b)| a.level == b.level)
                    })
                    && gap < 1e-3
                {
                    equal += 1;
                    worst = worst.max(gap);
                } else {
                    different += 1;
                    if different < 12 {
                        let owner = fills.owners.get(&before.owner);
                        println!("{lot:016X} {owner:?} {before:?}\n   {after:?}");
                    }
                }
            }
        }
        println!("{name}: stored again {equal}, different {different}, refused {refused}, worst gap {worst} m");
        if index == 0 {
            // 19 platform passages were stored without the variant 0x6780.
            assert_eq!([equal, different, refused], [2253, 19, 3]);
        }
    }
    assert!(
        opened > 1000,
        "the installed worlds need the pass: {opened}"
    );
    assert!(left.is_empty(), "open to every path type: {left:?}");
    // Its key tables are of version 2.
    assert_eq!(skipped, ["SWE7UniversityTest"]);
}
