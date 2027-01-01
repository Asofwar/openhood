//! Takes pictures with the programs and the lights of the installed game.
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use oh_assets::{character_assembly, game_character, AssetServer};
use oh_formats::rcol::{Mesh, MeshPart};
use oh_render::{
    character_material::{Layer, Map, MaterialSlot, Recipe},
    preview::{prepare_mesh, PixelLayout, PreparedTexture},
};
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

/// The studio of the original is redder than white. Its light falls on clothes
/// as on skin, and the tint of bare skin comes on top of it once.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and an offscreen GPU"]
fn a_studio_shines_warm_on_gray_cloth() -> Result<()> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let cache = tempfile::tempdir()?;
    let install = GameInstall::discover(&PathBuf::from(root))?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &cache.path().join("index"))?;
    let render = SavedSceneRenderer::open()?;
    let gpu = (&render.device, &render.queue);
    let validation = render
        .device
        .push_error_scope(wgpu::ErrorFilter::Validation);
    // A chessboard of these two colors with fields of one texel.
    let paint = |side: u32, colors: [[u8; 4]; 2]| PreparedTexture {
        size: [side; 2],
        row_pitch: side * 4,
        layout: PixelLayout::Rgba8,
        data: (0..side * side)
            .flat_map(|i| colors[((i % side + i / side) % 2) as usize])
            .collect(),
    };
    // A square that faces the camera, with a layer of these colors on the skin.
    let shows = |side: u32, over: [[u8; 4]; 2], shader: &str| -> Result<[f32; 3]> {
        // The middle of the square is the middle of a texel.
        let [low, high] = [0., 1.].map(|edge| edge + 0.5 / side as f32);
        let square = prepare_mesh(&Mesh {
            positions: vec![[-1., -1., 0.], [1., -1., 0.], [1., 1., 0.], [-1., 1., 0.]],
            normals: vec![[0., 0., 1.]; 4],
            uvs: vec![[low, low], [high, low], [high, high], [low, high]],
            indices: vec![0, 1, 2, 0, 2, 3],
            parts: vec![MeshPart {
                name: 0,
                flags: 0,
                indices: 0..6,
                materials: Vec::new(),
                textures: Vec::new(),
            }],
            part_shaders: vec![None],
            ..Default::default()
        })?;
        let slot = MaterialSlot {
            part: Tgi {
                type_id: 0,
                group: 0,
                instance: 1,
            },
            variant: None,
            map: Map::Color,
        };
        let recipe = Recipe {
            slot,
            base: &paint(side, [[128, 128, 128, 255]; 2]),
            layers: &[Layer {
                image: Some(&paint(side, over)),
                mask: None,
                opacity: 1.,
            }],
        };
        let map = render.sim_colors.compose_skin(gpu.0, gpu.1, &recipe)?;
        let preview = &render.preview;
        let (materials, images) = preview.bind_character_colors(gpu.0, &[map.into()], &[slot])?;
        let mut mesh = preview.upload(gpu.0, &square, &materials, &images)?;
        let view = CameraView::look_at([0., 0., 5.], [0.; 3], 1., [0.1, 20.])?;
        let style = Style {
            state: 0,
            light: light(0x2010),
            shaders: &[name_hash(shader)],
        };
        style.apply(&mut mesh, profile(0x2010), &view, &vfs, gpu, preview)?;
        let target = RenderTarget::new(gpu.0, [1; 2]);
        preview.draw_group_portrait(gpu.0, gpu.1, &target, &[(&mesh, None)], &view)?;
        let pixel = readback(gpu, &target)?;
        println!("{shader} under {over:?}: {pixel:?}");
        Ok(std::array::from_fn(|i| {
            (f32::from(pixel[i]) / 255.).powf(2.2)
        }))
    };
    let gray = [[128, 128, 128, 255]; 2];
    let cloth = shows(4, gray, "SimSkin")?;
    assert!((cloth[0] / cloth[1] - 1.19).abs() < 0.02, "{cloth:?}");
    assert!((cloth[1] / cloth[2] - 1.).abs() < 0.02, "{cloth:?}");
    let skin = shows(4, [[0; 4]; 2], "SimSkin")?;
    for (i, tint) in [1.12, 0.96, 0.92].into_iter().enumerate() {
        let ratio = skin[i] / cloth[i];
        assert!((ratio - tint).abs() < 0.02, "{ratio} for {tint}");
    }
    let eyes = shows(4, gray, "SimEyes")?;
    assert!((eyes[0] / eyes[1] - 1.177).abs() < 0.02, "{eyes:?}");
    // A small picture shows the mean of a fine pattern and not single texels.
    // Black and white have this gray as their mean in linear light.
    let fine = [[0, 0, 0, 255], [255; 4]];
    for shader in ["SimSkin", "SimEyes"] {
        let mean = shows(128, [[188, 188, 188, 255]; 2], shader)?;
        let pattern = shows(128, fine, shader)?;
        for (got, wanted) in pattern.into_iter().zip(mean) {
            assert!(
                (got / wanted - 1.).abs() < 0.05,
                "{shader}: {pattern:?} for {mean:?}"
            );
        }
    }
    finish_gpu_work(&render.device, validation)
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
