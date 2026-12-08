use std::{
    collections::BTreeMap,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use glam::{Mat4, Vec4};
use oh_anim::Playback;
use oh_assets::{character_assembly, AssetServer};
use oh_formats::{clip, types};
use oh_tools::animation_data;
use oh_vfs::{GameInstall, Vfs};

const CHECK_CLIPS: &[&str] = &["a_idle_neutral_loop_1", "a_female_walk"];

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn installed_adult_clip_coverage() -> Result<()> {
    let vfs = installed_vfs()?;
    let mut adult = 0usize;
    let mut parsed = 0usize;
    let mut unclassified = 0usize;
    let mut errors = BTreeMap::new();
    for entry in vfs.iter_type(types::CLIP) {
        let Ok(bytes) = vfs.read(&entry) else {
            unclassified += 1;
            *errors.entry("VFS read failure".into()).or_insert(0usize) += 1;
            continue;
        };
        match clip::name(&bytes) {
            Ok(name) if name.starts_with("a_") || name.starts_with("a2") => {
                adult += 1;
                match clip::parse(&bytes) {
                    Ok(_) => parsed += 1,
                    Err(error) => *errors.entry(error.to_string()).or_insert(0usize) += 1,
                }
            }
            Ok(_) => (),
            Err(error) => {
                unclassified += 1;
                *errors.entry(error.to_string()).or_insert(0usize) += 1;
            }
        }
    }
    println!("CLIP keys: {}; named for an adult actor: {adult}; parsed: {parsed}; unclassified: {unclassified}; errors: {errors:?}", vfs.iter_type(types::CLIP).count());
    assert!(adult > 0);
    assert_eq!(
        adult + unclassified,
        parsed + errors.values().sum::<usize>()
    );
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn installed_idle_and_walk_bind_to_the_rendered_adult_outfit() -> Result<()> {
    let vfs = installed_vfs()?;
    let skeleton = animation_data::adult_skeleton(&vfs)?;
    let outfit = animation_data::adult_outfit(&vfs)?;
    let mut assets = AssetServer::new(vfs, 2, 64 * 1024 * 1024)?;
    character_assembly::register(&mut assets)?;
    let request = character_assembly::request(&assets, &outfit, 0)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let scene = loop {
        if let Some(scene) = request.scene() {
            break scene;
        }
        ensure!(Instant::now() < deadline, "adult outfit loading timed out");
        thread::sleep(Duration::from_millis(5));
    };
    let (mesh, weights) = animation_data::prepare_skin(&scene, &skeleton)?;
    assert!(!mesh.vertices.is_empty() && !mesh.triangles.is_empty());
    assert_eq!(mesh.vertices.len(), weights.len());
    for name in CHECK_CLIPS {
        let (key, clip) = animation_data::load_clip(assets.vfs(), &skeleton, name)?;
        let first = clip.sample(&skeleton, 0., Playback::Clamp)?;
        let mut changed = 0;
        for sample in 0..=16 {
            let pose = clip.sample(
                &skeleton,
                clip.duration() * sample as f32 / 16.,
                Playback::Clamp,
            )?;
            for (joint, matrix) in pose.skinning().iter().enumerate() {
                ensure!(
                    matrix.row(3) == Vec4::W && matrix.is_finite() && matrix.determinant() != 0.,
                    "clip {key} frame sample {sample} joint {joint} has invalid affine row {:?}",
                    matrix.row(3)
                );
            }
            changed += usize::from(matrices_differ(first.skinning(), pose.skinning()));
        }
        assert!(changed > 0, "no pose changes for {key}");
        println!(
            "{key}: {:.3} s, {changed}/17 sampled poses differ; {} triangles",
            clip.duration(),
            mesh.triangles.len() / 3
        );
    }
    Ok(())
}

fn installed_vfs() -> Result<Vfs> {
    let path = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let install = GameInstall::discover(&PathBuf::from(path))?;
    Vfs::new(install.sources().to_vec())
}

fn matrices_differ(first: &[Mat4], later: &[Mat4]) -> bool {
    first
        .iter()
        .zip(later)
        .any(|(a, b)| !a.abs_diff_eq(*b, 0.001))
}
