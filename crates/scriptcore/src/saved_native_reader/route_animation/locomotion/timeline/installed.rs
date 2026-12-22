//! Exercise an installed movement table without mounting a player profile.

use super::*;
use crate::saved_native_reader::route_animation::locomotion::{name_hash, HUMAN};
use oh_formats::clip;
use oh_vfs::{GameInstall, Vfs};
use std::cell::OnceCell;

thread_local! {
    static INSTALL:OnceCell<(Vfs,tempfile::TempDir)>=const {OnceCell::new()};
}

fn load(key: Tgi) -> Result<Clip<'static>, Unsupported> {
    INSTALL.with(|files| {
        let vfs = &files.get().ok_or(Unsupported)?.0;
        let entry = vfs.get(&key).ok_or(Unsupported)?;
        let data = vfs.read(&entry).map_err(|_| Unsupported)?;
        let parsed = clip::parse_root_motion(&data).map_err(|_| Unsupported)?;
        Ok(Clip { name: "", ..parsed })
    })
}

fn measure(key: Tgi, mirror: bool) -> Result<Motion, Unsupported> {
    clip_speed::evaluate(&load(key)?, mirror)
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

#[test]
#[ignore = "requires installed game packages in OPENHOOD_GAME_DIR"]
fn installed_walk_and_run_have_playable_intervals() -> anyhow::Result<()> {
    let table = installed()?;
    let mut total = 0;
    let mut mirrored = 0;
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
                while let Some(frame) = line.frame(input, 1. / 30.).unwrap_or_else(|_| {
                    panic!("invalid {style} age={age} gender={gender} at {frames}")
                }) {
                    frames += 1;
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
                total += frames;
            }
        }
    }
    println!("evaluated {total} movement frames, {mirrored} mirrored");
    Ok(())
}

/// Walk one straight path and name what stops it.
fn try_gait(
    table: &Arc<Table>,
    spec: [u32; 4],
    flags: u32,
    length: f32,
    stop: Option<i32>,
) -> Result<(), String> {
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
            // A route ends early when its next movement has no clip. The
            // last step covers its distance away from the path.
            Ok(None) if stop.is_none() && left > 0.6 && last != Some(Phase::Step) => {
                return Err(format!("{before:?} after {last:?} ends short"));
            }
            Ok(None) => return Ok(()),
            Ok(Some(moved)) => left = (left - moved.path_distance().unwrap_or(0.)).max(0.),
            Err(Unsupported) => return Err(format!("{before:?} after {last:?}")),
        }
    }
    Err("endless".to_owned())
}

/// Leaves out boats, their crews and riders, who are carried along the path,
/// stairs, which have a player of their own, styles no script asks for, and
/// the trot of the young, which their gaits skip and scripts never ask for.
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
                    if let Err(what) = try_gait(&table, spec, flags, length, stop) {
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
