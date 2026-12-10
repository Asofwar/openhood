use std::{env, fs};

use oh_dbpf::{Package, Tgi};
use oh_formats::{save_objects, types::OBJS};

// SimClockUtils.Write stores CurrentTicks as the only Int64 in its typed body.
fn saved_ticks() -> i64 {
    let path = env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("set OPENHOOD_TEST_SAVE_WORLD");
    let package = Package::open(path).unwrap();
    let graph_key = Tgi {
        type_id: OBJS,
        group: 0,
        instance: 1,
    };
    let entry = package
        .entries()
        .iter()
        .find(|e| e.tgi == graph_key)
        .unwrap();
    let bytes = package.read(entry).unwrap();
    let graph = save_objects::parse(&bytes).unwrap();
    let class = graph
        .classes()
        .position(|c| c.plain_name() == Some("Sims3.Gameplay.Utilities.SimClockUtils"))
        .unwrap();
    let mut clocks = (0..graph.record_count())
        .filter_map(|i| graph.typed_record(i))
        .filter(|(key, _)| *key == class);
    let (_, body) = clocks.next().expect("saved calendar");
    assert!(clocks.next().is_none(), "more than one saved calendar");
    i64::from_le_bytes(body.try_into().expect("expected one persisted Int64"))
}

#[test]
#[ignore = "requires the P01 Aurora Skies NHD"]
fn p01_persisted_calendar() {
    assert_eq!(saved_ticks(), 27593);
}

#[test]
#[ignore = "requires the NHD and its boot log with OPENHOOD_SCOPED_SAVED_TASK_PROBE=1"]
fn restored_clock_matches_its_saved_record() {
    let path = env::var_os("OPENHOOD_TEST_BOOT_LOG").expect("set OPENHOOD_TEST_BOOT_LOG");
    let log = fs::read_to_string(path).unwrap();
    let mut snapshots = log
        .lines()
        .filter_map(|line| line.strip_prefix("BOOT_STAGE\tsaved calendar current="));
    let snapshot = snapshots
        .next()
        .expect("missing post-load calendar snapshot");
    assert!(
        snapshots.next().is_none(),
        "expected a single saved world in the boot log"
    );
    let (current, rest) = snapshot.split_once(" start=").unwrap();
    let (start, rest) = rest.split_once(" advanced=").unwrap();
    let (advanced, scheduler) = rest.split_once(" scheduler=").unwrap();
    let current: i64 = current.parse().unwrap();
    assert_eq!(current, saved_ticks());
    assert_eq!(
        current,
        start.parse::<i64>().unwrap()
            + advanced.parse::<i64>().unwrap()
            + scheduler.parse::<i64>().unwrap()
    );
}
