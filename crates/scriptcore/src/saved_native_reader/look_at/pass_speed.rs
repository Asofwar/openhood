//! Offline timing of the looks in a mounted save: every saved Sim plays clips
//! and looks at its neighbour.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    time::{Duration, Instant},
};

use super::*;
use crate::saved_native_reader::component_queries::playback::ROUTE_PRIORITY;
use crate::sim_frame::SimSampleV1;

/// Seconds of a clip before the next one starts.
const TURN: f32 = 1.;
const STEP: f32 = 1. / 30.;

/// The joints that each pass hands on, one line for each Sim that has any.
pub(crate) fn record(passes: usize) -> String {
    let mut sims = Vec::new();
    // Clips of the saved tracks, which fit the rig of their Sim.
    let mut clips = BTreeMap::<_, BTreeSet<_>>::new();
    {
        let mut readers = READERS.lock().expect("reader lock");
        let reader = readers.active.as_mut().expect("mounted reader");
        for (&guid, components) in &reader.components {
            let Some(&(rig, _)) = reader.animation_rigs.get(&guid) else {
                continue;
            };
            let model = crate::sim_models::built_model(reader.handle, guid);
            let Some(model) = model.filter(|_| components.is_sim()) else {
                continue;
            };
            sims.push((guid, rig, model.frame_handle));
            let known = clips.entry(rig).or_default();
            for sample in components.samples().iter().flat_map(|samples| &**samples) {
                known.insert((sample.clip_group, sample.clip_instance, sample.mirror));
            }
        }
    }
    sims.sort_unstable();
    for (index, &(guid, ..)) in sims.iter().enumerate() {
        let id = create(guid, 2, 7);
        set_target(id, sims[(index + 1) % sims.len()].0);
        assert_eq!(enable(id), 1);
    }
    let count: usize = clips.values().map(BTreeSet::len).sum();
    let (mut times, mut text) = (Vec::new(), String::new());
    for pass in 0..passes {
        let seconds = pass as f32 * STEP;
        {
            let mut readers = READERS.lock().expect("reader lock");
            let reader = readers.active.as_mut().expect("mounted reader");
            for (index, (guid, rig, _)) in sims.iter().enumerate() {
                // The Sims change their clips one after the other.
                let clock = seconds + index as f32 * 0.13;
                let known = &clips[rig];
                let turn = (clock / TURN) as usize + index;
                let Some(&(clip_group, clip_instance, mirror)) =
                    known.iter().nth(turn % known.len().max(1))
                else {
                    continue;
                };
                let sample = SimSampleV1 {
                    priority: ROUTE_PRIORITY,
                    clip_group,
                    clip_instance,
                    seconds: clock % TURN,
                    weight: 1.,
                    mirror,
                    ..Default::default()
                };
                let tracks = reader.components.get_mut(guid).expect("Sim");
                let tracks = tracks.animation_mut().expect("tracks");
                tracks.route_samples(1, &[sample]);
            }
        }
        let started = Instant::now();
        assert!(advance(STEP, STEP));
        times.push(started.elapsed());
        let readers = READERS.lock().expect("reader lock");
        let queue = &readers.active.as_ref().expect("mounted reader").look_at;
        for &(guid, _, handle) in &sims {
            let turns = queue.rotations(guid, handle);
            let moves = queue.translations(guid, handle);
            if turns.is_empty() && moves.is_empty() {
                continue;
            }
            write!(text, "{pass} {guid:016X}").unwrap();
            for turn in turns.iter() {
                let [x, y, z, w] = turn.rotation.map(f32::to_bits);
                write!(text, " {}:{x:X},{y:X},{z:X},{w:X}", turn.index).unwrap();
            }
            for step in moves.iter() {
                let [x, y, z] = step.translation.map(f32::to_bits);
                write!(text, " {}+{x:X},{y:X},{z:X}", step.index).unwrap();
            }
            text.push('\n');
        }
    }
    times.sort_unstable();
    println!(
        "LOOK_SPEED sims={} clips={count} passes={passes} lines={} mean {:.1?} p50 {:.1?} p95 {:.1?}",
        sims.len(),
        text.lines().count(),
        times.iter().sum::<Duration>() / passes as u32,
        times[passes / 2],
        times[passes * 95 / 100],
    );
    text
}
