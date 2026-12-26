//! What a script asks about places, sight and materials around every Sim,
//! wall and model of a save. Any save slot serves in `OPENHOOD_BOOT_SAVE`:
//! the world is loaded for the test and written nowhere.

use super::options::{installed, with_p01};
use super::*;
use crate::saved_native_reader::{
    placement::{REFUSED, REFUSED_DETAIL},
    route_candidates::sweep,
    sight, update_appearance,
};
use std::collections::BTreeMap;

/// Refused calls by the rule that refused, with the first case of each.
type Refusals = BTreeMap<String, (usize, String)>;

fn refuse(to: &mut Refusals, rule: String, case: impl FnOnce() -> String) {
    let entry = to.entry(rule).or_insert_with(|| (0, case()));
    entry.0 += 1;
}

fn unsupported(entry: &str) -> usize {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    reader.unimplemented.get(entry).copied().unwrap_or(0)
}

/// The Sims of the save and where each stands.
fn sims() -> Vec<(u64, [f32; 3])> {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let sims = reader.world.iter().filter(|object| object.spatial.sim);
    sims.filter_map(|object| {
        let pose = reader.world.transform_pose(object.guid)?;
        Some((object.guid, pose.position))
    })
    .collect()
}

/// Upright, leaning a little, much and all the way to each side, and upside
/// down.
fn stances() -> Vec<[f32; 4]> {
    let mut stances = vec![[0., 0., 0., 1.]];
    for degrees in [3_f32, 30., 90., 180.] {
        let (sin, cos) = (degrees.to_radians() / 2.).sin_cos();
        stances.extend([[sin, 0., 0., cos], [0., 0., sin, cos], [-sin, 0., 0., cos]]);
    }
    stances
}

fn places(package: &Arc<Package>) -> (usize, Refusals) {
    // An invisible tile, as a script takes to look for a free place.
    const TILE: Tgi = Tgi {
        type_id: types::OBJD,
        group: 0,
        instance: 1986,
    };
    let tile = installed(TILE);
    let mut refusals = Refusals::new();
    let mut searches = 0;
    let mut search = |object, start, flags, about: &str| {
        let mut query = request();
        (query.object, query.start, query.flags) = (object, start, flags);
        (query.lot.facings, query.radius) = (0xff, 5.);
        REFUSED.with(|refused| refused.borrow_mut().take());
        searches += 1;
        if let Err(step) = mounted::find(query, Some(package), |_, _| Ok(true)) {
            let rule = REFUSED.with(|refused| refused.borrow_mut().take());
            refuse(&mut refusals, format!("{step:?} {rule:?} {about}"), || {
                format!("{object:016X} {start:?} {flags:#x}")
            });
        }
    };
    // One object of every product of the catalog looks for a place around its
    // own. The rules of a product that are not implemented refuse by name.
    let mut products = BTreeMap::new();
    {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        for object in reader.world.iter().filter(|object| !object.spatial.sim) {
            let pose = reader.world.transform_pose(object.guid);
            let key = object.catalog.filter(|key| key.type_id == types::OBJD);
            if let (Some(key), Some(pose)) = (key, pose) {
                products.insert(key, (object.guid, pose.position));
            }
        }
    }
    for (object, position) in products.into_values() {
        for flags in [0, 0x5c0] {
            search(object, position, flags, "for a product");
        }
    }
    for (sim, position) in sims() {
        for flags in [0, 0x14, 0x594] {
            search(sim, position, flags, "for a Sim");
        }
        for stance in stances() {
            let set = {
                let mut readers = READERS.lock().unwrap();
                let world = &mut readers.active.as_mut().unwrap().world;
                world.set_saved_rotation(sim, stance)
            };
            if set.is_some() {
                search(tile, position, 0, "beside a Sim");
            }
        }
    }
    (searches, refusals)
}

/// Every Sim looks from its eyes and from above at every other one near it.
fn sights() -> (usize, Refusals) {
    let (mut lines, mut refusals) = (0, Refusals::new());
    let sims = sims();
    for &(looker, [x, y, z]) in &sims {
        for &(target, [a, b, c]) in &sims {
            if (x - a).hypot(z - c) > 25. || (y - b).abs() > 12. {
                continue;
            }
            for height in [0.6, 1.5, 1.7, 2.99] {
                let eye = [x, y + height, z];
                lines += 1;
                if let Err(refusal) = sight::sight_answer(eye, target, true) {
                    let rule = refusal.map_or("none", |(rule, _)| rule).to_owned();
                    refuse(&mut refusals, rule, || {
                        format!("{looker:016X} {eye:?} {target:016X} {refusal:X?}")
                    });
                }
            }
        }
    }
    (lines, refusals)
}

const MATERIALS: [&str; 3] = ["Burnt", "Dirty", "Default"];

/// Sets the materials that any script may set on anything that burns, gets
/// dirty or is repaired.
fn materials() -> (usize, Refusals) {
    use oh_world::native_objects::appearance::Command;
    const ENTRY: &str = "World_ObjectSetMaterial";
    let guids: Vec<(u64, bool, Option<Tgi>)> = {
        let readers = READERS.lock().unwrap();
        let world = &readers.active.as_ref().unwrap().world;
        let objects = world.iter();
        objects
            .map(|object| (object.guid, object.spatial.sim, object.catalog))
            .collect()
    };
    let (mut calls, mut refusals) = (0, Refusals::new());
    for (guid, sim, catalog) in guids {
        for name in MATERIALS {
            let name = name.bytes().map(|byte| byte.to_ascii_lowercase());
            let name = name.fold(0x811c_9dc5_u32, |hash, byte| {
                hash.wrapping_mul(0x0100_0193) ^ u32::from(byte)
            });
            let command = Command::Material {
                name,
                duration: 0.,
                transition: true,
            };
            let before = unsupported(ENTRY);
            update_appearance(guid, Some(command), ENTRY);
            calls += 1;
            if unsupported(ENTRY) != before {
                let binding = {
                    let readers = READERS.lock().unwrap();
                    let reader = readers.active.as_ref().unwrap();
                    format!("{:?}", reader.visual_bindings.get(&guid))
                };
                refuse(&mut refusals, format!("sim={sim} {binding}"), || {
                    format!("{guid:016X} {catalog:?}")
                });
            }
        }
    }
    (calls, refusals)
}

/// `cargo test -p oh-scriptcore --lib every_sim_wall_and_model -- --ignored
/// --nocapture` prints the counts.
#[test]
#[ignore = "requires a save slot in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn every_sim_wall_and_model_of_a_save_is_answered() {
    with_p01(|package| {
        let handle = READERS.lock().unwrap().active.as_ref().unwrap().handle;
        assert!(crate::saved_native_reader::begin_initialization(handle));
        let results = [
            ("World_CanSeeObjectImpl walls", sweep::wall_eyes()),
            ("World_CanSeeObjectImpl Sims", sights()),
            ("World_ObjectSetMaterial", materials()),
            ("World_FindGoodLocation", places(package)),
        ];
        for (entry, (calls, refusals)) in &results {
            let refused: usize = refusals.values().map(|(count, _)| count).sum();
            eprintln!("SWEEP {entry}: {calls} calls, {refused} refused {refusals:#?}");
        }
        for (entry, (calls, mut refusals)) in results {
            assert!(calls > 0, "{entry}");
            refusals.retain(|rule, _| !rule.contains("subject_"));
            assert!(refusals.is_empty(), "{entry}");
        }
    });
}

/// Prints what one object of every product of the save is told when it looks
/// for a place around its own, as a table of tabs: product, name, options,
/// answer. Two runs of it, before and after a change, show whether an answer
/// changed; `OPENHOOD_BOOT_RANDOM_SEED` keeps the first turns the same.
#[test]
#[ignore = "requires a save slot in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn every_product_of_a_save_is_told_a_place() {
    with_p01(|package| {
        let mut products = BTreeMap::new();
        {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            for object in reader.world.iter().filter(|object| !object.spatial.sim) {
                let pose = reader.world.transform_pose(object.guid);
                let key = object.catalog.filter(|key| key.type_id == types::OBJD);
                if let (Some(key), Some(pose)) = (key, pose) {
                    products.insert(key, (object.guid, pose.position));
                }
            }
        }
        let (mut searches, mut refusals) = (0, Refusals::new());
        for (key, (object, position)) in products {
            let name = crate::object_factory::saved_or_catalog(key).ok().flatten();
            let name = name.and_then(|data| oh_formats::objd::parse(&data).ok());
            let name = name.map_or_else(String::new, |product| {
                if product.instance_name.is_empty() {
                    product.internal_name
                } else {
                    product.instance_name
                }
            });
            for flags in [0, 0x5c0] {
                let mut query = request();
                (query.object, query.start, query.flags) = (object, position, flags);
                (query.lot.facings, query.radius) = (0xff, 5.);
                REFUSED.with(|refused| refused.borrow_mut().take());
                mounted::draw_again();
                searches += 1;
                let answer = match mounted::find(query, Some(package), |_, _| Ok(true)) {
                    Ok(None) => "none".to_owned(),
                    Ok(Some(place)) => format!("{place:?}"),
                    Err(step) => {
                        let rule = REFUSED.with(|refused| refused.borrow_mut().take());
                        let why = REFUSED_DETAIL.with(|why| why.borrow().clone());
                        refuse(&mut refusals, format!("{step:?} {rule:?}"), || name.clone());
                        format!("refused {} {why}", rule.unwrap_or_default())
                    }
                };
                println!(
                    "PLACE\t{:08X}:{:016X}\t{name}\t{object:016X}\t{flags:#x}\t{answer}",
                    key.group, key.instance
                );
            }
        }
        println!("PLACES searches={searches} refused={refusals:#?}");
        assert!(searches > 0);
    });
}

/// The original let every object of its save stand where it stands, except for
/// what a cheat or a later edit of the lot left there.
#[test]
#[ignore = "requires a save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn the_objects_of_a_save_stand_in_places_that_they_could_be_given() {
    use crate::saved_native_reader::{
        lot_queries, manager_of_object,
        placement::{PlacementSubject, PlacementTest, Rejected},
        rooms::changes::Placement,
    };
    with_p01(|package| {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let mut counts = BTreeMap::<String, [usize; 3]>::new();
        let mut why = BTreeMap::<String, usize>::new();
        for object in reader.world.iter().filter(|object| !object.spatial.sim) {
            let id = object.guid;
            let held = object.transform.map_or(true, |at| at.parent.is_some());
            let key = object.catalog.filter(|key| key.type_id == types::OBJD);
            let (Some(key), Some(at)) = (key, Placement::read(reader, id)) else {
                continue;
            };
            let Some(lot) = manager_of_object(reader, id).filter(|_| !held) else {
                continue;
            };
            let data = crate::object_factory::saved_or_catalog(key).ok().flatten();
            let Some(product) = data.and_then(|data| oh_formats::objd::parse(&data).ok()) else {
                continue;
            };
            let mut rejected = Rejected::default();
            REFUSED.with(|refused| refused.borrow_mut().take());
            let pose = reader.world.transform_pose(id);
            let point = |[x, z]: [f32; 2]| crate::route_search::world_lot::LotPoint { x, y: 0., z };
            let mut heights = Vec::new();
            let answer = rejected.during(|| {
                lot_queries::with_world(reader, Some(package), |world| {
                    let subject = PlacementSubject::new(reader, id, at.level)?;
                    let test = PlacementTest {
                        lot,
                        local: at.xz,
                        angle: at.yaw,
                        options: 0,
                        height: 0.,
                        ignored: &[],
                    };
                    if let (Some(view), Some(pose)) = (world.lot(lot), &pose) {
                        let ground = view.floor(point(at.xz), at.level).map(|y| y as f32);
                        let given = subject
                            .lift(world, view, &test)
                            .and_then(|lift| Ok(ground? + view.origin[1] + lift));
                        heights.push(given.map(|given| given - pose.position[1]).ok());
                    }
                    subject.refusal(world, test)
                })
            });
            let kind = format!(
                "wall={:#x} cuts={} build={:#x} flags={:#x} tree={}",
                product.wall_placement,
                product.wall_cutouts.len(),
                product.build_categories,
                product.object_flags & 0x3f00_0400,
                object.spatial.tree
            );
            for off in heights {
                if off.map_or(true, |off| off.abs() > 0.02) {
                    println!(
                        "HEIGHT\t{off:?}\t{}\t{id:016X}\t{kind}",
                        product.instance_name
                    );
                }
            }
            let count = counts.entry(kind.clone()).or_default();
            let stage = match answer {
                Ok(None) => {
                    count[0] += 1;
                    continue;
                }
                Ok(Some(refusal)) => {
                    count[1] += 1;
                    let stage = rejected.counts.keys().next().copied();
                    stage.map_or_else(|| format!("{refusal:?}"), str::to_owned)
                }
                Err(_) => {
                    count[2] += 1;
                    let rule = REFUSED.with(|refused| refused.borrow_mut().take());
                    let detail = REFUSED_DETAIL.with(|why| why.borrow().clone());
                    println!("OPEN\t{}\t{detail}", product.instance_name);
                    format!("? {}", rule.unwrap_or_default())
                }
            };
            println!(
                "STANDS\t{stage}\t{}\t{id:016X}\t{kind}\t{:?}\t{:?}",
                product.instance_name,
                at.xz,
                at.octant()
            );
            *why.entry(stage).or_default() += 1;
        }
        println!("stand [fit, refused, unknown] {counts:#?} {why:#?}");
    });
}

/// Two eyes of played sessions, each a fraction of a millimetre over the top
/// of a wall: 2.99024 m above the floor of the lot, whose walls end at 2.99 m.
#[test]
#[ignore = "requires an Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn an_eye_just_over_the_top_of_a_wall_sees_or_does_not() {
    with_p01(|_| {
        for eye in [
            [1548.9124, 13.969918, 1460.6456],
            [1503.1713, 13.420448, 1638.6375],
        ] {
            for (target, _) in sims() {
                let answer = sight::sight_answer(eye, target, true);
                assert!(answer.is_ok(), "{eye:?} {target:016X} {answer:?}");
            }
        }
    });
}

/// The products, starts and options of searches that older sessions were
/// refused, each with every other.
#[test]
#[ignore = "requires an Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn searches_that_ended_older_sessions_are_answered() {
    const STARTS: [[f32; 3]; 10] = [
        [995.1807, 11.722595, 1715.0175],
        [1530.8629, 10.977173, 1658.6095],
        [1497.3578, 10.60672, 1400.1254],
        [1137.3324, 10.994827, 1663.9102],
        [1145.2966, 10.998047, 1688.3634],
        [1382.5485, 11.013794, 1506.6028],
        [1446.9912, 11.059647, 1731.1786],
        [1540.1946, 10.9831085, 1480.3085],
        [963.2362, 11.722595, 1695.4475],
        [979.9283, 10.973114, 1677.6536],
    ];
    with_p01(|package| {
        for instance in [
            1986, 1_004_830, 10_000_218, 10_001_636, 10_001_821, 10_004_928,
        ] {
            // A product of an expansion has a group of its own.
            let vfs = crate::resources::player_vfs().unwrap();
            let products = vfs.instance_matches(types::OBJD, instance);
            let object = installed(products[0].tgi());
            for start in STARTS {
                for flags in [0, 0x14, 0x16, 0x17, 0x56, 0x5c0, 0x594, 0x1_e252, 0x4_0192] {
                    let mut query = request();
                    (query.object, query.start, query.flags) = (object, start, flags);
                    (query.lot.facings, query.radius) = (0xff, 20.);
                    REFUSED.with(|refused| refused.borrow_mut().take());
                    let found = mounted::find(query, Some(package), |_, _| Ok(true));
                    let rule = REFUSED.with(|refused| refused.borrow_mut().take());
                    assert!(
                        found.is_ok(),
                        "{instance} {start:?} {flags:#x} {:?} {rule:?}",
                        found.err()
                    );
                }
            }
        }
    });
}

/// An object made in play from any product of the installed game takes the
/// materials too. Products whose model cannot be made are left out: the
/// script gets no object of them.
#[test]
#[ignore = "requires a save slot in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn every_product_made_in_play_takes_a_material() {
    use crate::saved_native_reader::{
        bind_catalog_materials, publish_object, stage_catalog_object,
    };
    with_p01(|_| {
        let handle = READERS.lock().unwrap().active.as_ref().unwrap().handle;
        assert!(crate::saved_native_reader::begin_initialization(handle));
        let vfs = crate::resources::player_vfs().unwrap();
        let mut products: Vec<Tgi> = vfs.iter_type(types::OBJD).map(|row| row.tgi()).collect();
        products.sort_unstable();
        products.dedup();
        let mut left_out = 0;
        for key in products {
            let read = |key| crate::object_factory::catalog_resource(key).ok().flatten();
            let made = read(key)
                .and_then(|product| oh_formats::objd::parse(&product).ok()?.model_link)
                .and_then(read)
                .and_then(|kind| {
                    crate::object_factory::catalog_parts(&kind, true, false, None).ok()
                })
                .and_then(|(model, _, animation)| {
                    let visual = model.visual;
                    let object = stage_catalog_object(key, model, animation).ok()?;
                    let materials =
                        visual.and_then(|key| crate::object_factory::catalog_materials(key).ok());
                    if let Some(materials) = materials {
                        bind_catalog_materials(object, materials);
                    }
                    Some(object)
                });
            match made {
                Some(object) => assert!(publish_object(object)),
                None => left_out += 1,
            }
        }
        let (calls, refusals) = materials();
        eprintln!("SWEEP products: {calls} calls, {left_out} left out, {refusals:#?}");
        // Eight products of the installed game have a mesh or a material
        // that OpenHood cannot read.
        let refused: usize = refusals.values().map(|(count, _)| count).sum();
        assert!(refused <= 8 * MATERIALS.len(), "{refused}");
    });
}
