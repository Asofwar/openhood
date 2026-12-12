use super::*;
use abi::{NeedSimModelV1, SimArrayV1, SimSinkV2};

extern "system" fn source(
    lot: u64,
    need: Option<NeedSimModelV1>,
    sink: Option<SimSinkV2>,
    ctx: *mut c_void,
) -> i32 {
    let (Some(need), Some(sink)) = (need, sink) else {
        return -1;
    };
    let mut actor = SimActorV2 {
        guid: 0x1_0000_0009,
        handle: 17,
        level: if lot == 6 { 2 } else { -1 },
        world: [[0.; 3]; 4],
        samples: SimArrayV1 {
            data: std::ptr::null(),
            len: 0,
        },
        status: abi::BUILDING,
        model: std::ptr::null(),
    };
    if need(ctx, actor.guid, actor.handle) != 1 {
        return -1;
    }
    sink(ctx, &actor);
    actor.guid = 0x2_0000_0009;
    actor.handle = 18;
    actor.status = abi::FAILED;
    if lot == 7 {
        actor.level = 0;
    }
    sink(ctx, &actor);
    actor.guid = 0x3_0000_0009;
    actor.handle = 19;
    actor.status = match lot {
        1 | 2 | 6 | 7 => abi::UNPLACED,
        3 | 4 => abi::READY,
        _ => u32::MAX,
    };
    if lot == 4 {
        actor.samples.len = 1;
    }
    sink(ctx, &actor);
    if lot == 2 {
        4
    } else {
        3
    }
}

#[test]
fn reports_unready_nodes_and_rejects_incomplete_or_invalid_frames() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let vfs = Vfs::with_cache(Vec::new(), &scratch.path().join("index"))?;
    let active = BTreeMap::new();
    let rooted = |level: i32| (0..=2).contains(&level);
    let (ready, stats) = read_frame(source, 1, &vfs, &active, &rooted)?;
    assert!(
        !stats.detail_pending,
        "basement is outside the scanned floors"
    );
    let (_, above) = read_frame(source, 6, &vfs, &active, &rooted)?;
    assert!(
        above.detail_pending,
        "a building Sim under a floor root blocks"
    );
    let (_, failed) = read_frame(source, 7, &vfs, &active, &rooted)?;
    assert_eq!(failed.failed, 1);
    assert!(
        !failed.detail_pending,
        "failed assembly has no active request"
    );
    assert!(ready.is_empty());
    assert_eq!(
        (stats.placed, stats.building, stats.failed, stats.unplaced),
        (3, 1, 1, 1)
    );
    for lot in 2..=5 {
        assert!(read_frame(source, lot, &vfs, &active, &rooted).is_err());
    }
    Ok(())
}
