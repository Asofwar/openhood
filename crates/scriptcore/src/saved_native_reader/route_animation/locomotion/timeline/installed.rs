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

#[test]
#[ignore = "requires installed game packages in OPENHOOD_GAME_DIR"]
fn installed_walk_and_run_have_playable_intervals() -> anyhow::Result<()> {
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
