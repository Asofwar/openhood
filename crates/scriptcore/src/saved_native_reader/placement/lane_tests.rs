//! Switching the placement areas that the engine builds on the lanes of
//! platforms and pools.

use oh_formats::lot::managers;
use oh_formats::lot_routing::{PortalCost, PortalEndpoint};

use super::*;
use crate::footprints::SavedFootprint;
use crate::route_search::{world::SavedSearchWorld, world_candidate::OtherAreas};
use crate::saved_native_reader::{
    footprints::{self, ObjectFootprint},
    SavedPlacedLocation,
};

const OWNER: u64 = 8;
const CALLS: [&str; 3] = [
    "World_ObjectEnableFootprint",
    "World_ObjectIsFootprintEnabled",
    "World_ObjectResetFootprintState",
];

/// The furniture is an area of `list` with one open side and `words`.
/// Its lane leads from `outside` to `inside`.
fn with_owner(
    list: Option<(u32, u32)>,
    words: &[u32],
    ends: [PortalEndpoint; 2],
    level: i32,
    run: impl FnOnce(&Package),
) {
    let replaced = list.map(|(type_id, version)| {
        let mut bytes = [version, 1].map(u32::to_le_bytes).concat();
        bytes.extend([0; 6]);
        bytes.extend(OWNER.to_le_bytes());
        let key = Tgi {
            type_id,
            group: 0,
            instance: LOT,
        };
        (key, bytes)
    });
    let ground = if level == 0 {
        created_shapes::open_ground()
    } else {
        Vec::new()
    };
    let scene = Scene {
        generated: level == 0,
        basement: level < 0,
        furniture_level: level,
        replaced: replaced.into_iter().chain(ground).collect(),
        ..Scene::default()
    };
    with_lot_scene([0., 5., 0., 0.], false, &scene, |package| {
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            // The resource has one area, so these words are of others.
            let saved = SavedFootprint {
                registered: true,
                angle: Some(0.),
                resources: [Some(FOOTPRINT), None],
                states: [words.to_vec(), vec![]],
            };
            reader
                .footprints
                .insert(OWNER, ObjectFootprint::Saved(saved));
            let placed = SavedPlacedLocation {
                lot: LOT,
                level,
                room: Some(0),
            };
            reader.locations.insert(OWNER, placed);
            reader.lot_ids.insert(LOT);
            let [start, end] = ends;
            let portal = PortalCost {
                owner: OWNER,
                start,
                end,
                cost: 6.,
            };
            assert!(reader.routing.as_mut().unwrap().add_portal(LOT, portal));
        }
        run(package);
    });
}

fn end(x: f32, level: i32) -> PortalEndpoint {
    PortalEndpoint { x, z: 0.5, level }
}

fn name(kind: &str, side: &str) -> u32 {
    crate::object_factory::override_id(&format!("RoutingSlot_{kind}_{side}0"))
}

fn refusals() -> Vec<(String, u64)> {
    let readers = READERS.lock().unwrap();
    let counts = &readers.active.as_ref().unwrap().unimplemented;
    let calls = counts.iter().filter(|(call, _)| CALLS.contains(*call));
    calls
        .map(|(call, &count)| (call.to_string(), count as u64))
        .collect()
}

/// Whether the areas of `kind` hold the point `x` of the row on `level`.
fn covers(package: &Package, other: OtherAreas, x: f32, level: i32) -> bool {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let world =
        SavedSearchWorld::for_lot_queries(reader, package, &reader.routes.cache, &|_, _| None)
            .unwrap();
    let square = [[x, 0.45], [x + 0.02, 0.45], [x + 0.02, 0.55], [x, 0.55]];
    let hits = world
        .area_placement_hits(LOT, &square, level, other, Default::default(), |_| false)
        .unwrap();
    if other == OtherAreas::Placement {
        // The portals of a lot are tested against the same areas.
        assert_eq!(
            world.lot_placement_ids(LOT, &square, level),
            Ok(hits.clone())
        );
    }
    hits == [OWNER]
}

#[test]
fn a_script_opens_and_closes_the_area_of_one_lane() {
    let platform = (managers::PLATFORMS_TYPE, 1);
    let ends = [end(1.78, 0), end(2.18, 0)];
    with_owner(Some(platform), &[6, 0xE, 1, 1], ends, 0, |package| {
        let [outside, inside] = ["Outside", "Inside"].map(|side| name("Platform", side));
        let placed = |x| covers(package, OtherAreas::Placement, x, 0);
        let routed = || [0.4, 1.4, 2.4].map(|x| covers(package, OtherAreas::Routing, x, 0));
        let shape = routed();
        assert_eq!(shape, [true, true, false]);
        assert_eq!([1.3, 2.2, 2.6].map(placed), [false; 3]);
        assert_eq!(footprints::is_enabled(OWNER, outside), 0);

        let revision = || {
            let readers = READERS.lock().unwrap();
            readers.active.as_ref().unwrap().query_revision
        };
        let before = revision();
        assert_eq!(
            footprints::enable(OWNER, outside, true),
            footprints::ENABLE_CHANGED
        );
        assert_ne!(revision(), before);
        assert_eq!(
            footprints::enable(OWNER, outside, true),
            footprints::ENABLE_UNCHANGED
        );
        assert_eq!(footprints::is_enabled(OWNER, outside), 1);
        assert_eq!(footprints::is_enabled(OWNER, inside), 0);
        // One metre around the outer slot, and no other area.
        assert_eq!(
            [1.25, 1.3, 2.2, 2.3].map(placed),
            [false, true, true, false]
        );
        // Such an area is no obstacle of the routing shapes.
        assert_eq!(routed(), shape);

        assert_eq!(
            footprints::enable(OWNER, outside, false),
            footprints::ENABLE_CHANGED
        );
        assert_eq!([1.3, 2.2, 2.6].map(placed), [false; 3]);
        assert_eq!(
            footprints::enable(OWNER, inside, true),
            footprints::ENABLE_CHANGED
        );
        assert_eq!([1.6, 1.7, 2.6, 2.7].map(placed), [false, true, true, false]);
        assert_eq!(footprints::reset(OWNER), 1);
        assert_eq!(footprints::is_enabled(OWNER, inside), 0);
        assert_eq!([1.3, 2.2, 2.6].map(placed), [false; 3]);
        assert_eq!(refusals(), []);
    });
}

#[test]
fn the_outer_area_of_a_pool_lies_on_the_floor_above_it() {
    // Pools and built fountains stand in the same list.
    let pool = (managers::POOLS_TYPE, 7);
    let ends = [end(1.771, 0), end(2.746, -1)];
    with_owner(Some(pool), &[1, 1, 6, 0xE], ends, -1, |package| {
        for (side, rows) in [("Outside", [false, true]), ("Inside", [true, false])] {
            let lane = name("Pool", side);
            assert_eq!(
                footprints::enable(OWNER, lane, true),
                footprints::ENABLE_CHANGED
            );
            let at = if side == "Outside" { 1.8 } else { 2.7 };
            let placed = [-1, 0].map(|level| covers(package, OtherAreas::Placement, at, level));
            assert_eq!(placed, rows, "{side}");
            assert_eq!(
                footprints::enable(OWNER, lane, false),
                footprints::ENABLE_CHANGED
            );
        }
        assert_eq!(refusals(), []);
    });
}

#[test]
fn stairs_have_no_area_for_a_script() {
    let ends = [end(1.78, 0), end(2.18, 0)];
    with_owner(None, &[6, 0xE], ends, 0, |_| {
        let lane = name("Platform", "Outside");
        let unchanged = footprints::ENABLE_UNCHANGED;
        // Words of an unknown kind of object.
        assert_eq!(footprints::enable(OWNER, lane, true), unchanged);
        assert_eq!(refusals(), [(CALLS[0].to_owned(), 1)]);
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.unimplemented.clear();
            let point = lot::ModularStairPoint {
                x: 1.,
                z: 1.,
                level: 0,
            };
            let stair = lot::ModularStairPlacement {
                id: 1,
                owner: OWNER,
                orientation: 0,
                from: point,
                to: lot::ModularStairPoint { level: 1, ..point },
                state: None,
            };
            reader.routing.as_mut().unwrap().add_stair(LOT, stair);
        }
        assert_eq!(footprints::enable(OWNER, lane, true), unchanged);
        assert_eq!(footprints::is_enabled(OWNER, lane), 0);
        assert_eq!(footprints::reset(OWNER), 1);
        assert_eq!(refusals(), []);
    });
}

/// A build edit can take the lane away while a Sim is on it. The original
/// switches the areas it finds under the name, and here it finds none.
#[test]
fn a_lane_that_is_gone_is_left_alone() {
    let lists = [
        ("Platform", managers::PLATFORMS_TYPE, 1),
        ("Pool", managers::POOLS_TYPE, 7),
    ];
    for (kind, type_id, version) in lists {
        let ends = [end(1.78, 0), end(2.18, 0)];
        with_owner(Some((type_id, version)), &[1, 1, 6, 0xE], ends, 0, |_| {
            let gone = crate::object_factory::override_id(&format!("RoutingSlot_{kind}_Outside7"));
            let lane = name(kind, "Outside");
            assert_eq!(
                footprints::enable(OWNER, lane, true),
                footprints::ENABLE_CHANGED
            );
            for to in [true, false] {
                assert_eq!(
                    footprints::enable(OWNER, gone, to),
                    footprints::ENABLE_UNCHANGED
                );
            }
            assert_eq!(footprints::is_enabled(OWNER, gone), 0);
            // The lane that is left keeps its state.
            assert_eq!(footprints::is_enabled(OWNER, lane), 1);
            assert_eq!(refusals(), [], "{kind}");
        });
    }
}

/// The original builds the areas anew when it loads the lot.
#[test]
fn a_lane_that_was_open_in_the_save_is_closed() {
    let platform = (managers::PLATFORMS_TYPE, 1);
    let ends = [end(1.78, 0), end(2.18, 0)];
    with_owner(Some(platform), &[6, 0xE, 5, 1], ends, 0, |package| {
        let lane = name("Platform", "Outside");
        let placed = || covers(package, OtherAreas::Placement, 1.8, 0);
        let changed = footprints::ENABLE_CHANGED;
        assert!(!placed());
        assert!(covers(package, OtherAreas::Routing, 1.4, 0));
        assert_eq!(footprints::is_enabled(OWNER, lane), 0);
        assert_eq!(footprints::enable(OWNER, lane, true), changed);
        assert!(placed());
        assert_eq!(footprints::enable(OWNER, lane, false), changed);
        assert!(!placed());
        assert_eq!(refusals(), []);
    });
}

#[test]
fn the_areas_follow_their_owner_its_lanes_and_its_end() {
    use crate::saved_native_reader::{destroy_saved, set_object_position};
    let platform = (managers::PLATFORMS_TYPE, 1);
    let ends = [end(1.78, 0), end(2.18, 0)];
    with_owner(Some(platform), &[6, 0xE, 1, 1], ends, 0, |package| {
        let lane = name("Platform", "Outside");
        let placed = || [1.3, 2.2, 3.2].map(|x| covers(package, OtherAreas::Placement, x, 0));
        let changed = footprints::ENABLE_CHANGED;
        let portals = |run: &dyn Fn(&mut crate::saved_world_routing::SavedWorldRouting)| {
            let mut readers = READERS.lock().unwrap();
            run(readers.active.as_mut().unwrap().routing.as_mut().unwrap());
        };
        let remove = || portals(&|routing| assert!(routing.remove_portals(LOT, OWNER)));

        // An open area moves with its owner, which can move only without
        // portals. The script still closes it then.
        assert_eq!(footprints::enable(OWNER, lane, true), changed);
        assert_eq!(placed(), [true, true, false]);
        remove();
        set_object_position(OWNER, [2., 5., 0.]);
        assert_eq!(placed(), [false, false, true]);
        set_object_position(OWNER, [1., 5., 0.]);
        assert_eq!(footprints::enable(OWNER, lane, false), changed);

        // The lane is gone with its portal, and another one has its own place.
        let unchanged = footprints::ENABLE_UNCHANGED;
        assert_eq!(footprints::enable(OWNER, lane, true), unchanged);
        assert_eq!(refusals(), []);
        portals(&|routing| {
            let [start, end] = [end(2.78, 0), end(3.18, 0)];
            let portal = PortalCost {
                owner: OWNER,
                start,
                end,
                cost: 6.,
            };
            assert!(routing.add_portal(LOT, portal));
        });
        assert_eq!(footprints::enable(OWNER, lane, true), changed);
        assert_eq!(placed(), [false, false, true]);

        remove();
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .pending_adds_started = true;
        assert!(destroy_saved(OWNER).unwrap().is_some());
        assert_eq!(placed(), [false; 3]);
        assert!(READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .lanes
            .is_empty());
    });
}
