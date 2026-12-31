//! Read-only P01 assembly check. Neither the game nor a managed session is started.
use std::{
    collections::BTreeSet,
    env,
    path::PathBuf,
    time::{Duration, Instant},
};

use oh_assets::{character_assembly, game_character, AssetServer};
use oh_dbpf::Package;
use oh_formats::{character_materials::SkinRegion, clip, lot, saved_outfits, sim_presets, types};
use oh_render::preview::Vertex;
use oh_vfs::GameInstall;

use super::*;

struct Saved {
    guid: u64,
    transform: Option<lot::PlacementTransform>,
    location: Option<lot::PlacementLocation>,
    outfit: Tgi,
    rig: Tgi,
    samples: Vec<SimSampleV1>,
}

fn placements(package: &Package) -> Result<Vec<Saved>> {
    let mut sims = Vec::new();
    for entry in package
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LOT_OBJECTS && entry.tgi.group == 0)
    {
        let table = package
            .entries()
            .iter()
            .find(|key| {
                key.tgi.type_id == types::LOT_KEYS
                    && key.tgi.group == 0x00f0_b54d
                    && key.tgi.instance == entry.tgi.instance
            })
            .context("missing placement keys")?;
        let bytes = package.read(table)?;
        let keys = lot::parse_key_table(&bytes)?;
        lot::parse_placements(&package.read(entry)?)?.read_records(&keys, |row| {
            if let Some([outfit, _]) = row.sim_outfit_refs {
                let mut samples: Vec<_> =
                    row.animation_samples.into_iter().map(Into::into).collect();
                samples.sort_by_key(|sample: &SimSampleV1| sample.priority);
                sims.push(Saved {
                    guid: row.prefix.id,
                    transform: row.transform,
                    location: row.location,
                    outfit: keys.keys[&outfit],
                    rig: keys.keys[&row.animation_ref.unwrap()],
                    samples,
                });
            }
        })?;
    }
    Ok(sims)
}

fn outfits(package: &Package) -> Result<BTreeMap<Tgi, Vec<u8>>> {
    let table = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == saved_outfits::KEY_TABLE)
        .context("missing Sim service keys")?;
    let ids = saved_outfits::parse_key_ids(&package.read(table)?)?;
    let mut outfits = BTreeMap::new();
    for instance in saved_outfits::FIRST_OUTFIT_CHUNK.. {
        let key = Tgi {
            type_id: saved_outfits::STREAM_TYPE,
            group: 0,
            instance,
        };
        let Some(chunk) = package.entries().iter().find(|entry| entry.tgi == key) else {
            break;
        };
        outfits.extend(saved_outfits::parse_outfit_chunk(
            &package.read(chunk)?,
            &ids,
        )?);
    }
    Ok(outfits)
}

#[test]
#[ignore = "requires OPENHOOD_TEST_NHD, OPENHOOD_GAME_DIR and a local wgpu adapter"]
fn installed_saved_models() -> Result<()> {
    let root = PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").context("OPENHOOD_GAME_DIR")?);
    let package = Package::open(env::var_os("OPENHOOD_TEST_NHD").context("OPENHOOD_TEST_NHD")?)?;
    let sims = placements(&package)?;
    let outfits = outfits(&package)?;
    let player = env::var_os("OPENHOOD_USER_DIR").filter(|p| !p.is_empty());
    let game = GameInstall::discover_with_user_content(&root, None)?;
    let cache = tempfile::tempdir()?;
    let vfs = Vfs::with_cache(game.sources().to_vec(), &cache.path().join("index"))?;
    let mut server = AssetServer::new(vfs, 2, super::super::ASSET_BUDGET)?;
    character_assembly::register(&mut server)?;
    let vfs = server.vfs();
    let mut masks = 0;
    for file in vfs.iter_type(types::TRACK_MASK) {
        clip::parse_track_mask(&vfs.read(&file)?)?;
        masks += 1;
    }
    let render = super::super::SavedSceneRenderer::open()?;
    let gpu = (&render.device, &render.queue);
    let validation = render
        .device
        .push_error_scope(wgpu::ErrorFilter::Validation);
    let pipeline = SkinningPipeline::new(gpu.0)?;
    let colors = Compositor::new(gpu.0, super::super::ASSET_BUDGET);
    let mut rigs = BTreeSet::new();
    let mut textures = BTreeSet::new();
    let mut geometries = 0;
    let mut vertices = 0;
    let mut adjustments = 0;
    let (mut compiled, mut empty, mut bound) = (0, 0, 0);
    let (mut fabrics, mut hair, mut coat, mut face) = (0, 0, 0, 0);
    let mut issues = BTreeMap::new();
    for (index, sim) in sims.iter().enumerate() {
        let outfit = sim_presets::parse_simo(&outfits[&sim.outfit])?;
        for slot in 0..outfit.parts.len() {
            if outfit
                .material(slot)
                .context("missing saved material")?
                .with_context(|| format!("Sim {index}, preset {slot}"))?
                .is_some()
            {
                compiled += 1;
            } else {
                empty += 1;
            }
        }
        let character = game_character::from_outfit(vfs, sim.outfit, outfit)?;
        bound += character.materials.values().map(Vec::len).sum::<usize>();
        for (key, presets) in &character.materials {
            for preset in presets {
                fabrics += usize::from(game_character::clothing(vfs, preset)?.is_some());
            }
            hair += usize::from(character.human_hair(vfs, *key).is_some());
        }
        coat += character.pet_coat(vfs)?.layers.len();
        face += character.skin_layers(vfs, SkinRegion::Face)?.len();
        for key in &character.material_issues {
            let category = character
                .outfit
                .parts
                .iter()
                .find(|slot| slot.key == Some(*key))
                .and_then(|slot| slot.category);
            *issues
                .entry((category, vfs.get(key).is_some()))
                .or_insert(0usize) += 1;
        }
        let request = character_assembly::request_installed(&server, &character.spec)?;
        let start = Instant::now();
        let scene = loop {
            if let Some(scene) = request.scene() {
                break scene;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(30),
                "assembly timeout"
            );
            std::thread::sleep(Duration::from_millis(1));
        };
        let mut model = abi::with_model(
            &character,
            &outfits[&sim.outfit],
            &scene,
            Some(sim.rig),
            vfs,
            |data| {
                // SAFETY: The adapter lends every attribute until this callback returns.
                unsafe { model::Model::copy(data, vfs) }
            },
        )??;
        let palette = model
            .rig
            .palette(vfs, &sim.samples, &[], &[], &[], Mat4::IDENTITY)
            .with_context(|| format!("sample Sim {index}"))?;
        assert!(palette.iter().all(|matrix| matrix.is_finite()));
        assert_eq!(model.influences.len(), model.mesh.vertices.len());
        assert_eq!(model.appearance.materials.len(), model.mesh.parts.len());
        for key in model.appearance.materials.iter().filter_map(|m| m.diffuse) {
            assert!(vfs.get(&key).is_some());
            textures.insert(key);
        }
        adjustments += model.rig.adjustments.len();
        geometries += model.mesh.parts.len();
        vertices += model.mesh.vertices.len();
        if rigs.insert(sim.rig) {
            let start = Instant::now();
            let maps = model.appearance.compose(vfs, gpu, &colors)?;
            let together = start.elapsed();
            let one_by_one = model
                .appearance
                .compose_each(vfs, gpu, &colors, &mut |outcome| outcome)?;
            let alone = start.elapsed() - together;
            eprintln!("maps composed in {together:.1?}, one after another in {alone:.1?}");
            check_maps(gpu, &maps, &one_by_one)?;
            let (materials, parts) = maps.bind(gpu, &render.preview)?;
            assert!(parts.iter().any(Option::is_some));
            let (mut mesh, skin) = pipeline.upload(
                gpu.0,
                &render.preview,
                &model.mesh,
                (&materials, &parts),
                &model.influences,
                palette.len(),
            )?;
            mesh.set_room_light(gpu.0, gpu.1, Some([[0.2, 0.3, 0.4], [0.; 3], [0.; 3]]))?;
            mesh.set_room_light(
                gpu.0,
                gpu.1,
                Some([[0.2, 0.3, 0.4], [0.4; 3], [0., 1., 0.]]),
            )?;
            mesh.set_room_light(gpu.0, gpu.1, None)?;
            pipeline.dispatch(gpu.0, gpu.1, &skin, &palette)?;
            check_vertices(gpu, &skin, &model.mesh.vertices)?;
            eprintln!("verified GPU skeleton {}", rigs.len());
        }
    }
    super::super::finish_gpu_work(gpu.0, validation)?;
    eprintln!("sources={} sims={} rigs={} meshes={geometries} vertices={vertices} diffuse={} adjustments={adjustments} masks={masks}",
        game.sources().len(), sims.len(), rigs.len(), textures.len());
    eprintln!("compiled={compiled}, empty={empty}, bound={bound}, issues={issues:?}");
    eprintln!("fabrics={fabrics}, hair={hair}, coat={coat}, face={face}");
    assert_eq!((sims.len(), rigs.len()), (54, 4));
    assert_eq!((compiled, empty, adjustments), (567, 109, 8469));
    if player.is_some() {
        // The P01 archive supplies fourteen additional parts, including
        // the active Sim's hair. Do not accept an unbound material here.
        assert!(issues.is_empty());
        assert_eq!((geometries, vertices), (629, 376_074));
        assert_eq!((bound, textures.len()), (566, 141));
        assert_eq!((fabrics, hair, coat, face), (278, 67, 10, 267));
    } else {
        assert_eq!((geometries, vertices), (610, 333_805));
        assert_eq!((bound, textures.len()), (552, 131));
        assert_eq!((fabrics, hair, coat, face), (270, 58, 10, 260));
        assert!(issues.keys().all(|&(_, present)| !present));
        assert_eq!(issues.values().sum::<usize>(), 14);
    }
    Ok(())
}

/// The order in which the maps are composed changes nothing in them.
fn check_maps(gpu: Gpu<'_>, maps: &materials::Colors, others: &materials::Colors) -> Result<()> {
    assert!(maps.slots == others.slots);
    assert_eq!(maps.maps.len(), others.maps.len());
    for (map, other) in maps.maps.iter().zip(&others.maps) {
        assert!(map.slot() == other.slot());
        assert!(texels(gpu, map.texture())? == texels(gpu, other.texture())?);
        let garment = |map: &oh_render::character_material::ComposedMaterial| {
            map.garment().map(|map| texels(gpu, map)).transpose()
        };
        assert!(garment(map)? == garment(other)?);
    }
    Ok(())
}

fn texels((device, queue): Gpu<'_>, texture: &wgpu::Texture) -> Result<Vec<u8>> {
    let size = texture.size();
    let bytes = texture
        .format()
        .block_copy_size(None)
        .context("map format")?;
    let row = (size.width * bytes).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * size.height),
        mapped_at_creation: false,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        size,
    );
    queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    rx.recv()??;
    let data = buffer.slice(..).get_mapped_range()?;
    Ok(data.to_vec())
}

fn check_vertices((device, queue): Gpu<'_>, skin: &Skinning, rest: &[Vertex]) -> Result<()> {
    let size = std::mem::size_of_val(rest) as u64;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        mapped_at_creation: false,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(skin.vertices(), 0, &buffer, 0, size);
    queue.submit([encoder.finish()]);
    let data = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    data.map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    rx.recv()??;
    let bytes = data.get_mapped_range()?;
    let mut changed = 0;
    for (v, base) in bytes.chunks_exact(size_of::<Vertex>()).zip(rest) {
        let position =
            std::array::from_fn(|i| f32::from_le_bytes(v[i * 4..i * 4 + 4].try_into().unwrap()));
        assert!(Vec3::from_array(position).is_finite());
        if Vec3::from_array(position).distance(base.position.into()) > 0.001 {
            changed += 1;
        }
    }
    assert!(changed > 0, "an active saved Sim pose must deform the mesh");
    Ok(())
}

mod crowd;
mod ghosts;
pub(super) mod lot_frame;
