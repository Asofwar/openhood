//! Takes pictures of the ghosts of installed cats and dogs.
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use oh_assets::{character_assembly, game_character, AssetServer};
use oh_scriptcore::thumbnail_frame::PortraitV1;
use oh_vfs::GameInstall;

use super::*;
use crate::saved_scene::{finish_gpu_work, SavedSceneRenderer, ASSET_BUDGET};

/// The share of the opaque pixels that `is` holds for, in percent.
fn percent(pixels: &[u8], is: impl Fn(&[u8]) -> bool) -> usize {
    let solid = pixels.chunks_exact(4).filter(|p| p[3] == 255);
    let (all, some) = solid.fold((0, 0), |(all, some), p| {
        (all + 1, some + usize::from(is(p)))
    });
    some * 100 / usize::max(all, 1)
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and an offscreen GPU"]
fn the_ghosts_of_cats_and_dogs_have_a_lit_coat() -> Result<()> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let cache = tempfile::tempdir()?;
    let install = GameInstall::discover(&PathBuf::from(root))?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &cache.path().join("index"))?;
    let mut server = AssetServer::new(vfs, 2, ASSET_BUDGET)?;
    character_assembly::register(&mut server)?;
    let render = SavedSceneRenderer::open()?;
    let gpu = (&render.device, &render.queue);
    let validation = render
        .device
        .push_error_scope(wgpu::ErrorFilter::Validation);
    let mut scene = Scene::default();
    for species in [0x300, 0x400, 0x500] {
        let vfs = server.vfs();
        let (outfit, character) = vfs
            .iter_type(types::SIMO)
            .filter_map(|entry| Some((entry.tgi(), game_character::load(vfs, entry.tgi()).ok()?)))
            .find(|(_, character)| {
                let flags = character.outfit.appearance.age_gender_species();
                character.rig_key().is_some() && flags & 0xcf00 == species && flags & 0x7f >= 0x10
            })
            .with_context(|| format!("no installed outfit of species {species:X}"))?;
        let assembly = character_assembly::request_installed(&server, &character.spec)?;
        while assembly.is_pending() {
            std::thread::sleep(Duration::from_millis(1));
        }
        assembly.scene().context("the outfit was not assembled")?;
        let rig = character.rig_key().context("no rig")?;
        let bytes = read(vfs, outfit)?;
        let mut picture = |occult| {
            let request = PortraitV1 {
                outfit: outfit.into(),
                rig: rig.into(),
                age_gender: character.outfit.appearance.age_gender_species(),
                index: 11,
                occult,
                extent: [64; 2],
                ..Default::default()
            };
            let studio = scene.studio(request, &bytes, None, &server, gpu)?;
            let start = Instant::now();
            let painted = studio.paint(None)?;
            let paint = start.elapsed();
            let start = Instant::now();
            let picture = scene.export_portrait(request, painted, vfs, gpu, &render.preview);
            println!("painted in {paint:?}, drawn in {:?}", start.elapsed());
            picture
        };
        let living = picture([0; 3])?;
        // The kind of death, then the mark of a ghost.
        let ghost = picture([6, 0, 1])?;
        assert!(ghost != living, "species {species:X} looks alive");
        let shape = |pixels: &[u8]| pixels.chunks_exact(4).filter(|p| p[3] == 255).count();
        assert_eq!(shape(&ghost), shape(&living), "species {species:X}");
        // The mask of the coat holds a coverage in red and one in green.
        let mask = percent(&ghost, |p| p[1] == 255 && p[2] == 0);
        assert_eq!(mask, 0, "percent of a mask in species {species:X}");
        let black = percent(&ghost, |p| p[..3] == [0; 3]);
        assert!(black < 10, "{black} percent black in species {species:X}");
    }
    finish_gpu_work(&render.device, validation)
}
