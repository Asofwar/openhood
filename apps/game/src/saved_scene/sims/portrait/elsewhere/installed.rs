//! Takes portraits of installed outfits that no lot holds.
use std::{collections::HashSet, path::PathBuf, time::Duration};

use oh_assets::{character_assembly, game_character, AssetServer};
use oh_scriptcore::sim_frame::SimModelV2;
use oh_vfs::GameInstall;

use super::*;
use crate::saved_scene::{finish_gpu_work, SavedSceneRenderer, ASSET_BUDGET};

const FIRST: (u32, u64) = (5, (1 << 60) + 9);
const SECOND: (u32, u64) = (6, (1 << 60) + 10);

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and an offscreen GPU"]
fn a_portrait_is_taken_without_a_lot_and_on_a_lot_that_is_not_shown() -> Result<()> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let cache = tempfile::tempdir()?;
    let install = GameInstall::discover(&PathBuf::from(root))?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &cache.path().join("index"))?;
    let mut server = AssetServer::new(vfs, 2, ASSET_BUDGET)?;
    character_assembly::register(&mut server)?;
    let vfs = server.vfs();
    let (outfit, character) = vfs
        .iter_type(types::SIMO)
        .filter_map(|entry| Some((entry.tgi(), game_character::load(vfs, entry.tgi()).ok()?)))
        .find(|(_, character)| {
            // A grown human: the species may be left out or named.
            character.rig_key().is_some()
                && character.outfit.appearance.age_gender_species() & 0xce7f >= 0x10
                && character.outfit.appearance.age_gender_species() & 0xce00 == 0
        })
        .context("no installed outfit of a grown human")?;
    let assembly = character_assembly::request_installed(&server, &character.spec)?;
    while assembly.is_pending() {
        std::thread::sleep(Duration::from_millis(1));
    }
    let assembled = assembly.scene().context("the outfit was not assembled")?;

    let render = SavedSceneRenderer::open()?;
    let gpu = (&render.device, &render.queue);
    let validation = render
        .device
        .push_error_scope(wgpu::ErrorFilter::Validation);
    let mut portraits = Elsewhere::default();
    let mut on_lot = None;
    let bytes = read(vfs, outfit)?;
    abi::with_model(
        &character,
        &bytes,
        &assembled,
        character.rig_key(),
        vfs,
        |model| -> Result<()> {
            let without_rig = SimModelV2 {
                rig: Default::default(),
                outfit: model.outfit,
                outfit_bytes: [].as_slice().into(),
                meshes: [].as_slice().into(),
                deltas: [].as_slice().into(),
            };
            let broken = Cell::new(false);
            let lost = Cell::new(false);
            // One frame in which the HUD asks for `sims` and lots hold `open`.
            let frame = |portraits: &mut Elsewhere, sims: &[(u32, u64)], open: &HashSet<u32>| {
                let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
                let asked = Arc::clone(&sent);
                let named = sims.to_vec();
                let origin = [if lost.get() { f32::NAN } else { 0. }; 3];
                let broken = broken.get();
                // These frames wait for the worker, so the models outlive it.
                let models = [model, &without_rig].map(|m| std::ptr::from_ref(m) as usize);
                let guids: Vec<u64> = sims.iter().map(|&(_, guid)| guid).collect();
                portraits.refresh(
                    &guids,
                    move |guids, context| {
                        for &(handle, guid) in named.iter().filter(|(_, g)| guids.contains(g)) {
                            let needed = need_model(context, guid, handle) != 0;
                            if needed {
                                asked.lock().unwrap().push(handle);
                            }
                            let model = models[usize::from(broken && handle == FIRST.0)];
                            let actor = SimActorV2 {
                                guid,
                                level: 0,
                                handle,
                                status: abi::READY,
                                world: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], origin],
                                samples: [].as_slice().into(),
                                model: if needed {
                                    model as *const SimModelV2
                                } else {
                                    std::ptr::null()
                                },
                            };
                            accept(context, &actor);
                        }
                        guids.len() as i32
                    },
                    |handle, _| open.contains(&handle),
                    &server,
                    gpu,
                    &render.preview,
                )?;
                let mut models = Vec::new();
                portraits.publish([].into_iter(), &mut models);
                let sent = std::mem::take(&mut *sent.lock().unwrap());
                Ok::<_, anyhow::Error>((sent, models))
            };
            let none = HashSet::new();
            // An error of the frame says nothing about the model.
            lost.set(true);
            assert!(frame(&mut portraits, &[FIRST], &none).is_err());
            lost.set(false);
            assert!(portraits.failed.is_empty());
            // A model that cannot be loaded does not hold up the next one.
            broken.set(true);
            assert!(frame(&mut portraits, &[FIRST, SECOND], &none).is_err());
            let (sent, models) = frame(&mut portraits, &[FIRST, SECOND], &none)?;
            assert_eq!((sent, models.len()), (vec![SECOND.0], 1));
            let (sent, _) = frame(&mut portraits, &[FIRST, SECOND], &none)?;
            assert!(sent.is_empty());
            broken.set(false);
            frame(&mut portraits, &[], &none)?;

            let (sent, models) = frame(&mut portraits, &[FIRST, SECOND], &none)?;
            assert_eq!((sent, models.len()), (vec![FIRST.0], 1));
            let (sent, models) = frame(&mut portraits, &[FIRST, SECOND], &none)?;
            assert_eq!((sent, models.len()), (vec![SECOND.0], 2));
            let (sent, models) = frame(&mut portraits, &[FIRST, SECOND], &none)?;
            assert_eq!((sent, models.len()), (vec![], 2));

            let layer = UiImageV1 {
                thumbnail_state: 3,
                template: SECOND.1,
                source: UiImageKeyV1 {
                    type_id: outfit.type_id,
                    group: outfit.group,
                    instance: outfit.instance,
                },
                key: UiImageKeyV1 {
                    type_id: 0x0580_a2cc,
                    instance: outfit.instance,
                    ..Default::default()
                },
                age_gender: character.outfit.appearance.age_gender_species(),
                extent: [64; 2],
                ..Default::default()
            };
            assert_eq!(subject(&layer), Some(SECOND.1));
            let request = Request::new(&layer, &models).context("no model for the portrait")?;
            let pixels = portraits.portrait(request, vfs, gpu, &render.preview)?;
            let seen = pixels.chunks_exact(4).filter(|p| p[3] != 0).count();
            assert!(seen > 0 && seen < 64 * 64, "{seen} pixels");

            // After a death the queue shows the ghost. The living look of the
            // same model must come back for the next portrait.
            let dead = UiImageV1 { pose: 11, ..layer };
            let dead = Request::new(&dead, &models).context("no model for the ghost")?;
            let ghost = portraits.portrait(dead, vfs, gpu, &render.preview)?;
            assert!(ghost != pixels);
            let shape = |pixels: &[u8]| pixels.chunks_exact(4).filter(|p| p[3] == 255).count();
            let (dead, living) = (shape(&ghost), shape(&pixels));
            assert!(
                dead * 2 > living,
                "{dead} pixels of a ghost, {living} of the living"
            );
            let again = portraits.portrait(request, vfs, gpu, &render.preview)?;
            assert!(again == pixels, "the ghost left its look on the model");

            // A lot opens with the second Sim, then the HUD drops the first.
            let (_, models) = frame(&mut portraits, &[FIRST, SECOND], &HashSet::from([SECOND.0]))?;
            assert_eq!(models.len(), 1);
            let (_, models) = frame(&mut portraits, &[], &none)?;
            assert!(models.is_empty() && portraits.actors.is_empty());

            frame(&mut portraits, &[SECOND], &HashSet::from([SECOND.0]))?;
            // SAFETY: the model lives for this call.
            let model = unsafe { model::Model::copy(model, vfs) }?;
            let pipelines = Pipelines::get(&mut portraits.pipelines, gpu.0)?;
            let built = pipelines.upload(SECOND.1, model, vfs, gpu, &render.preview)?;
            on_lot = Some((built, request, pixels));
            Ok(())
        },
    )??;

    // The camera looks at an empty lot, the Sim is on another open one.
    let ((actor, mesh), request, pixels) = on_lot.context("no model for the lot")?;
    let file = cache.path().join("lot.json");
    std::fs::write(
        &file,
        serde_json::to_vec(&oh_ui::lot_data::demo::courtyard())?,
    )?;
    let packages: Vec<_> = install
        .sources()
        .iter()
        .map(|source| source.path().to_owned())
        .collect();
    let open = || {
        oh_ui::lot_data::viewer::open_lot(
            file.to_str().context("a path that is not Unicode")?,
            &packages,
            0,
            ASSET_BUDGET,
            gpu,
            &render.preview,
        )
    };
    let (mut there, shown) = (open()?, open()?);
    there.set_actor_mesh(SECOND.0, mesh);
    let mut sims = Scene {
        pipelines: portraits.pipelines.take(),
        ..Default::default()
    };
    sims.actors.insert(SECOND.0, actor);
    let mut render = render;
    render.portraits = portraits;
    render.lots = BTreeMap::from([
        (5, (Default::default(), there, sims)),
        (6, (Default::default(), shown, Scene::default())),
    ]);
    let mut models = Vec::new();
    let scenes = render.lots.values().map(|(.., sims)| sims);
    render.portraits.publish(scenes, &mut models);
    assert_eq!(models, [request.model()]);
    assert_eq!(render.portrait(request, 6)?, pixels);
    finish_gpu_work(&render.device, validation)
}
