use oh_dbpf::Package;
use oh_formats::save_native::{
    self,
    route::{self, DestinationShape, Error, ROUTE_GOAL_TYPE, ROUTE_TYPE},
};
use proptest::prelude::*;
use std::{collections::BTreeSet, env, path::PathBuf};

fn words(bytes: &mut Vec<u8>, values: impl IntoIterator<Item = u32>) {
    bytes.extend(values.into_iter().flat_map(u32::to_le_bytes));
}

fn objects(bytes: &mut Vec<u8>, values: impl IntoIterator<Item = u64>) {
    bytes.extend(values.into_iter().flat_map(u64::to_le_bytes));
}

fn floats(bytes: &mut Vec<u8>, values: impl IntoIterator<Item = f32>) {
    bytes.extend(values.into_iter().flat_map(f32::to_le_bytes));
}

fn route_sample() -> Vec<u8> {
    let mut bytes = 8u16.to_le_bytes().to_vec();
    words(&mut bytes, [1, 5, 0]);
    objects(&mut bytes, [32, 33]);
    words(&mut bytes, [2, 1, 6, 7, 8, 9, 0x0538_3c7f, 10, 11, 12, 13]);
    bytes.extend(5u16.to_le_bytes());
    objects(&mut bytes, [19, 20, 21]);
    words(&mut bytes, [3]);
    objects(&mut bytes, [u64::MAX, 0, 7]);
    words(&mut bytes, [2]);
    objects(&mut bytes, [41, 42, 99]);
    words(&mut bytes, [0, 0x0538_3d30, 17]);
    floats(&mut bytes, [0.5; 16]);
    words(&mut bytes, [1, 0x0538_3dc9, 1]);
    floats(&mut bytes, [25.0, 26.0, 27.0, 28.0]);
    objects(&mut bytes, [51]);
    bytes.push(1);
    words(&mut bytes, [29]);
    bytes
}

fn goal_sample() -> Vec<u8> {
    let mut bytes = 6u16.to_le_bytes().to_vec();
    words(&mut bytes, [4, 4]);

    words(&mut bytes, [0x0721_6ab6, 1]);
    floats(&mut bytes, [2.0]);
    words(&mut bytes, [1]);
    floats(&mut bytes, [0.5, 10.0, 11.0, 12.0, 20.0, 21.0, 22.0]);

    words(&mut bytes, [0x0721_6abf, 2]);
    floats(&mut bytes, [3.0]);
    words(&mut bytes, [0]);
    objects(&mut bytes, [45]);

    words(&mut bytes, [0x0721_6a82, 3]);
    floats(&mut bytes, [4.0]);
    words(&mut bytes, [0]);
    floats(&mut bytes, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    objects(&mut bytes, [46]);
    words(&mut bytes, [12]);
    floats(&mut bytes, [1.5, 2.5, 3.5, 4.5, 5.5, 6.5]);

    words(&mut bytes, [0x0721_6aad, 4]);
    floats(&mut bytes, [5.0]);
    words(&mut bytes, [0]);
    objects(&mut bytes, [47, 48]);
    words(&mut bytes, [91]);
    bytes.push(0);
    words(&mut bytes, [1, 92]);
    floats(&mut bytes, [-1.0]);

    words(&mut bytes, [2]);
    objects(&mut bytes, [49, 50]);
    words(&mut bytes, [2]);
    floats(&mut bytes, [6.0, 7.0]);
    bytes
}

fn envelope(route: &[u8], goal: &[u8], goal_type: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    words(&mut bytes, [1, 0]);
    bytes.extend(b"NOBJ");
    words(&mut bytes, [0x101, 2, 28, 0, 44, 44]);
    words(&mut bytes, [ROUTE_TYPE, 0, goal_type, route.len() as u32]);
    bytes.extend(route);
    bytes.extend(goal);
    bytes
}

#[test]
fn decodes_route_using_counted_offsets_and_resolves_exact_goal_type() {
    let route = route_sample();
    let goal = goal_sample();
    let bytes = envelope(&route, &goal, ROUTE_GOAL_TYPE);
    let table = save_native::parse(&bytes).unwrap();
    let route = route::parse_route(table.get(0).unwrap().bytes).unwrap();

    assert_eq!(route.initial_arrays, [vec![5], vec![]]);
    assert_eq!(route.filter.leading_lists[1], [41, 42]);
    assert_eq!(route.filter.leading_objects, [19, 20, 21]);
    assert_eq!(route.filter.leading_lists[0], [u64::MAX, 0, 7]);
    assert_eq!(route.filter.trailing_object, 99);
    assert_eq!(route.goal_ordinal, Some(1));
    assert_eq!(route.matrix, Some([0.5; 16]));
    assert_eq!(route.positions, [[25.0, 26.0, 27.0, 28.0]]);
    assert_eq!(route.position_objects, [51]);
    assert_eq!(route.position_flag, Some(true));
    assert_eq!(route.final_word, 29);

    let linked = route.linked_goal(&table).unwrap().unwrap();
    assert_eq!(linked.trailing_values, [6.0, 7.0]);
    assert_eq!(linked.destinations[0].tag, 1);
    assert_eq!(linked.destinations[0].weight, 2.0);
    assert_eq!(linked.destinations[0].score_function_weights, [0.5]);
    assert_eq!(
        linked
            .destinations
            .iter()
            .map(|destination| &destination.shape)
            .collect::<Vec<_>>(),
        [
            &DestinationShape::Point {
                position: [10.0, 11.0, 12.0],
                direction: [20.0, 21.0, 22.0],
            },
            &DestinationShape::Lot { lot_id: 45 },
            &DestinationShape::Radial {
                cone_vector: [1.0, 2.0, 3.0],
                center_point: [4.0, 5.0, 6.0],
                target_id: 46,
                facing_preference: 12,
                cone_angle_radians: 1.5,
                min_radius: 2.5,
                max_radius: 3.5,
                preferred_radius: 4.5,
                preferred_spacing: 5.5,
                vertical_raycast_offset: 6.5,
            },
            &DestinationShape::SlotArray {
                object_fields: [47, 48],
                slot_type: 91,
                flag: false,
                slots: vec![(92, -1.0)],
            },
        ]
    );

    let wrong = envelope(&route_sample(), &goal, ROUTE_TYPE);
    assert_eq!(
        route.linked_goal(&save_native::parse(&wrong).unwrap()),
        Err(Error::InvalidGoalLink(1))
    );
}

#[test]
fn rejects_unverified_versions_and_incomplete_or_extra_sections() {
    let mut route = route_sample();
    let mut goal = goal_sample();
    for length in 0..route.len() {
        assert!(route::parse_route(&route[..length]).is_err());
    }
    for length in 0..goal.len() {
        assert!(route::parse_goal(&goal[..length]).is_err());
    }
    route.push(0);
    assert_eq!(route::parse_route(&route), Err(Error::Trailing("route")));
    goal[2] = 1;
    assert_eq!(
        route::parse_goal(&goal),
        Err(Error::Version {
            kind: "route goal destination",
            version: 1,
        })
    );
}

/// The layouts of routes in installed worlds, with invented values.
#[test]
fn decodes_the_older_layouts_of_installed_worlds() {
    let head = |version: u16| {
        let mut bytes = version.to_le_bytes().to_vec();
        words(&mut bytes, [0, 0]);
        objects(&mut bytes, [32, 33]);
        words(&mut bytes, [0, 7, 8, 9, 0x0538_3c7f, 10, 11, 12]);
        bytes
    };
    let mut oldest = head(4);
    oldest.extend(1u16.to_le_bytes());
    words(&mut oldest, [19]);
    objects(&mut oldest, [21]);
    words(&mut oldest, [0, 0, 0x0538_3d30, 1, 5, 0x0538_3dc9]);
    let route = route::parse_route(&oldest).unwrap();
    assert_eq!(route.filter_words, [10, 11, 12, 0]);
    assert_eq!(route.filter.leading_objects, [19, 0, 21]);
    assert_eq!(route.filter.trailing_object, 0);
    assert_eq!(route.goal_ordinal, Some(5));
    assert!(route.positions.is_empty());

    let mut middle = head(6);
    middle.extend(3u16.to_le_bytes());
    objects(&mut middle, [19, 21]);
    words(&mut middle, [0, 0]);
    objects(&mut middle, [99]);
    words(&mut middle, [0x0538_3d30, 0, 0x0538_3dc9, 0]);
    let route = route::parse_route(&middle).unwrap();
    assert_eq!(route.filter.leading_objects, [19, 0, 21]);
    assert_eq!(route.filter.trailing_object, 99);
    let count = middle.len() - 4;
    middle[count] = 1;
    assert!(route::parse_route(&middle).is_err());

    // Version 8 with the filter of version 4, which has a last list.
    let mut newest = head(8);
    words(&mut newest, [13]);
    newest.extend(4u16.to_le_bytes());
    objects(&mut newest, [19, 21]);
    words(&mut newest, [0, 0]);
    objects(&mut newest, [99]);
    words(&mut newest, [1]);
    objects(&mut newest, [77]);
    words(&mut newest, [0x0538_3d30, 0, 0x0538_3dc9, 0, 29]);
    let route = route::parse_route(&newest).unwrap();
    assert_eq!(route.filter.leading_objects, [19, 0, 21]);
    assert_eq!(route.filter.trailing_list, [77]);
    assert_eq!(route.final_word, 29);

    let mut goal = 6u16.to_le_bytes().to_vec();
    words(&mut goal, [2, 1, 0x0721_6aad, 4]);
    floats(&mut goal, [5.0]);
    words(&mut goal, [0]);
    objects(&mut goal, [47, 48]);
    words(&mut goal, [1, 92]);
    floats(&mut goal, [-1.0]);
    words(&mut goal, [2]);
    objects(&mut goal, [49, 50]);
    words(&mut goal, [0]);
    let goal = route::parse_goal(&goal).unwrap();
    assert_eq!(goal.destination_version, 4);
    assert_eq!(
        goal.destinations[0].shape,
        DestinationShape::SlotArray {
            object_fields: [47, 48],
            slot_type: 0,
            flag: false,
            slots: vec![(92, -1.0)],
        }
    );
}

proptest! {
    #[test]
    fn malformed_route_payloads_do_not_panic(
        input in prop::collection::vec(any::<u8>(), 0..512),
        mutations in prop::collection::vec((any::<usize>(), any::<u8>()), 0..16),
    ) {
        let _ = route::parse_route(&input);
        let _ = route::parse_goal(&input);
        let mut route_bytes = route_sample();
        let mut goal_bytes = goal_sample();
        for (offset, value) in mutations {
            let route_index = offset % route_bytes.len();
            let goal_index = offset % goal_bytes.len();
            route_bytes[route_index] ^= value;
            goal_bytes[goal_index] ^= value;
        }
        let _ = route::parse_route(&route_bytes);
        let _ = route::parse_goal(&goal_bytes);
    }
}

#[test]
#[ignore = "requires the locally installed game and its Aurora Skies P01 save"]
fn reads_all_routes_and_goals_in_the_local_slot() {
    assert!(
        PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").expect("set OPENHOOD_GAME_DIR")).is_dir()
    );
    let world = PathBuf::from(
        env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("set OPENHOOD_TEST_SAVE_WORLD"),
    );
    let package = Package::open(&world).unwrap();
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == save_native::NATIVE_PAYLOAD_KEY)
        .unwrap();
    let bytes = package.read(entry).unwrap();
    let table = save_native::parse(&bytes).unwrap();
    let mut goals = BTreeSet::new();
    let mut routes = 0;
    for (ordinal, payload) in table
        .iter()
        .filter(|(_, payload)| payload.type_id == ROUTE_TYPE)
    {
        let route = route::parse_route(payload.bytes)
            .unwrap_or_else(|error| panic!("route ordinal {ordinal}: {error}"));
        let goal_ordinal = route.goal_ordinal.unwrap();
        let _ = route
            .linked_goal(&table)
            .unwrap_or_else(|error| panic!("goal ordinal {goal_ordinal}: {error}"))
            .unwrap();
        goals.insert(goal_ordinal);
        routes += 1;
    }
    assert_eq!(routes, 19);
    assert_eq!(goals.len(), 19);
    assert_eq!(
        goals,
        table
            .iter()
            .filter_map(|(ordinal, payload)| (payload.type_id == ROUTE_GOAL_TYPE).then_some(ordinal))
            .collect()
    );
    println!("Decoded {routes} routes and {} linked goals", goals.len());
}
