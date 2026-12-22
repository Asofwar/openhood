//! Offline timing of range queries in a mounted save.
//!
//! After each kind of edit the queries of a play session are repeated. The
//! first one pays for whatever the edit dropped. Every answer is compared
//! with the reference, which evaluates all records afresh.

use std::{
    collections::{BTreeMap, BTreeSet},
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

pub(super) fn timed() -> bool {
    TIMED.load(Ordering::Relaxed)
}

/// Compares a cache brought up to date in part with one built afresh.
pub(super) fn assert_rebuilt(cache: &RangeCache, reader: &Reader) {
    if timed() {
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

/// The objects with a range record, in index order.
pub(crate) fn range_order() -> Vec<u64> {
    with_reader(|reader| {
        let cache = reader.query_cache.borrow();
        let guids = &cache.range.as_ref().expect("range records in use").guids;
        let live = guids.iter().filter(|&&guid| guid != RangeCache::GONE);
        live.copied().collect()
    })
}

/// Brings the range records up to date and compares answers with the
/// reference. `partly` tells whether only the changed objects may be built,
/// and `changed` which records come, go or differ, by GUID.
pub(crate) fn assert_range_follows(what: &str, partly: bool, changed: &[u64]) {
    let records = |cache: &RangeCache| -> BTreeMap<u64, (bool, String)> {
        let live = cache.spatial.iter();
        live.map(|(&guid, &at)| {
            let record = format!("{:?}", cache.records[at]);
            (guid, (cache.visible[at], record))
        })
        .collect()
    };
    with_reader(|reader| {
        {
            let mut cache = reader.query_cache.borrow_mut();
            let kept = cache.range.take().expect("range records in use");
            let before = records(&kept);
            let next = kept.refreshed(reader);
            assert_eq!(next.is_some(), partly, "{what}");
            let next = next.unwrap_or_else(|| RangeCache::new(reader));
            let after = records(&next);
            let known: BTreeSet<_> = before.keys().chain(after.keys()).collect();
            let differ = known
                .into_iter()
                .filter(|&id| before.get(id) != after.get(id));
            assert_eq!(differ.copied().collect::<Vec<_>>(), changed, "{what}");
            cache.range = Some(next);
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

/// Times the full walks `OPENHOOD_QUERY_CACHE=check` adds to each query.
fn full_walks(sims: &[(u64, [f32; 3])]) {
    with_reader(|reader| {
        let started = Instant::now();
        for &(_, at) in sims {
            range_candidates_reference(reader, at, 10., &mut QueryCandidates::default());
        }
        let range = started.elapsed() / sims.len() as u32;
        let lots: Vec<_> = reader.lot_ids.iter().copied().collect();
        let time = |room: i32, walk: fn(&Reader, u64, i32, &mut QueryCandidates)| {
            let started = Instant::now();
            for &lot in &lots {
                walk(reader, lot, room, &mut QueryCandidates::default());
            }
            started.elapsed() / lots.len() as u32
        };
        println!(
            "RANGE_SPEED full walk per query: range {range:?}, lot {:?}, lot room 0 {:?}; {} lots",
            time(-1, lot_roster::lot_candidates_reference),
            time(0, lot_roster::lot_candidates_reference),
            lots.len()
        );
    });
}

/// Times what a frame of an animation costs the queries: the two saved links
/// to a bone move, then every kind of query is asked once. `told` repeats it
/// with the revision a change of the Transform would take.
fn bone_frames(sims: &[(u64, [f32; 3])], told: bool) {
    let links: Vec<_> = with_reader(|reader| {
        let links = reader.world.iter().filter_map(|object| {
            let link = object.transform?.parent?;
            (link.flags[1] != 0).then_some((object.guid, link))
        });
        links.collect()
    });
    let (mut shown, mut asked) = (Vec::new(), Vec::new());
    for (frame, &(_, at)) in sims.iter().cycle().take(200).enumerate() {
        with_reader(|reader| {
            let started = Instant::now();
            for &(child, link) in &links {
                let side = 0.01 * frame as f32;
                let bone = [[1., 0., 0., side], [0., 1., 0., 1.], [0., 0., 1., 0.]];
                slot_links::show_frame(reader, child, link, bone).expect("bone frame");
                if told {
                    reader.touch(child);
                }
            }
            shown.push(started.elapsed());
            let started = Instant::now();
            let mut found = QueryCandidates::default();
            range_candidates_cached(reader, at, 10., &mut found);
            with_query_cache(reader, |cache| {
                cache.lots(reader);
                for point in [false, true] {
                    cache.sight_scene(reader, point);
                }
            });
            asked.push(started.elapsed());
        });
    }
    let line = |times: &mut Vec<Duration>| {
        times.sort_unstable();
        let mean = times.iter().sum::<Duration>() / times.len() as u32;
        format!("mean {mean:.1?} p50 {:.1?}", times[times.len() / 2])
    };
    println!(
        "BONE_FRAME told={told} joints={} links={} shown {} | queries after it {}",
        with_reader(|reader| reader.slot_joints.len()),
        links.len(),
        line(&mut shown),
        line(&mut asked)
    );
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
    full_walks(&sims);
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
    bone_frames(&sims, true);
    bone_frames(&sims, false);
    after_each("material blends", &sims, |_, _| {
        with_reader(|reader| reader.world.advance_material_blends(0.02));
    });
    after_each("destroyed thing", &things, |guid, _| {
        let _ = destroy_saved(guid);
    });
}

/// Sims that look at the nearest bodies, and how long each look takes.
#[derive(Default)]
struct Looks {
    first: Vec<Duration>,
    later: Vec<Duration>,
    kept: route_candidates::Buildings,
    answers: String,
}

impl Looks {
    fn look(&mut self, [x, y, z]: [f32; 3], targets: &[u64]) {
        let eye = [x, y + 1.6, z];
        for (index, &target) in targets.iter().enumerate() {
            let started = Instant::now();
            let seen = sight::sight_answer(eye, target, true);
            let times = if index == 0 {
                &mut self.first
            } else {
                &mut self.later
            };
            times.push(started.elapsed());
            let fresh = with_reader(|reader| {
                route_candidates::fresh_sight(reader, eye, target, true, &mut self.kept)
            });
            assert_eq!(seen, fresh, "{eye:?} {target:016X}");
            self.answers += &format!("{eye:?} {target:016X} {seen:?}\n");
        }
    }

    fn print(&mut self, stage: &str) {
        let line = |times: &mut Vec<Duration>| {
            times.sort_unstable();
            let us = |time: Duration| time.as_secs_f64() * 1e6;
            let mean = us(times.iter().sum()) / times.len() as f64;
            let at = |part: usize| us(times[(times.len() - 1) * part / 100]);
            format!(
                "mean {mean:.1} p50 {:.1} p90 {:.1} max {:.1}",
                at(50),
                at(90),
                at(100)
            )
        };
        let count = self.first.len() + self.later.len();
        println!(
            "SIGHT_SPEED {stage}: first {} | repeated {} us, {count} looks",
            line(&mut self.first),
            line(&mut self.later)
        );
        self.first.clear();
        self.later.clear();
    }
}

/// Times sight queries after edits. Each answer must equal the one of a
/// scene built afresh. Returns the answers in the order asked.
pub(crate) fn time_sight_queries() -> String {
    TIMED.store(true, Ordering::Relaxed);
    with_reader(|reader| reader.pending_adds_started = true);
    let sims = placed(|object| object.spatial.sim);
    let bodies = placed(|object| object.spatial.physics_visible_for_los.is_some());
    let near = |[x, y, z]: [f32; 3], own: u64| -> Vec<u64> {
        let far = |at: &[f32; 3]| (at[0] - x).powi(2) + (at[1] - y).powi(2) + (at[2] - z).powi(2);
        let mut others: Vec<_> = bodies.iter().filter(|(guid, _)| *guid != own).collect();
        others.sort_by(|a, b| far(&a.1).total_cmp(&far(&b.1)));
        others
            .iter()
            .step_by(7)
            .take(4)
            .map(|(guid, _)| *guid)
            .collect()
    };
    let mut looks = Looks::default();
    println!("SIGHT_SPEED sims={} bodies={}", sims.len(), bodies.len());
    let stage = |looks: &mut Looks, name: &str, edit: &dyn Fn(u64, u64, [f32; 3])| {
        for &(guid, at) in &sims {
            let targets = near(at, guid);
            edit(guid, targets[0], at);
            looks.look(at, &targets);
        }
        looks.print(name);
    };
    stage(&mut looks, "warm up", &|_, _, _| ());
    stage(&mut looks, "untouched", &|_, _, _| ());
    stage(&mut looks, "moved sim", &|guid, _, [x, y, z]| {
        set_object_position(guid, [x + 0.25, y, z]);
    });
    stage(&mut looks, "turned sim", &|guid, _, _| {
        motion::set_object_rotation(guid, 0.5);
    });
    stage(&mut looks, "moved target", &|_, target, [x, y, z]| {
        set_object_position(target, [x + 1.5, y, z]);
    });
    stage(&mut looks, "hidden target", &|_, target, _| {
        set_object_hidden(target, 1);
    });
    stage(&mut looks, "shown target", &|_, target, _| {
        set_object_hidden(target, 0);
    });
    stage(&mut looks, "material blends", &|_, _, _| {
        with_reader(|reader| reader.world.advance_material_blends(0.02));
    });
    // Neighbours can share a target, and a portal stays.
    let destroyed = std::cell::Cell::new(0);
    stage(&mut looks, "destroyed target", &|_, target, _| {
        let gone = matches!(destroy_saved(target), Ok(Some(_)));
        destroyed.set(destroyed.get() + usize::from(gone));
    });
    println!("SIGHT_SPEED destroyed {}", destroyed.get());
    with_reader(|reader| {
        let (read, unreadable) = route_candidates::plant_shapes(reader);
        println!("SIGHT_SPEED plant models with a shape {read}, unreadable {unreadable}");
    });
    assert!(
        destroyed.get() > sims.len() / 2,
        "too few targets destroyed"
    );
    looks.answers
}

/// Lot queries after an edit: the lists alone, and with the check of the
/// simulator tables every query ends with.
#[derive(Default)]
struct LotTimes {
    first: Vec<Duration>,
    later: Vec<Duration>,
    whole: Vec<Duration>,
    matches: usize,
    answers: String,
}

impl LotTimes {
    /// Asks for the objects of `lot`, once after the edit and again by room.
    fn ask(&mut self, lot: u64) {
        for (index, room) in [-1, -1, 0, 1, 3].into_iter().enumerate() {
            with_reader(|reader| {
                let mut found = QueryCandidates::default();
                let started = Instant::now();
                lot_candidates_cached(reader, lot, room, &mut found);
                let times = if index == 0 {
                    &mut self.first
                } else {
                    &mut self.later
                };
                times.push(started.elapsed());
                let mut expected = QueryCandidates::default();
                lot_candidates_reference(reader, lot, room, &mut expected);
                assert_eq!(
                    (&found.confirmed, &found.uncertain),
                    (&expected.confirmed, &expected.uncertain),
                    "{lot:016X} {room}"
                );
                self.matches += found.confirmed.len();
                self.answers += &format!(
                    "{lot:016X} {room} {:X?} {:X?}\n",
                    found.confirmed, found.uncertain
                );
            });
            let started = Instant::now();
            std::hint::black_box(lot_query_candidates(lot, room, QueryKind::Collect));
            self.whole.push(started.elapsed());
        }
    }

    fn print(&mut self, stage: &str) {
        let line = |times: &mut Vec<Duration>| {
            times.sort_unstable();
            let us = |time: Duration| time.as_secs_f64() * 1e6;
            let mean = us(times.iter().sum()) / times.len() as f64;
            let at = |part: usize| us(times[(times.len() - 1) * part / 100]);
            let text = format!("mean {mean:.1} p50 {:.1} p90 {:.1}", at(50), at(90));
            times.clear();
            text
        };
        println!(
            "LOT_SPEED {stage}: first {} | repeated {} | with simulator check {} us, {} matches",
            line(&mut self.first),
            line(&mut self.later),
            line(&mut self.whole),
            std::mem::take(&mut self.matches)
        );
    }
}

/// Times lot queries after edits. Each answer must equal the full walk.
/// Returns the answers in the order asked.
pub(crate) fn time_lot_queries() -> String {
    TIMED.store(true, Ordering::Relaxed);
    with_reader(|reader| reader.pending_adds_started = true);
    let sims = placed(|object| object.spatial.sim);
    let things: Vec<_> = placed(|object| !object.spatial.sim && object.spatial.model)
        .into_iter()
        .step_by(97)
        .collect();
    let lots = with_reader(|reader| {
        let mut lots: Vec<_> = reader.lot_ids.iter().copied().collect();
        lots.sort_unstable();
        let started = Instant::now();
        for _ in 0..20 {
            std::hint::black_box(LotCache::new(reader));
        }
        println!(
            "LOT_SPEED lists built afresh {:?}, {} lots, {} objects",
            started.elapsed() / 20,
            lots.len(),
            reader.world.len()
        );
        lots
    });
    let mut times = LotTimes::default();
    let stage = |times: &mut LotTimes,
                 name: &str,
                 objects: &[(u64, [f32; 3])],
                 edit: &dyn Fn(u64, [f32; 3])| {
        for (index, &(guid, at)) in objects.iter().enumerate() {
            edit(guid, at);
            // The lot of the changed object, and in turn every other one.
            let own = with_reader(|reader| manager_of_object(reader, guid));
            let own = own.filter(|lot| lots.contains(lot));
            times.ask(own.unwrap_or(lots[index % lots.len()]));
            times.ask(lots[(index * 7 + 3) % lots.len()]);
        }
        times.print(name);
    };
    stage(&mut times, "untouched", &sims, &|_, _| ());
    stage(&mut times, "moved sim", &sims, &|guid, [x, y, z]| {
        set_object_position(guid, [x + 0.25, y, z]);
    });
    stage(&mut times, "moved thing", &things, &|guid, [x, y, z]| {
        set_object_position(guid, [x + 0.25, y, z]);
    });
    stage(&mut times, "thing to another lot", &things, &|guid, _| {
        move_object_to_manager(guid, lots[guid as usize % lots.len()]);
    });
    stage(&mut times, "material blends", &sims, &|_, _| {
        with_reader(|reader| reader.world.advance_material_blends(0.02));
    });
    stage(&mut times, "destroyed thing", &things, &|guid, _| {
        let _ = destroy_saved(guid);
    });
    times.answers
}
