//! What the patches of the installed packs change for the parsers.

use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use oh_assets::catalog::Catalog;
use oh_dbpf::{DbpfError, Tgi};
use oh_formats::{
    audio_ealayer3, audio_layers, audio_snr, audio_tuning, casp, catalog_wall,
    character_materials::{parse_comp, parse_recipe},
    clip, footprint, geom, lights, lot, morphs, name_guid_map, objd,
    rcol::{self, ibuf, mlod, modl, vbuf, vrtf},
    rig, sim_presets, slots, speedtree, stbl, texture, types,
};
use oh_vfs::{GameInstall, Vfs};

type Outcome = std::result::Result<(), String>;

fn ok<T, E: std::fmt::Display>(result: std::result::Result<T, E>) -> Outcome {
    result.map(drop).map_err(|error| error.to_string())
}

/// Every reading of the resource that the engine has, by name; empty for a
/// type without a parser.
fn read_all(vfs: &Vfs, key: Tgi, data: &[u8]) -> Vec<(&'static str, Outcome)> {
    match key.type_id {
        types::OBJD => vec![
            ("objd", ok(objd::parse(data))),
            ("objd catalog", ok(objd::catalog_entry(data))),
            ("objd routing", ok(objd::routing(data))),
            ("objd cutouts", ok(objd::wall_cutouts(data))),
            ("objd spatial cutout", ok(objd::spatial_cutout(data))),
            ("objd floor cutout", ok(objd::floor_cutout(data))),
            ("objd ambience", ok(objd::ambience(data))),
            ("objd snow", ok(objd::catalog_blocks_snow(data))),
            ("objd greenhouse", ok(objd::catalog_marks_greenhouse(data))),
            ("objd water", ok(objd::catalog_blocks_water(data))),
            ("objd moodlets", ok(objd::moodlets(data))),
            ("objd fallback", ok(objd::fallback_object(data))),
            ("objd slot flags", ok(objd::slot_placement_flags(data))),
            ("objd sounds", ok(objd::sound_types(data))),
            ("objd level one", ok(objd::has_level_one_key(data))),
            ("objd presets", ok(objd::object_presets_xml(data))),
            ("objd thumbnail", ok(objd::thumbnail_instance(data))),
            ("objd blueprint", ok(objd::build::blueprint(data))),
        ],
        types::OBJK => vec![
            ("objk model", ok(objd::parse_objk(data))),
            ("objk footprint", ok(objd::parse_objk_footprint_keys(data))),
            ("objk slots", ok(objd::parse_objk_slot_key(data))),
            ("objk outfit", ok(objd::parse_objk_sim_outfit_key(data))),
            ("objk class", ok(objd::parse_objk_script_class(data))),
            ("objk hiding", ok(objd::parse_objk_allows_hiding(data))),
            (
                "objk steering",
                ok(objd::parse_objk_steering_instance(data)),
            ),
            ("objk visibility", ok(objd::parse_objk_visibility(data))),
        ],
        types::CLIP => vec![
            ("clip", ok(clip::parse(data))),
            ("clip root motion", ok(clip::parse_root_motion(data))),
            ("clip events", ok(clip::parse_events(data))),
            ("clip ik", ok(clip::parse_ik_chains(data))),
            ("clip actor", ok(clip::actor_hash(data))),
            ("clip name", ok(clip::name(data))),
        ],
        types::VPXY => vec![
            ("vpxy", ok(objd::parse_vpxy(data))),
            ("vpxy references", ok(objd::parse_vpxy_references(data))),
            ("vpxy bounds", ok(objd::parse_vpxy_bounds(data))),
            ("vpxy state", ok(objd::parse_vpxy_model_state(data))),
        ],
        types::RSLT => vec![
            ("slot table", ok(lot::parse_slot_table(data))),
            (
                "containment",
                rcol::parse(data)
                    .map_err(|error| error.to_string())
                    .and_then(|graph| ok(slots::parse_containment(&graph))),
            ),
            ("slot names", ok(lot::parse_containment_slot_names(data))),
        ],
        types::MODL | types::MLOD => model(data),
        types::SPT2 => vec![
            ("tree bounds", ok(speedtree::bounds(data, key))),
            ("tree collision", ok(speedtree::collision(data, key))),
            ("tree leaves", ok(speedtree::drops_leaves(data, key))),
        ],
        types::AUDIO_SNR => vec![("snr", sample(vfs, key, data))],
        types::AUDT => vec![
            ("event", ok(audio_tuning::parse(data))),
            ("event layer", ok(audio_layers::parse_layer(data))),
        ],
        types::CASP => vec![("casp", ok(casp::parse(data)))],
        types::GEOM => vec![("geom", ok(geom::parse(data)))],
        types::BGEO => vec![("morph", ok(morphs::parse_geometry(data)))],
        types::BLEND_INFO => vec![("blend", ok(morphs::parse_blend(data)))],
        types::BONE_DELTA => vec![("bone deltas", ok(morphs::parse_bone_deltas(data)))],
        types::RIG => vec![("rig", ok(rig::parse_with_ik(data)))],
        types::STBL => vec![("strings", ok(stbl::parse(data)))],
        types::DDS => vec![("texture", ok(texture::parse(data)))],
        types::TXTC => vec![("recipe", ok(parse_recipe(data)))],
        types::XML => vec![("xml", xml(data))],
        types::SIMO => vec![("outfit", ok(sim_presets::parse_simo(data)))],
        types::NGMP => vec![("name guid map", ok(name_guid_map::parse(data)))],
        types::ROOF_PATTERN => vec![("roof pattern", ok(objd::parse_roof_pattern(data)))],
        types::STAIR_STYLE => {
            vec![("stair railing", ok(objd::build::stair_railing(data)))]
        }
        footprint::TYPE_ID => vec![("footprint", ok(footprint::parse(data)))],
        catalog_wall::FINISH_TYPE => vec![
            ("finish", ok(catalog_wall::parse_finish(data))),
            ("finish product", ok(objd::finish_product(data))),
            ("finish presets", ok(objd::finish_presets_xml(data))),
        ],
        catalog_wall::TERRAIN_BRUSH_TYPE => {
            vec![("terrain brush", ok(catalog_wall::parse_terrain_brush(data)))]
        }
        0x0418_FE2A => vec![("fence", ok(objd::build::fence_segment(data)))],
        0x03B4_C61D => vec![(
            "lights",
            rcol::parse(data)
                .map_err(|error| error.to_string())
                .and_then(|graph| ok(lights::parse_lights(&graph))),
        )],
        _ => Vec::new(),
    }
}

fn sample(vfs: &Vfs, key: Tgi, data: &[u8]) -> Outcome {
    if data.get(4).map_or(true, |info| info >> 6 != 1) {
        return ok(audio_snr::decode(data));
    }
    // The header keeps the audio in another resource.
    let stream = vfs
        .get(&Tgi {
            type_id: types::AUDIO_SNS,
            ..key
        })
        .ok_or("missing stream")?;
    let stream = vfs.read(&stream).map_err(|error| error.to_string())?;
    ok(audio_ealayer3::decode_stream(data, &stream))
}

fn model(data: &[u8]) -> Vec<(&'static str, Outcome)> {
    let graph = match rcol::parse(data) {
        Ok(graph) => graph,
        Err(error) => return vec![("rcol", Err(error.to_string()))],
    };
    let mut results = vec![("rcol", Ok(()))];
    for chunk in &graph.chunks {
        let data = &chunk.data;
        if chunk.has_tag(b"MODL") {
            results.push(("modl", ok(modl::parse(data))));
        } else if chunk.has_tag(b"MLOD") {
            results.push(("mlod", ok(mlod::parse(data))));
        } else if chunk.has_tag(b"VBUF") {
            results.push(("vbuf", ok(vbuf::parse(data))));
        } else if chunk.has_tag(b"IBUF") {
            results.push(("ibuf", ok(ibuf::parse(data))));
        } else if chunk.has_tag(b"VRTF") {
            results.push(("vrtf", ok(vrtf::parse(data))));
        }
    }
    // One outcome per reading, the first failure if there is one.
    results.sort_by_key(|(name, outcome)| (*name, outcome.is_ok()));
    results.dedup_by_key(|(name, _)| *name);
    results
}

fn xml(data: &[u8]) -> Outcome {
    let text = match data.strip_prefix(b"\xff\xfe") {
        Some(units) => String::from_utf16(
            &units
                .chunks_exact(2)
                .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
                .collect::<Vec<_>>(),
        )
        .map_err(|error| error.to_string())?,
        None => String::from_utf8(data.to_vec()).map_err(|error| error.to_string())?,
    };
    ok(parse_comp(text.as_bytes()))
}

/// The game without the patches of its packs and with them.
fn mount(game: &Path, scratch: &Path) -> Result<[Vfs; 2]> {
    let install = GameInstall::discover_with_user_content(game, None)?;
    let patched = install.sources().to_vec();
    let mut plain = patched.clone();
    plain.retain(|source| {
        let mut parts = source.path().components();
        !parts.any(|part| part.as_os_str() == "DeltaPackages")
    });
    ensure!(plain.len() < patched.len(), "no patch is mounted");
    Ok([
        Vfs::with_cache(plain, &scratch.join("old"))?,
        Vfs::with_cache(patched, &scratch.join("new"))?,
    ])
}

/// The keys of a build product, which follow its body.
fn key_table(data: &[u8]) -> Option<Vec<Tgi>> {
    let word = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let table = word(4)? as usize + 8;
    let count = word(table)? as usize;
    (0..count.min(data.len() / 16))
        .map(|index| {
            let at = table + 4 + index * 16;
            Some(Tgi {
                type_id: word(at)?,
                group: word(at + 4)?,
                instance: u64::from(word(at + 8)?) | u64::from(word(at + 12)?) << 32,
            })
        })
        .collect()
}

/// Fences, stairs, railings, wall and floor finishes, roof patterns.
const BUILD_PRODUCTS: [u32; 5] = [
    0x0418_FE2A,
    types::STAIR_STYLE,
    types::RAILING_STYLE,
    catalog_wall::FINISH_TYPE,
    types::ROOF_PATTERN,
];

/// Follows every catalog object to its models and textures, and every OBJK,
/// VPXY and build product to all they name, without the patches and with
/// them. No object may lose what it had. Prints only counts and keys.
#[test]
#[ignore = "requires local Steam 1.67.2 game content"]
fn patched_objects_keep_their_models_and_references() -> Result<()> {
    let game = PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?);
    let scratch = tempfile::tempdir()?;
    let mounts = mount(&game, scratch.path())?;
    let [old, new] = &mounts;
    let readable = |vfs: &Vfs, key: &Tgi| vfs.find(key).is_some_and(|row| vfs.read(&row).is_ok());

    let catalogs = [Catalog::new(old, 0)?, Catalog::new(new, 0)?];
    let mut lost = Vec::new();
    let (mut objects, mut textured) = (0, 0);
    for row in new.iter_type(types::OBJD) {
        let key = row.tgi();
        if new.is_removed(&row)? || old.get(&key).is_none() {
            continue;
        }
        let [Ok(before), Ok(after)] = [&catalogs[0], &catalogs[1]].map(|c| c.resolve(key)) else {
            lost.push(format!("{key}: unreadable"));
            continue;
        };
        objects += usize::from(after.mesh_tgi.is_some());
        textured += usize::from(!after.diffuse.is_empty());
        if before.mesh_tgi.is_some() && after.mesh_tgi.is_none() {
            lost.push(format!("{key}: no model"));
        } else if !before.diffuse.is_empty() && after.diffuse.is_empty() {
            lost.push(format!("{key}: no texture"));
        }
    }

    // The references of one resource, or none if it does not read.
    let named = |vfs: &Vfs, key: Tgi| -> Vec<Tgi> {
        let Some(data) = vfs.get(&key).and_then(|row| vfs.read(&row).ok()) else {
            return Vec::new();
        };
        if key.type_id == types::VPXY {
            let references = objd::parse_vpxy_references(&data).unwrap_or_default();
            return references.into_iter().map(|row| row.key).collect();
        }
        if BUILD_PRODUCTS.contains(&key.type_id) {
            let keys = key_table(&data).unwrap_or_default();
            return keys.into_iter().filter(|key| key.type_id != 0).collect();
        }
        let model = objd::parse_objk(&data).ok().flatten();
        let footprints = objd::parse_objk_footprint_keys(&data).unwrap_or_default();
        model
            .into_iter()
            .chain(footprints.into_iter().flatten())
            .collect()
    };
    let mut paired = BTreeMap::<(u32, u32), usize>::new();
    let mut read = BTreeMap::<u32, usize>::new();
    for type_id in [types::OBJK, types::VPXY].into_iter().chain(BUILD_PRODUCTS) {
        for row in new.iter_type(type_id) {
            let key = row.tgi();
            let had = named(old, key);
            let whole = had.iter().all(|key| readable(old, key));
            let has = named(new, key);
            *read.entry(type_id).or_insert(0) += usize::from(!has.is_empty());
            for reference in has.iter().filter(|key| !readable(new, key)) {
                if whole && !had.is_empty() || readable(old, reference) {
                    lost.push(format!("{key}: names absent {reference}"));
                } else if !had.contains(reference) {
                    // It named absent parts before, and no package has this one.
                    println!("GAP {key}: names absent {reference}");
                }
            }
            for reference in has {
                if new.get(&reference).is_none() && new.find(&reference).is_some() {
                    *paired.entry((type_id, reference.type_id)).or_insert(0) += 1;
                }
            }
        }
    }
    println!("OBJECTS with a model {objects}, with a texture {textured}");
    for (type_id, count) in &read {
        println!("NAMING {type_id:08X}: {count}");
    }
    for ((from, to), count) in &paired {
        println!("PAIRED {from:08X} -> {to:08X}: {count}");
    }
    for line in &lost {
        println!("LOST {line}");
    }
    ensure!(lost.is_empty(), "{} objects lost something", lost.len());
    Ok(())
}

/// Reads both versions of every resource that a patch replaces and prints,
/// by type, the readings that fail in the new one only. A resource that a
/// patch removes has to stay unreadable. Prints only counts and keys.
#[test]
#[ignore = "requires local Steam 1.67.2 game content"]
fn patched_resources_read_as_well_as_those_they_replace() -> Result<()> {
    let game = PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?);
    let scratch = tempfile::tempdir()?;
    let [old, new] = mount(&game, scratch.path())?;

    let mut counts = BTreeMap::<(String, &str), [usize; 4]>::new();
    let mut changed = BTreeMap::<String, [usize; 4]>::new();
    let mut worse = Vec::new();
    let mut neither = BTreeMap::<(&str, String), usize>::new();
    for resource in new.iter() {
        let key = resource.tgi();
        let previous = old.get(&key);
        if previous.and_then(|row| old.source(&row)) == new.source(&resource) {
            continue;
        }
        let kind = format!(
            "{:08X} {}",
            key.type_id,
            types::name(key.type_id).unwrap_or("-")
        );
        let row = changed.entry(kind.clone()).or_default();
        let after = match new.read(&resource) {
            Ok(bytes) => bytes,
            Err(error) => {
                ensure!(
                    matches!(error.downcast_ref(), Some(DbpfError::NoResourceStream(_))),
                    "{key}: {error:#}"
                );
                row[1] += 1;
                continue;
            }
        };
        let mounted = previous.is_some();
        let before = previous.and_then(|row| old.read(&row).ok());
        if before.as_ref() == Some(&after) {
            row[2] += 1;
            continue;
        }
        row[if before.is_some() { 0 } else { 3 }] += 1;
        let earlier: BTreeMap<_, _> = before
            .map(|bytes| read_all(&old, key, &bytes))
            .into_iter()
            .flatten()
            .collect();
        for (name, outcome) in read_all(&new, key, &after) {
            let was = earlier.get(name).map_or(true, |was| was.is_ok());
            let index = match (was, outcome.is_ok()) {
                (true, true) => 0,
                (true, false) => 1,
                (false, true) => 2,
                (false, false) => 3,
            };
            counts.entry((kind.clone(), name)).or_default()[index] += 1;
            match (index, outcome) {
                // Mounted before the patches had their place as well.
                (1, Err(reason)) if !mounted => println!("UNREAD {key} {name}: {reason}"),
                (1, Err(reason)) => worse.push(format!("{key} {name}: {reason}")),
                (3, Err(reason)) => *neither.entry((name, reason)).or_insert(0) += 1,
                _ => {}
            }
        }
    }
    for (kind, [content, removed, same, added]) in &changed {
        println!("TYPE {kind}: changed {content}, removed {removed}, same bytes {same}, only in patches {added}");
    }
    for ((kind, name), [both, lost, gained, failed]) in &counts {
        println!(
            "READ {kind} {name}: both {both}, worse {lost}, better {gained}, neither {failed}"
        );
    }
    for ((name, reason), count) in &neither {
        println!("NEITHER {name}: {count} x {reason}");
    }
    for line in &worse {
        println!("WORSE {line}");
    }
    ensure!(worse.is_empty(), "{} readings got worse", worse.len());
    Ok(())
}
