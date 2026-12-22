//! Exercise an installed movement table without mounting a player profile.

use super::*;
use crate::saved_native_reader::route_animation::locomotion::{name_hash, Profile, HUMAN};
use crate::sim_frame::pose::{self, sample_pose};
use crate::{saved_native_reader::component_queries::playback::GaitEvents, saved_sacs::RoleAction};
use glam::{Quat, Vec3};
use oh_anim::Skeleton;
use oh_formats::{
    clip::{self, Clip},
    types,
};
use oh_vfs::{GameInstall, Vfs};
use std::{
    cell::OnceCell,
    f32::consts::{FRAC_PI_2, PI},
};

thread_local! {
    static INSTALL:OnceCell<(Vfs,tempfile::TempDir)>=const {OnceCell::new()};
}

fn load(key: Tgi, mirror: bool) -> Result<GaitClip, Unsupported> {
    let data = read(key).map_err(|_| Unsupported)?;
    let parsed = clip::parse_root_motion(&data).map_err(|_| Unsupported)?;
    Ok(GaitClip {
        clip: Clip { name: "", ..parsed },
        events: GaitEvents::read(key, &data, mirror),
    })
}

fn measure(key: Tgi, mirror: bool) -> Result<Motion, Unsupported> {
    clip_speed::evaluate(&load(key, mirror)?.clip, mirror)
}

/// The table of all installed products. Its clips stay open on this thread.
fn installed() -> anyhow::Result<Arc<Table>> {
    use anyhow::Context;
    let game = std::path::PathBuf::from(
        std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?,
    );
    let products =
        crate::resources::product_flags(|name| game.join(name).join("GameData").is_dir());
    let install = GameInstall::discover(&game)?;
    let temp = tempfile::tempdir()?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &temp.path().join("index"))?;
    let table = Arc::new(Table::load(&vfs, products).unwrap());
    INSTALL.with(|cell| assert!(cell.set((vfs, temp)).is_ok()));
    Ok(table)
}

/// How far the steadier foot glides over the floor while a track plays, and
/// where both feet are in each frame, seen from the actor.
fn feet(
    track: &Track,
    skeleton: &Skeleton,
    unmirrored: bool,
) -> anyhow::Result<(f32, Vec<[Vec3; 2]>)> {
    use anyhow::Context;
    let slots = ["b__L_Foot__", "b__R_Foot__"].map(|name| {
        let slot = skeleton
            .joints()
            .iter()
            .position(|joint| joint.name == name);
        slot.context("missing foot").unwrap()
    });
    let (mut glide, mut frames, mut before) = (0., Vec::new(), None);
    for step in 0..=60u8 {
        let seconds = track.duration() * f32::from(step) / 60.;
        let mut samples = Vec::new();
        let delta = track.frame(0., seconds, &mut samples).unwrap();
        if unmirrored {
            samples.iter_mut().for_each(|sample| sample.mirror = 0);
        }
        let pose = sample_pose(skeleton, &samples, &[], read)?;
        let local = slots.map(|slot| pose.world()[slot].w_axis.truncate());
        let body = |foot| Quat::from_array(delta.rotation) * foot + Vec3::from(delta.position);
        let world = local.map(body);
        if let Some(before) = before.replace(world) {
            let moved = |foot: usize| (world[foot] - before[foot]).with_y(0.).length();
            glide += moved(0).min(moved(1));
        }
        frames.push(local);
    }
    Ok((glide, frames))
}

fn read(key: Tgi) -> anyhow::Result<std::borrow::Cow<'static, [u8]>> {
    use anyhow::Context;
    INSTALL.with(|files| {
        let vfs = &files.get().context("no installation")?.0;
        let entry = vfs.get(&key).with_context(|| format!("missing {key}"))?;
        Ok(vfs.read(&entry)?.into_owned().into())
    })
}

fn skeleton(name: &str) -> anyhow::Result<Skeleton> {
    let instance = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(byte.to_ascii_lowercase())
    });
    let key = Tgi {
        type_id: types::RIG,
        group: 0,
        instance,
    };
    pose::load_skeleton(key, read)
}

/// The only mirrored clips of an animal, whose skeleton has its sides on another
/// axis. The rig keeps the small shifts of the clavicles and thigh sockets on
/// their own side, so the image is a few centimetres off there.
#[test]
#[ignore = "requires installed game packages in OPENHOOD_GAME_DIR"]
fn installed_dog_leaves_the_stairs_to_the_left_as_the_image_of_the_right() -> anyhow::Result<()> {
    use anyhow::Context;
    let table = installed()?;
    let skeleton = skeleton("adRig")?;
    let pairs: Vec<_> = skeleton
        .joints()
        .iter()
        .enumerate()
        .filter(|(_, joint)| joint.name.contains("_L_"))
        .filter_map(|(left, joint)| {
            let name = joint.name.replace("_L_", "_R_");
            let right = skeleton
                .joints()
                .iter()
                .position(|joint| joint.name == name)?;
            Some((left, right))
        })
        .collect();
    assert!(pairs.len() > 40);
    let spec = [name_hash("WalkStairs"), 32, 4096, 0x400];
    let row = table.stairs(spec, 2).context("no left exit")?;
    for phase in [Phase::StopLeft, Phase::StopRight] {
        let track = row.track_from(&table, phase, measure, load).unwrap();
        let mut worst = [0_f32; 2];
        for step in 0..=20u8 {
            let mut samples = Vec::new();
            let seconds = track.duration() * f32::from(step) / 20.;
            track.frame(0., seconds, &mut samples).unwrap();
            let plain = sample_pose(&skeleton, &samples, &[], read)?;
            samples.iter_mut().for_each(|sample| sample.mirror ^= 1);
            let mirrored = sample_pose(&skeleton, &samples, &[], read)?;
            for &(left, right) in &pairs {
                let place =
                    |pose: &oh_anim::Pose, joint: usize| pose.world()[joint].w_axis.truncate();
                let image = place(&plain, right) * Vec3::new(-1., 1., 1.);
                for (worst, pose) in worst.iter_mut().zip([&mirrored, &plain]) {
                    *worst = worst.max(place(pose, left).distance(image));
                }
            }
        }
        println!(
            "{phase:?}: off by {:.3}, unmirrored {:.3}",
            worst[0], worst[1]
        );
        assert!(worst[0] < 0.05 && worst[1] > 0.2, "{phase:?} {worst:?}");
    }
    Ok(())
}

/// A body at rest is its own image, but only on the axis of its species.
#[test]
#[ignore = "requires installed game packages in OPENHOOD_GAME_DIR"]
fn installed_sims_at_rest_are_their_own_mirror_images() -> anyhow::Result<()> {
    installed()?;
    for (name, animal) in [
        ("auRig", false),
        ("cuRig", false),
        ("puRig", false),
        ("adRig", true),
        ("alRig", true),
        ("acRig", true),
        ("ahRig", true),
        ("cdRig", true),
        ("ccRig", true),
        ("chRig", true),
        ("abRig", true),
    ] {
        let mut skeleton = skeleton(name)?;
        let rest: Vec<_> = skeleton.joints().iter().map(|joint| joint.rest).collect();
        let off = |skeleton: &Skeleton| -> anyhow::Result<f32> {
            let mut image = rest.clone();
            skeleton.mirror(&mut image)?;
            let [before, after] = [skeleton.evaluate(&rest)?, skeleton.evaluate(&image)?];
            let joints = skeleton.joints().iter().enumerate();
            // The rest are service points without a body part.
            let body = joints.filter(|(_, joint)| joint.name.starts_with("b__"));
            Ok(body.fold(0., |worst, (index, _)| {
                let [a, b] = [&before, &after].map(|pose| pose.world()[index].w_axis);
                a.distance(b).max(worst)
            }))
        };
        let right = off(&skeleton)?;
        skeleton.set_animal(!animal);
        let wrong = off(&skeleton)?;
        println!("{name}: off by {right:.4}, on the other axis {wrong:.4}");
        assert!(right < 0.1 && wrong > 2. * right, "{name}: {right} {wrong}");
    }
    Ok(())
}

/// The game stores a turn in place to one side only.
#[test]
#[ignore = "requires installed game packages in OPENHOOD_GAME_DIR"]
fn installed_turns_to_both_sides_are_mirror_images() -> anyhow::Result<()> {
    let table = installed()?;
    for (rig, age) in [("auRig", 32), ("auRig", 8), ("cuRig", 4), ("puRig", 2)] {
        let skeleton = skeleton(rig)?;
        let profile = Profile::requested([0, age, 4096, HUMAN]);
        let row = table.choose(name_hash("Walk"), profile).unwrap();
        let cycle = &table.cycles[row.phases[&Phase::Turn]];
        for angle in [FRAC_PI_2, PI - 0.01] {
            let turn = |angle| {
                cycle
                    .track(measure, load, [0., 0., angle])
                    .unwrap()
                    .unwrap()
            };
            let mut mirrored = [Vec::new(), Vec::new()];
            let tracks = [turn(angle), turn(-angle)];
            let mut glides = Vec::new();
            let mut frames = Vec::new();
            for (track, mirrored) in tracks.iter().zip(&mut mirrored) {
                track.mirrors(mirrored);
                for unmirrored in [false, true] {
                    let (glide, seen) = feet(track, &skeleton, unmirrored)?;
                    glides.push(glide);
                    frames.push(seen);
                }
            }
            println!("{rig} {age} {angle:.2} {mirrored:?} glide {glides:.3?}");
            assert_ne!(mirrored[0], mirrored[1], "{rig} {age}");
            // Played as stored, one side slides over the floor.
            assert!((glides[0] - glides[2]).abs() < 0.005, "{glides:?}");
            assert!(glides[1].max(glides[3]) > 0.1, "{glides:?}");
            for ([left, right], [other_left, other_right]) in frames[0].iter().zip(&frames[2]) {
                let flip = Vec3::new(-1., 1., 1.);
                assert!(
                    left.abs_diff_eq(*other_right * flip, 5e-3),
                    "{left} {other_right}"
                );
                assert!(
                    right.abs_diff_eq(*other_left * flip, 5e-3),
                    "{right} {other_left}"
                );
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires installed game packages in OPENHOOD_GAME_DIR"]
fn installed_walk_and_run_have_playable_intervals() -> anyhow::Result<()> {
    let table = installed()?;
    let mut total = 0;
    let mut mirrored = 0;
    let mut sounds = 0;
    for style in ["Walk", "Run"] {
        for age in [4, 16, 32, 64] {
            for gender in [4096, 8192] {
                let spec = [name_hash(style), age, gender, HUMAN];
                let body = table.animated(spec, 3, 0., None, measure).unwrap();
                let mut line = Timeline::build(table.clone(), body, measure, load).unwrap();
                let mut input = Request {
                    remaining: 10.,
                    step: 10.,
                    initial_turn: 1.,
                    final_turn: -1.,
                    ..Default::default()
                };
                let mut distance = 0.;
                let mut frames = 0;
                let mut steps = 0;
                while let Some(frame) = line.frame(input, 1. / 30.).unwrap_or_else(|_| {
                    panic!("invalid {style} age={age} gender={gender} at {frames}")
                }) {
                    frames += 1;
                    for (_, event) in line.take_events() {
                        steps += usize::from(matches!(
                            event,
                            ClipAction::Role {
                                action: RoleAction::Sound { .. },
                                ..
                            }
                        ));
                    }
                    if line.trace().is_some_and(|t| t.mirror) {
                        mirrored += 1;
                    }
                    assert!(frames < 1200, "unbounded movement for {spec:X?}");
                    assert!(frame
                        .samples
                        .iter()
                        .all(|s| s.seconds.is_finite() && s.seconds >= 0.));
                    let weight = frame.samples.iter().map(|s| s.weight).sum::<f32>();
                    assert!((weight - 1.).abs() < 1e-5);
                    if let Some(delta) = frame.path_distance() {
                        assert!(delta.is_finite() && delta >= 0.);
                        distance += delta;
                        input.remaining = (10. - distance).max(0.);
                        input.step = input.remaining;
                    }
                }
                assert!(distance > 0. && frames > 0, "no movement for {spec:X?}");
                // Ten metres of a toddler or an adult are never silent.
                assert!(steps > 1, "no steps for {spec:X?}");
                total += frames;
                sounds += steps;
            }
        }
    }
    println!("evaluated {total} movement frames, {mirrored} mirrored, {sounds} sounds");
    Ok(())
}

/// Walk one straight path. Gives the distance left at its end, or names what
/// stops it.
fn try_gait(
    table: &Arc<Table>,
    spec: [u32; 4],
    flags: u32,
    length: f32,
    stop: Option<i32>,
) -> Result<f32, String> {
    let body = table
        .animated(spec, flags, 0., None, measure)
        .map_err(|_| "build".to_owned())?;
    let mut line = Timeline::build(Arc::clone(table), body, measure, load)
        .map_err(|_| "timeline".to_owned())?;
    let mut left = length;
    for frame in 0..4000 {
        let input = Request {
            remaining: left,
            step: left,
            initial_turn: if frame == 0 { 1. } else { 0. },
            final_turn: if left < 0.05 { 0.5 } else { 0. },
            stop: stop.filter(|_| frame >= 12),
            ..Default::default()
        };
        let before = (line.stage, line.current, line.target);
        let last = line.active.as_ref().map(|active| active.phase);
        match line.frame(input, 1. / 10.) {
            // The last step covers its distance away from the path.
            Ok(None) if last == Some(Phase::Step) => return Ok(0.),
            Ok(None) => return Ok(left),
            Ok(Some(moved)) => left = (left - moved.path_distance().unwrap_or(0.)).max(0.),
            Err(Unsupported) => return Err(format!("{before:?} after {last:?}")),
        }
    }
    Err("endless".to_owned())
}

/// Leaves out crews and riders, who are carried along the path, boats, which
/// have a list of their own, stairs, which have a player of their own, a
/// style no script asks for, the run with a cane, whose clips stay on the
/// spot, and the trot of the young, which their gaits skip and scripts never
/// ask for.
fn walked(name: &str, age: u32, species: u32) -> bool {
    let foreign = [
        "Boat",
        "Rowboat",
        "Jetski",
        "Houseboat",
        "RideHorse",
        "Stroll_",
    ];
    !foreign.iter().any(|prefix| name.starts_with(prefix))
        && !name.contains("Stairs")
        && !matches!(name, "Stroll" | "ElderCaneRun")
        && (name != "PetTrot" || age != 4 || !matches!(species, 0x300..=0x500))
}

/// A boat with animated steering leads its crew with its own clips.
const BOATS: [(&str, u32, &[u32]); 18] = [
    ("Jetski", 0xd00, &[0]),
    ("JetskiFast", 0xd00, &[0]),
    ("Speedboat", 0xe00, &[0]),
    ("SpeedboatFast", 0xe00, &[0]),
    ("RowboatSingleDriver", 0xf00, &[0]),
    ("Sailboat", 0x4500, &[0]),
    ("BoatWindSurfBoard", 0x4600, &[4, 32]),
    ("BoatWindSurfBoardTrick1", 0x4600, &[4, 32]),
    ("BoatWindSurfBoardTrick2", 0x4600, &[4, 32]),
    ("BoatWindSurfBoardTrick3", 0x4600, &[4, 32]),
    ("BoatWindSurfBoardTrick4", 0x4600, &[4, 32]),
    ("BoatWindSurfBoardFail", 0x4600, &[4, 32]),
    ("HouseboatObjectWalk", 0x4100, &[4, 8, 32, 64]),
    ("HouseboatObjectRun", 0x4100, &[4, 8, 32, 64]),
    ("HouseboatObjectWalk", 0x4200, &[32]),
    ("HouseboatObjectRun", 0x4200, &[32]),
    ("HouseboatObjectWalk", 0x4300, &[32]),
    ("HouseboatObjectRun", 0x4300, &[32]),
];

#[test]
#[ignore = "requires installed game packages in OPENHOOD_GAME_DIR"]
fn installed_boats_never_miss_a_clip() -> anyhow::Result<()> {
    let table = installed()?;
    let mut failed = 0;
    for (name, species, ages) in BOATS {
        for &age in ages {
            let spec = [name_hash(name), age, 0, species];
            let body = table.animated(spec, 3, 0., None, measure).unwrap();
            println!(
                "BOAT {name} {species:X}/{age} start={} stop={} step={} scale={}..{}",
                body.start_length,
                body.stop_length,
                body.step_length,
                body.min_scale,
                body.max_scale
            );
            let shortest = Timeline::build(Arc::clone(&table), body, measure, load)
                .unwrap()
                .minimum(true);
            for length in [0.3, 1., 1.9, 3.7, 7.3, 11., 30., 60., 120.] {
                for stop in [None, Some(0), Some(1), Some(2)] {
                    let end = try_gait(&table, spec, 3, length, stop);
                    // Without a step to close the rest, a boat is put at its
                    // goal: all the way when it cannot set out, else from
                    // where it stopped.
                    let expected = match end {
                        Err(_) => false,
                        Ok(_) if stop.is_some() => true,
                        Ok(left) if length < shortest => left == length,
                        // Its clips cannot be stretched to this path.
                        Ok(left) if (name, length) == ("SpeedboatFast", 30.) => left > 0.6,
                        Ok(left) => left <= 0.6,
                    };
                    if !expected || stop.is_none() && end != Ok(0.) {
                        println!("BOAT_END {name} {species:X}/{age} length={length} shortest={shortest} stop={stop:?} {end:?} {expected}");
                    }
                    failed += u32::from(!expected);
                }
            }
        }
    }
    assert_eq!(failed, 0);
    Ok(())
}

/// Every other style for everybody who walks, whether or not the two meet.
#[test]
#[ignore = "requires installed game packages in OPENHOOD_GAME_DIR"]
fn installed_gaits_never_miss_a_clip() -> anyhow::Result<()> {
    let table = installed()?;
    let mut names = std::collections::BTreeMap::new();
    INSTALL.with(|files| -> anyhow::Result<()> {
        let vfs = &files.get().unwrap().0;
        let entry = vfs.get(&oh_formats::locomotion::KEY).unwrap();
        for section in oh_formats::locomotion::parse(&vfs.read(&entry)?)? {
            if let oh_formats::locomotion::Section::Style(style) = section {
                if let Some(name) = style.name {
                    names.insert(name_hash(&name), name);
                }
            }
        }
        Ok(())
    })?;
    let people = [2, 4, 8, 16, 32, 64].map(|age| (age, HUMAN));
    let pets = [0x200, 0x300, 0x400, 0x500].map(|kind| [4, 32, 64].map(|age| (age, kind)));
    let wild = [(32, 0x600), (32, 0x700)];
    let mut failures = std::collections::BTreeMap::<_, Vec<_>>::new();
    let mut tried = 0;
    for (&style, name) in &names {
        for (age, species) in people.into_iter().chain(pets.concat()).chain(wild) {
            if !walked(name, age, species) {
                continue;
            }
            for gender in [4096, 8192] {
                let spec = [style, age, gender, species];
                let lengths = [0.3, 0.7, 1., 1.3, 1.9, 2.6, 3.7, 5.1, 7.3, 11., 30.];
                let runs = lengths
                    .into_iter()
                    .flat_map(|length| [(3, length, None), (0, length, None)])
                    .chain([0, 1, 2].map(|mode| (3, 30., Some(mode))));
                for (flags, length, stop) in runs {
                    tried += 1;
                    // A route ends early when its next movement has no clip.
                    let end = match try_gait(&table, spec, flags, length, stop) {
                        Ok(left) if stop.is_none() && left > 0.6 => Err("ends short".to_owned()),
                        end => end,
                    };
                    if let Err(what) = end {
                        let who = format!("{species:X}/{age}/{}", gender / 4096);
                        let run = format!("{who} flags={flags} length={length} stop={stop:?}");
                        failures.entry((name.clone(), what)).or_default().push(run);
                    }
                }
            }
        }
    }
    println!("GAITS styles={} runs={tried}", names.len());
    for ((name, what), runs) in &failures {
        println!("GAIT_FAIL {name} {what} runs={} {:?}", runs.len(), runs);
    }
    assert!(failures.is_empty());
    Ok(())
}
