use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use oh_assets::{
    character_assembly,
    game_character::{self, EyeTint, SkinLayer},
    morphs::MorphProblem,
    preset_audit::{self, Issue},
    AssetServer,
};
use oh_formats::{
    character_materials::{parse_tone, PatternColor, SkinRegion},
    sim_presets, texture, types,
};
use oh_vfs::{GameInstall, Vfs};

#[derive(Default, Debug)]
struct Totals {
    indexed: usize,
    read: usize,
    complete: usize,
    with_missing: usize,
    with_missing_direct: usize,
    with_unreadable: usize,
    with_unknown_structure: usize,
    versions: BTreeMap<Option<u32>, usize>,
    missing_types: BTreeMap<u32, usize>,
    structure_errors: BTreeMap<String, usize>,
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn installed_definitions_select_everyday_outfits_from_the_category_map() -> anyhow::Result<()> {
    let path = std::env::var_os("OPENHOOD_GAME_DIR").expect("set OPENHOOD_GAME_DIR");
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let mut presets = 0;
    let mut selected = BTreeSet::new();
    for entry in vfs.iter_type(types::SIME) {
        let categories = sim_presets::parse_sime_outfits(&vfs.read(&entry)?)?;
        let outfit = categories
            .iter()
            .find(|entry| entry.category == sim_presets::EVERYDAY_OUTFIT)
            .and_then(|entry| entry.outfits.first())
            .expect("stock SIME is missing its Everyday outfit");
        let resource = vfs.get(outfit).expect("selected SIMO is missing");
        sim_presets::parse_simo(&vfs.read(&resource)?)?;
        selected.insert(*outfit);
        presets += 1;
    }
    println!(
        "SIME with Everyday outfits: {presets}, unique Everyday SIMO: {}",
        selected.len()
    );
    assert!(presets > 0);
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn installed_everyday_outfits_resolve_part_geometry() -> anyhow::Result<()> {
    use character_assembly::AssemblyIssue;

    let path = std::env::var_os("OPENHOOD_GAME_DIR").expect("set OPENHOOD_GAME_DIR");
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let presets: Vec<_> = vfs
        .iter_type(types::SIME)
        .map(|entry| entry.tgi())
        .collect();
    let mut server = AssetServer::new(vfs, 2, 128 * 1024 * 1024)?;
    character_assembly::register(&mut server)?;
    let mut fully_resolved = 0;
    let mut usable = 0;
    let mut groups = BTreeMap::new();
    let mut base_groups = BTreeSet::new();
    let mut deformed_without_errors = 0;
    let mut deformation_errors = BTreeMap::new();
    let mut material_presets = 0;
    let mut unmatched_material_presets = 0;
    let mut unmatched_material_categories = BTreeMap::new();
    let mut outfits_with_unmatched_materials = 0;
    let mut outfits_with_unresolved_clothing = 0;
    let mut clothing_templates = 0;
    let mut solid_clothing_inputs = 0;
    let mut patterned_clothing_inputs = 0;
    let mut patterned_example = None;
    let mut hsv_clothing_inputs = 0;
    let mut hsv_example = None;
    let mut stencil_clothing_inputs = 0;
    let mut stencil_example = None;
    let mut missing_clothing_overlays = BTreeMap::new();
    let mut tones = BTreeSet::new();
    let mut tone_maps = BTreeMap::new();
    let mut tone_flags = BTreeSet::new();
    let mut outfit_flags = BTreeSet::new();
    let mut skin_details = BTreeSet::new();
    let mut skin_ramp_regions = BTreeSet::new();
    let mut with_skin_input = 0;
    let mut missing_skin_input = 0;
    let mut rig_matches = BTreeMap::new();
    let mut rigs = BTreeMap::new();
    let mut with_bone_adjustments = 0;
    let mut pet_outfits = 0;
    let mut pelt_layers = 0;
    let mut animal_hair_parts = 0;
    let mut human_hair_parts = 0;
    let mut face_hair_layers = 0;
    let mut scalp_hair_layers = 0;
    let mut hats = 0;
    let mut resolved_hats = 0;
    let mut eye_paints = 0;
    let mut eye_meshes = 0;
    let mut bone_issues = BTreeMap::new();
    let mut bone_example = None;
    let mut face_tints = 0;
    let mut face_masks = 0;
    let mut face_example = None;
    let mut robot_colors = 0;
    let mut geometry_issue_kinds = BTreeMap::new();
    let mut unique_geometry_missing = BTreeSet::new();
    let mut unique_bones_missing = BTreeSet::new();
    let mut input_complete = 0;
    let mut partial_reasons = BTreeMap::new();
    let mut unmatched_shapes = BTreeMap::new();
    for preset in &presets {
        let model = game_character::load(server.vfs(), *preset)?;
        for material in model.materials.values().flatten().filter(|material| {
            material.name == "HairUniversal"
                && material
                    .values
                    .get("IsHat")
                    .is_some_and(|value| value.eq_ignore_ascii_case("true"))
        }) {
            hats += 1;
            resolved_hats +=
                usize::from(game_character::clothing(server.vfs(), material)?.is_some());
        }
        human_hair_parts += model
            .materials
            .keys()
            .filter(|key| model.human_hair(server.vfs(), **key).is_some())
            .count();
        scalp_hair_layers += model.scalp_hair(server.vfs()).count();
        if model.outfit.appearance.species == Some(0x10000) {
            let mut has_mask = false;
            let mut has_tint = false;
            for layer in model.skin_layers(server.vfs(), SkinRegion::Face)? {
                match layer {
                    SkinLayer::Hair(_) => face_hair_layers += 1,
                    SkinLayer::Tint { .. } => {
                        face_tints += 1;
                        has_tint = true;
                    }
                    SkinLayer::Overlay(paint) if matches!(paint.tint, EyeTint::Masked { .. }) => {
                        face_masks += 1;
                        has_mask = true;
                    }
                    SkinLayer::Overlay(_) | SkinLayer::Tattoo(_) => {}
                }
            }
            if has_mask && has_tint {
                face_example.get_or_insert(*preset);
            }
        }
        material_presets += model.materials.values().map(Vec::len).sum::<usize>();
        unmatched_material_presets += model.material_issues.len();
        if !model.material_issues.is_empty() {
            outfits_with_unmatched_materials += 1;
        }
        for key in &model.material_issues {
            let resource = server.vfs().get(key).expect("selected CASP absent");
            let bytes = server.vfs().read(&resource)?;
            let part = oh_formats::casp::parse(&bytes)?;
            let category = part.category;
            *unmatched_material_categories.entry(category.0).or_insert(0) += 1;
        }
        let mut unresolved_clothing = false;
        for material in model
            .materials
            .values()
            .flatten()
            .filter(|preset| matches!(preset.name.as_str(), "CasRgbMask" | "CasRgbaMask"))
        {
            clothing_templates += 1;
            if let Some(clothing) = game_character::clothing(server.vfs(), material)? {
                robot_colors += usize::from(model.outfit.appearance.species == Some(0x100));
                if !clothing.stencils.is_empty() {
                    stencil_clothing_inputs += 1;
                    stencil_example.get_or_insert(*preset);
                }
                if clothing.fabrics.iter().flatten().any(|fabric| {
                    fabric
                        .paint
                        .layers
                        .iter()
                        .any(|(_, color)| matches!(color, PatternColor::Hsv { .. }))
                }) {
                    hsv_clothing_inputs += 1;
                    if model.outfit.appearance.species == Some(0x10000) && hsv_example.is_none() {
                        hsv_example = Some(*preset);
                    }
                }
                if clothing
                    .fabrics
                    .iter()
                    .flatten()
                    .any(|fabric| fabric.paint.mask.is_some())
                {
                    patterned_clothing_inputs += 1;
                    if model.outfit.appearance.species == Some(0x10000)
                        && patterned_example.is_none()
                    {
                        patterned_example = Some(*preset);
                    }
                } else {
                    solid_clothing_inputs += 1;
                }
            } else {
                unresolved_clothing = true;
                if let Some(key) = material
                    .texture("Overlay")
                    .filter(|key| server.vfs().get(key).is_none())
                {
                    *missing_clothing_overlays.entry(key).or_insert(0) += 1;
                }
            }
        }
        outfits_with_unresolved_clothing += usize::from(unresolved_clothing);
        if let Some(tone) = model.outfit.appearance.skin_tone {
            let appearance = &model.outfit.appearance;
            outfit_flags.insert((appearance.age, appearance.gender, appearance.species));
            if tones.insert(tone) {
                let resource = server.vfs().get(&tone).expect("skin tone is missing");
                let parsed = parse_tone(&server.vfs().read(&resource)?)?;
                let region_flags: BTreeSet<_> = parsed
                    .maps
                    .iter()
                    .map(|maps| (maps.region, maps.applicability))
                    .collect();
                tone_flags.insert(region_flags);
                let ramp = parsed.ramp.expect("tone is missing ramp");
                let resource = server.vfs().get(&ramp).expect("tone ramp is missing");
                let bytes = server.vfs().read(&resource)?;
                let ramp = texture::parse(&bytes)?;
                let regions: BTreeSet<_> = parsed.maps.iter().map(|item| item.region).collect();
                let dimensions = ramp.mips()[0].dimensions();
                *tone_maps
                    .entry((parsed.version, dimensions, regions))
                    .or_insert(0) += 1;
            }
        }
        base_groups.extend(model.geometry_aliases.keys().copied());
        let request = character_assembly::request_installed(&server, &model.spec)?;
        let start = Instant::now();
        let scene = loop {
            if let Some(scene) = request.scene() {
                break scene;
            }
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "assembly timed out at {preset}"
            );
            thread::sleep(Duration::from_millis(1));
        };
        let appearance = &model.outfit.appearance;
        let eye_slots: Vec<_> = scene
            .parts
            .iter()
            .filter(|part| part.category.0 == 23)
            .collect();
        if !eye_slots.is_empty() {
            let paints = model.eye_paints(server.vfs())?;
            assert!(!paints.is_empty(), "{preset} lacks eye color inputs");
            eye_paints += paints.len();
            eye_meshes += eye_slots.iter().flat_map(|slot| slot.meshes()).count();
            let target = match preset.instance {
                0x025d018a413c9b89 => Some(3),
                0x10016e40c6d73745 | 0x0347050c0c358dc3 => Some(47),
                _ => None,
            };
            if let Some(category) = target {
                let hits = eye_atlas_coverage(server.vfs(), &scene, paints[0].overlay, category)?;
                assert!(hits > 0, "{preset} eye overlay missed the target meshes");
                println!("Eye overlay {preset} covers {hits} opaque triangle centers");
            }
        }
        if matches!(appearance.species, Some(0x200 | 0x300 | 0x400 | 0x500)) {
            let coat = model.pet_coat(server.vfs())?;
            assert!(!coat.layers.is_empty(), "{preset} lacks coat layers");
            assert!(
                coat.unavailable.is_empty(),
                "{preset} missing coat layers: {:?}",
                coat.unavailable
            );
            let body = scene
                .parts
                .iter()
                .find(|part| part.category.0 == 47)
                .expect("pet preset has no body part");
            assert!(
                model.animal_body(server.vfs(), body.key)?.is_some(),
                "{preset} lacks body color inputs"
            );
            pelt_layers += coat.layers.len();
            pet_outfits += 1;
            animal_hair_parts += scene
                .parts
                .iter()
                .filter(|part| model.animal_hair(server.vfs(), part.key).is_some())
                .count();
        }
        let rig_key = model.rig_key().expect("unmapped stock outfit rig");
        let rig = match rigs.entry(rig_key) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => entry.insert(
                oh_tools::animation_data::load_skeleton(server.vfs(), rig_key)?,
            ),
        };
        for mesh in scene.parts.iter().flat_map(|part| part.meshes()) {
            for &bone in &mesh.bone_hashes {
                assert!(
                    rig.slot(bone).is_some(),
                    "{preset} mesh {} bone {bone:08X} absent in {rig_key}",
                    mesh.key
                );
            }
        }
        *rig_matches.entry(rig_key).or_insert(0) += 1;
        let morphs = model.bone_morphs(server.vfs());
        let bone_inputs_complete = morphs
            .issues
            .iter()
            .all(|issue| matches!(issue.problem, MorphProblem::Placeholder { .. }));
        for issue in morphs.issues {
            let label = match issue.problem {
                MorphProblem::MissingResource { resource } => {
                    unique_bones_missing.insert(resource);
                    "missing"
                }
                MorphProblem::Unreadable { .. } => "unreadable",
                MorphProblem::UnsupportedTarget { .. } => "unsupported",
                _ => "other",
            };
            *bone_issues.entry(label).or_insert(0) += 1;
        }
        if !morphs.adjustments.is_empty() {
            let pose = rig
                .bone_morph_pose(
                    morphs
                        .adjustments
                        .iter()
                        .map(|row| (&row.delta, row.weight)),
                )
                .map_err(|error| anyhow::anyhow!("{preset} bone pose: {error:#}"))?;
            let mut influences = Vec::new();
            for mesh in scene.parts.iter().flat_map(|part| part.meshes()) {
                oh_tools::animation_data::append_influences(&mut influences, mesh, rig)?;
            }
            if appearance.species == Some(0x10000)
                && pose
                    .skinning()
                    .iter()
                    .any(|matrix| !matrix.abs_diff_eq(glam::Mat4::IDENTITY, 1e-5))
            {
                bone_example.get_or_insert(*preset);
            }
            with_bone_adjustments += 1;
        }
        if appearance.species == Some(0x10000) {
            if let Some(tone) = model.skin_tone(server.vfs())? {
                let regions: BTreeSet<_> = scene
                    .parts
                    .iter()
                    .filter(|part| part.meshes().next().is_some())
                    .filter_map(|part| match part.category.0 {
                        2 => Some(SkinRegion::Scalp),
                        3 => Some(SkinRegion::Face),
                        4..=7 => Some(SkinRegion::Body),
                        _ => None,
                    })
                    .collect();
                for region in regions {
                    let maps = tone.maps_for(region, appearance.age, appearance.gender, 0x10000);
                    if let Some((light, dark)) =
                        maps.and_then(|maps| maps.keys[2].zip(maps.keys[1]))
                    {
                        with_skin_input += 1;
                        skin_details.extend([light, dark]);
                        let ramp = tone.ramp.expect("missing ramp in stock human tone");
                        if skin_ramp_regions.insert((ramp, region)) {
                            let read = |key| {
                                let vfs = server.vfs();
                                let entry = vfs.get(&key).expect("missing skin image");
                                let bytes = vfs.read(&entry)?;
                                oh_render::preview::prepare_texture(&bytes, false)
                            };
                            let rgba = oh_render::character_material::prepare_skin_tone(
                                &read(ramp)?,
                                &read(light)?,
                                Some(&read(dark)?),
                                maps.and_then(|maps| maps.keys[4])
                                    .map(read)
                                    .transpose()?
                                    .as_ref(),
                                appearance
                                    .skin_tone_position
                                    .expect("missing skin position"),
                            )?;
                            assert!(rgba
                                .data
                                .as_chunks::<4>()
                                .0
                                .iter()
                                .any(|pixel| pixel[..3] != [0; 3]));
                            assert!(rgba
                                .data
                                .as_chunks::<4>()
                                .0
                                .iter()
                                .all(|pixel| pixel[3] == 255));
                        }
                    } else {
                        missing_skin_input += 1;
                    }
                }
            }
        }
        fully_resolved += usize::from(scene.bounds.is_some() && scene.issues.is_empty());
        usable += usize::from(scene.usable);
        match model.deform(server.vfs(), &scene) {
            Ok(result) if !result.meshes.is_empty() => {
                deformed_without_errors += 1;
                let geometry_inputs_complete = result.issues.iter().all(|issue| {
                    matches!(
                        issue.problem,
                        MorphProblem::NoDelta { .. } | MorphProblem::Placeholder { .. }
                    )
                });
                let reasons: Vec<_> = [
                    (!scene.issues.is_empty(), "part geometry"),
                    (!model.material_issues.is_empty(), "material association"),
                    (unresolved_clothing, "clothing"),
                    (!bone_inputs_complete, "bone morph"),
                    (!geometry_inputs_complete, "geometry morph"),
                ]
                .into_iter()
                .filter_map(|(partial, reason)| partial.then_some(reason))
                .collect();
                if reasons.is_empty() {
                    input_complete += 1;
                } else {
                    *partial_reasons.entry(reasons).or_insert(0) += 1;
                }
                for issue in result.issues {
                    let name = match issue.problem {
                        MorphProblem::MissingResource { resource } => {
                            unique_geometry_missing.insert(resource);
                            "missing"
                        }
                        MorphProblem::IncompatibleMesh { .. } => {
                            let category = scene
                                .parts
                                .iter()
                                .find(|part| Some(part.key) == issue.part)
                                .map(|part| part.category.0);
                            let control = if issue.control.starts_with("face_") {
                                "face"
                            } else {
                                issue.control.as_str()
                            };
                            *unmatched_shapes
                                .entry((category, control.to_owned()))
                                .or_insert(0) += 1;
                            "incompatible"
                        }
                        MorphProblem::NoDelta { .. } => "no delta",
                        MorphProblem::UnsupportedTarget { .. } => "unsupported",
                        MorphProblem::MissingLink => "missing link",
                        MorphProblem::UnknownControl => "unknown control",
                        MorphProblem::Unreadable { .. } => "unreadable",
                        MorphProblem::Placeholder { .. } => "placeholder",
                        MorphProblem::CyclicLink { .. } => "cycle",
                    };
                    *geometry_issue_kinds.entry(name).or_insert(0) += 1;
                }
                if *preset == "04F88964:00000000:025D018A413C9B89".parse()? {
                    let face = scene
                        .parts
                        .iter()
                        .find(|part| part.category.0 == 3)
                        .expect("missing face")
                        .key;
                    let max_displacement = result
                        .meshes
                        .iter()
                        .filter(|mesh| mesh.part == face)
                        .flat_map(|mesh| mesh.positions.iter().zip(&mesh.source.positions))
                        .flat_map(|(left, right)| {
                            (0..3).map(move |axis| (left[axis] - right[axis]).abs())
                        })
                        .fold(0.0_f32, f32::max);
                    assert!(
                        max_displacement > 0.0 && max_displacement < 0.02,
                        "invalid face displacement {max_displacement}"
                    );
                }
            }
            Ok(_) => {
                *deformation_errors
                    .entry("no deformed meshes".into())
                    .or_insert(0) += 1
            }
            Err(error) => *deformation_errors.entry(error.to_string()).or_insert(0) += 1,
        }
        for issue in &scene.issues {
            use AssemblyIssue::*;
            let key = match issue {
                PartUnavailable { .. } => "part unavailable",
                ResourceUnavailable { .. } => "mesh resource unavailable",
                UnsupportedCategory { .. } => "unsupported category",
                Conflict { .. } => "conflict",
                LodFallback { .. } => "LOD fallback",
                MaterialFallback { .. } => "material fallback",
                MissingRequired { .. } => "required category absent",
            };
            *groups.entry(key).or_insert(0) += 1;
        }
    }
    for (rig_key, count) in rig_matches {
        println!("Rig {rig_key}: {count} SIME");
    }
    println!("SIME with evaluated BOND pose: {with_bone_adjustments}; example: {bone_example:?}; issues: {bone_issues:?}");
    println!(
        "Pet SIME with coat and body inputs: {pet_outfits}, resolved pelt layers: {pelt_layers}, AnimalHair parts: {animal_hair_parts}"
    );
    assert!(pet_outfits > 0);
    assert!(eye_paints > 0);
    assert!(face_tints > 0 && face_masks > 0);
    println!("Human face layers: {face_tints} skin tints and {face_masks} masked overlays; example: {face_example:?}.");
    assert!(robot_colors > 0);
    println!("Robot shell color recipes: {robot_colors}.");
    println!("Installed eye overlays: {eye_paints}; separate eye slot meshes: {eye_meshes}");
    assert!(human_hair_parts > 0);
    println!("Human hair hat recipes: {resolved_hats}/{hats}.");
    println!("Human hair color inputs: {human_hair_parts} parts, {face_hair_layers} face and {scalp_hair_layers} scalp layers.");
    assert!(with_bone_adjustments > 0);
    assert!(bone_example.is_some());
    println!("SIME geometry: {fully_resolved} fully resolved, {usable} usable, {} audited. Alternate CASP groups: {}. Issues: {groups:?}", presets.len(), base_groups.len());
    println!("Deformation returned meshes for {deformed_without_errors} presets. Errors: {deformation_errors:?}");
    println!("Preset assembly audit: {input_complete} complete and {} partial across geometry, morph operations and clothing dependencies.", usable.saturating_sub(input_complete));
    println!("Partial presets by reason: {partial_reasons:?}.");
    let missing_instances: BTreeSet<_> = unique_geometry_missing
        .iter()
        .chain(&unique_bones_missing)
        .map(|key| key.instance)
        .collect();
    let mut alternates = BTreeMap::new();
    for key in [
        types::BLEND_INFO,
        types::FACE,
        types::BGEO,
        types::VPXY,
        types::BONE_DELTA,
    ]
    .into_iter()
    .flat_map(|kind| server.vfs().iter_type(kind))
    .map(|entry| entry.tgi())
    .filter(|key| missing_instances.contains(&key.instance))
    {
        *alternates.entry((key.type_id, key.group)).or_insert(0) += 1;
    }
    println!("Morph diagnostics: {geometry_issue_kinds:?}; missing {} geometry and {} bone resource keys; alternate types and groups: {alternates:X?}.", unique_geometry_missing.len(), unique_bones_missing.len());
    println!("Morphs with no matching vertex interval by CASP category and control: {unmatched_shapes:?}.");
    println!("Material presets: {material_presets} matched or filled from CASP, {unmatched_material_presets} unconfirmed.");
    println!("Unconfirmed material records in {outfits_with_unmatched_materials} outfits by CASP category: {unmatched_material_categories:?}.");
    println!("Clothing templates: {solid_clothing_inputs} solid and {patterned_clothing_inputs} patterned compositions with supported inputs out of {clothing_templates}.");
    assert!(hsv_clothing_inputs > 0);
    println!("Patterned clothing compositions using HSVShift: {hsv_clothing_inputs}; example human preset: {hsv_example:?}");
    assert!(stencil_clothing_inputs > 0);
    println!("Clothing compositions using stencils: {stencil_clothing_inputs}; example: {stencil_example:?}; {outfits_with_unresolved_clothing} outfits with unresolved recipes; missing overlays: {missing_clothing_overlays:?}");
    if let Some(preset) = patterned_example {
        println!("Example human preset with patterned clothing: {preset}");
    }
    println!("Decoded tones and ramp dimensions (version, dimensions, regions): {tone_maps:?}");
    println!("TONE region and applicability masks: {tone_flags:X?}; SIMO age/gender/species: {outfit_flags:X?}");
    let mut detail_shapes = BTreeMap::new();
    for key in skin_details {
        let resource = server
            .vfs()
            .get(&key)
            .expect("skin detail image is missing");
        let bytes = server.vfs().read(&resource)?;
        let details = texture::parse(&bytes)?;
        let rgba = details.to_rgba8(0)?;
        let transparent = rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 255);
        *detail_shapes
            .entry((details.mips()[0].dimensions(), transparent))
            .or_insert(0) += 1;
    }
    println!("Human outfit region selections: {with_skin_input} have light and dark textures, {missing_skin_input} missing. Detail image shapes and non-opaque alpha: {detail_shapes:?}");
    println!(
        "Evaluated {} stock ramp/skin-region combinations",
        skin_ramp_regions.len()
    );
    assert!(!skin_ramp_regions.is_empty());
    assert!(!presets.is_empty() && usable > 0);
    Ok(())
}

fn eye_atlas_coverage(
    vfs: &Vfs,
    scene: &character_assembly::CharacterScene,
    overlay: oh_dbpf::Tgi,
    category: u32,
) -> anyhow::Result<usize> {
    let resource = vfs.get(&overlay).expect("eye overlay was resolved");
    let bytes = vfs.read(&resource)?;
    let dds = texture::parse(&bytes)?;
    let (width, height) = dds.mips()[0].dimensions();
    let pixels = dds.to_rgba8(0)?;
    let mut hits = 0;
    for mesh in scene
        .parts
        .iter()
        .filter(|part| part.category.0 == category)
        .flat_map(|part| part.meshes())
    {
        let Some(uv) = mesh.uv_channels.first() else {
            continue;
        };
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let center = |axis: usize| {
                triangle
                    .iter()
                    .map(|&index| uv[index as usize][axis])
                    .sum::<f32>()
                    / 3.
            };
            let x = ((center(0) * width as f32) as u32).min(width - 1);
            let y = ((center(1) * height as f32) as u32).min(height - 1);
            hits += usize::from(pixels[(4 * (y * width + x) + 3) as usize] > 127);
        }
    }
    Ok(hits)
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn installed_presets_report_each_winning_key_once() -> anyhow::Result<()> {
    let Some(path) = std::env::var_os("OPENHOOD_GAME_DIR") else {
        return Ok(());
    };
    let install = GameInstall::discover_with_user_content(&PathBuf::from(path), None)?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let mut all = BTreeMap::<u32, Totals>::new();
    let mut seen = BTreeSet::new();
    for report in preset_audit::presets(&vfs) {
        assert!(seen.insert(report.key), "duplicate report");
        let stats = all.entry(report.key.type_id).or_default();
        stats.indexed += 1;
        stats.read += usize::from(report.read);
        stats.complete += usize::from(report.is_complete());
        stats.with_missing_direct += usize::from(report.missing_direct > 0);
        *stats.versions.entry(report.version).or_default() += 1;
        let mut missing = false;
        let mut unreadable = false;
        let mut unknown = false;
        for issue in report.problems {
            match issue.issue {
                Issue::Missing => {
                    missing = true;
                    *stats.missing_types.entry(issue.key.type_id).or_default() += 1;
                }
                Issue::Unreadable => unreadable = true,
                Issue::Structure(reason) => {
                    unknown = true;
                    *stats.structure_errors.entry(reason).or_default() += 1;
                }
            }
        }
        stats.with_missing += usize::from(missing);
        stats.with_unreadable += usize::from(unreadable);
        stats.with_unknown_structure += usize::from(unknown);
    }
    for (kind, stats) in &all {
        println!("{kind:08X} {stats:?}");
        assert_eq!(stats.indexed, vfs.iter_type(*kind).count());
    }
    assert!(all.get(&types::SIME).is_some_and(|stats| stats.read > 0));
    assert!(all.get(&types::SIMO).is_some_and(|stats| stats.read > 0));
    Ok(())
}
