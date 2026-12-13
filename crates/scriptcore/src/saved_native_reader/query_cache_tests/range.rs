//! Spatial counts use the same hit geometry as array queries, but need
//! only membership and must not see pending simulator additions.

use super::*;

#[test]
fn counts_do_not_depend_on_the_order_of_proven_hits() {
    let mut hits = QueryCandidates {
        kind: QueryKind::Count,
        ..Default::default()
    };
    hits.add_range_matches([
        (1, Some(true), true, None),
        (2, Some(true), true, Some(IndexNode(vec![0]))),
        (3, Some(true), false, None),
        (4, Some(false), true, None),
        (5, None, true, None),
        (1, Some(true), true, None),
    ]);
    assert_eq!(hits.confirmed, [1, 2, 1]);
    assert_eq!(hits.uncertain, [5]);
}

#[test]
fn range_counts_update_membership_after_the_spatial_cache_is_built() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let shown = NativeSpatialComponents {
        physics_visible_for_los: Some(true),
        query_visible: true,
        tree: true,
        ..Default::default()
    };
    let hidden = NativeSpatialComponents {
        query_visible: false,
        ..shown
    };
    let centre = [22., 2., 21.];
    let world = NativeObjects::from_saved([
        placed(1, centre, shown, None),
        placed(2, [25.5, 2., 21.], shown, None),
        placed(3, [22., 2., 23.], shown, None),
        placed(4, [22., 2., 25.], shown, None),
        placed(5, centre, hidden, None),
    ])
    .unwrap();
    let reader = mount(world, HashMap::new());
    let handle = reader.handle();
    let mut value = 0u8;
    let token = std::ptr::from_mut(&mut value).cast();
    let published = |radius| {
        let candidates = range_query_candidates(centre, radius, QueryKind::Count).unwrap();
        assert!(candidates.uncertain.is_empty());
        candidates.confirmed
    };
    assert!(published(3.5).is_empty());
    let mut tables = SimulatorTables::after_pending_adds(handle, &[1, 2, 4, 5]).unwrap();
    tables.add_created(3).unwrap();
    crate::simulator_table::install(tables);
    assert_eq!(published(3.5), [1, 2]);
    assert_eq!(published(3.49), [1]);
    assert_eq!(published(0.), [1]);
    let collected = range_query_candidates(centre, 3.5, QueryKind::Collect).unwrap();
    assert!(collected.confirmed.contains(&3) || collected.uncertain.contains(&3));
    crate::simulator_table::with(handle, |tables| {
        tables.destroy(1);
        tables.destroy(2);
    })
    .unwrap();
    assert_eq!(count_in_range(token, centre, 3.5), 0);
    assert!(published(3.5).is_empty());
    crate::simulator_table::install(SimulatorTables::after_pending_adds(handle, &[3]).unwrap());
    assert_eq!(published(3.5), [3]);
    assert_eq!(count_in_range(token, centre, -1.), 0);
    assert_eq!(count_in_range(std::ptr::null_mut(), centre, 3.5), 0);
}
