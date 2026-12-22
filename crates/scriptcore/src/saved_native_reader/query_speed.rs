//! Offline timing of range queries in a mounted save.
//!
//! After each kind of edit the queries of a play session are repeated. The
//! first one pays for whatever the edit dropped. Every answer is compared
//! with the reference, which evaluates all records afresh.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use super::*;

const RADII: [f32; 5] = [2., 5., 10., 25., 100.];

fn with_reader<R>(f: impl FnOnce(&mut Reader) -> R) -> R {
    let mut readers = READERS.lock().expect("reader lock");
    f(readers.active.as_mut().expect("mounted reader"))
}

/// Placed objects that `wanted` accepts, in handle order.
fn placed(wanted: impl Fn(&NativeObjectState) -> bool) -> Vec<(u64, [f32; 3])> {
    with_reader(|reader| {
        (0..u32::try_from(reader.world.len() * 2).expect("object count"))
            .filter_map(|handle| reader.world.get(handle))
            .filter(|object| wanted(object))
            .filter_map(|object| Some((object.guid, object.world_position()?)))
            .collect()
    })
}

/// Set while queries are timed.
static TIMED: AtomicBool = AtomicBool::new(false);

/// Compares a cache brought up to date in part with one built afresh.
pub(super) fn assert_rebuilt(cache: &RangeCache, reader: &Reader) {
    if TIMED.load(Ordering::Relaxed) {
        return;
    }
    let parts = |cache: &RangeCache| {
        let records: Vec<_> = (0..cache.guids.len())
            .filter(|&at| cache.guids[at] != RangeCache::GONE)
            .map(|at| {
                let record = format!("{:?}", cache.records[at]);
                (cache.guids[at], cache.visible[at], record)
            })
            .collect();
        (records, cache.grid.filed(|at| cache.guids[at as usize]))
    };
    let ((records, grid), (fresh, fresh_grid)) = (parts(cache), parts(&RangeCache::new(reader)));
    for (kept, fresh) in records.iter().zip(&fresh) {
        assert_eq!(kept, fresh, "a range record kept past a change");
    }
    assert_eq!(records.len(), fresh.len(), "range records");
    assert_eq!(grid, fresh_grid, "range grid");
}

/// Brings the range records up to date and compares answers with the
/// reference. `partly` tells whether only the changed objects may be built.
pub(crate) fn assert_range_follows(what: &str, partly: bool) {
    with_reader(|reader| {
        {
            let mut cache = reader.query_cache.borrow_mut();
            let kept = cache.range.take().expect("range records in use");
            cache.range = kept.refreshed(reader);
            assert_eq!(cache.range.is_some(), partly, "{what}");
        }
        for centre in [[0.; 3], [1.5, 5., 1.5], [8., 5., 6.], [12., 5., 6.]] {
            for radius in RADII {
                let mut cached = QueryCandidates::default();
                let mut reference = QueryCandidates::default();
                range_candidates_cached(reader, centre, radius, &mut cached);
                range_candidates_reference(reader, centre, radius, &mut reference);
                assert_eq!(cached.confirmed, reference.confirmed, "{what}");
                assert_eq!(cached.uncertain, reference.uncertain, "{what}");
            }
        }
    });
}

#[derive(Default)]
struct Times {
    first: Vec<Duration>,
    later: Vec<Duration>,
    matches: usize,
}

impl Times {
    /// Asks around `center`, once after the edit and once more.
    fn ask(&mut self, center: [f32; 3], radius: f32) {
        with_reader(|reader| {
            for times in [&mut self.first, &mut self.later] {
                let mut found = QueryCandidates::default();
                let started = Instant::now();
                range_candidates_cached(reader, center, radius, &mut found);
                times.push(started.elapsed());
                let mut expected = QueryCandidates::default();
                range_candidates_reference(reader, center, radius, &mut expected);
                assert_eq!(
                    (&found.confirmed, &found.uncertain),
                    (&expected.confirmed, &expected.uncertain),
                    "{center:?} {radius}"
                );
                self.matches += found.confirmed.len();
            }
        });
    }

    fn print(mut self, stage: &str) {
        let line = |times: &mut Vec<Duration>| {
            times.sort_unstable();
            let us = |time: Duration| time.as_secs_f64() * 1e6;
            let mean = us(times.iter().sum()) / times.len() as f64;
            format!("mean {mean:.1} p50 {:.1}", us(times[times.len() / 2]))
        };
        let (first, later) = (line(&mut self.first), line(&mut self.later));
        println!(
            "RANGE_SPEED {stage}: first {first} | repeated {later} us, {} queries, {} matches",
            self.first.len() * 2,
            self.matches
        );
    }
}

fn after_each(stage: &str, objects: &[(u64, [f32; 3])], edit: impl Fn(u64, [f32; 3])) {
    let mut times = Times::default();
    for (index, &(guid, at)) in objects.iter().enumerate() {
        edit(guid, at);
        times.ask(at, RADII[index % RADII.len()]);
    }
    times.print(stage);
}

/// Times the parts of a rebuild and names what cannot be measured exactly.
fn rebuild() {
    with_reader(|reader| {
        let started = Instant::now();
        let mut cache = RangeCache::new(reader);
        for _ in 1..20 {
            cache = RangeCache::new(reader);
        }
        let whole = started.elapsed() / 20;
        let started = Instant::now();
        for _ in 0..20 {
            for &guid in &cache.guids {
                std::hint::black_box(RangeRecord::new(reader, guid));
            }
        }
        let records = started.elapsed() / 20;
        let started = Instant::now();
        for _ in 0..20 {
            let reaches = cache.records.iter().map(RangeRecord::reach);
            std::hint::black_box(query_index::SpatialGrid::new(reaches));
        }
        let grid = started.elapsed() / 20;
        let count = |wanted: fn(&RangeRecord) -> bool| {
            cache.records.iter().filter(|record| wanted(record)).count()
        };
        println!(
            "RANGE_SPEED rebuild {whole:?}: records {records:?}, grid {grid:?}; {} records, {} never, {} unshaped, {} open, {} created",
            cache.records.len(),
            count(|r| matches!(r, RangeRecord::Never)),
            count(|r| matches!(r, RangeRecord::Unshaped(_))),
            count(|r| matches!(r, RangeRecord::Measured { margin, .. } if *margin != 0.)),
            reader.dynamic.len(),
        );
    });
}

pub(crate) fn time_range_queries() {
    TIMED.store(true, Ordering::Relaxed);
    with_reader(|reader| reader.pending_adds_started = true);
    let sims = placed(|object| object.spatial.sim);
    let things: Vec<_> = placed(|object| !object.spatial.sim && object.spatial.model)
        .into_iter()
        .step_by(97)
        .collect();
    let lamps: Vec<_> = placed(|object| object.lighting_dimmer.is_some())
        .into_iter()
        .step_by(7)
        .collect();
    println!(
        "RANGE_SPEED sims={} things={} lamps={}",
        sims.len(),
        things.len(),
        lamps.len()
    );
    rebuild();
    after_each("untouched", &sims, |_, _| ());
    after_each("moved sim", &sims, |guid, [x, y, z]| {
        set_object_position(guid, [x + 0.25, y, z]);
    });
    after_each("turned sim", &sims, |guid, _| {
        motion::set_object_rotation(guid, 0.5);
    });
    after_each("moved thing", &things, |guid, [x, y, z]| {
        set_object_position(guid, [x + 0.25, y, z]);
    });
    after_each("hidden thing", &things, |guid, _| {
        set_object_hidden(guid, 1)
    });
    after_each("shown thing", &things, |guid, _| set_object_hidden(guid, 0));
    after_each("dimmed lamp", &lamps, |guid, _| set_light_dimmer(guid, 0.5));
    after_each("material blends", &sims, |_, _| {
        with_reader(|reader| reader.world.advance_material_blends(0.02));
    });
    after_each("destroyed thing", &things, |guid, _| {
        let _ = destroy_saved(guid);
    });
}
