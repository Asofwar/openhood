use std::fs;

use assert_cmd::cargo::cargo_bin_cmd;
use oh_dbpf::{Package, PackageWriter, Tgi};
use oh_formats::{lot, types};
use predicates::prelude::*;

#[test]
#[ignore = "requires OPENHOOD_SAVED_LOT_PACKAGE with the Aurora Skies P01 save"]
fn imports_furniture_from_the_saved_aurora_skies_lot() -> anyhow::Result<()> {
    let path = std::env::var_os("OPENHOOD_SAVED_LOT_PACKAGE")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| {
            anyhow::anyhow!("set OPENHOOD_SAVED_LOT_PACKAGE to the saved Aurora Skies NHD")
        })?;
    let key = "D063545B:00000000:AE66005049690AF0".parse()?;
    let imported = oh_tools::lot_data::installed::read_lot(&path, key)?;
    assert_eq!(imported.spec.size, [64, 64]);
    assert!(
        imported
            .issues
            .iter()
            .all(|issue| !issue.starts_with("World lot objects:")),
        "{:?}",
        imported.issues
    );
    let count = imported.spec.objects.len();
    println!("Imported {count} root objects from the saved lot");
    assert_eq!(count, 535);
    Ok(())
}

#[test]
fn audits_every_descriptor_without_printing_lot_payloads() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let packages = root.path().join("GameData/Shared/Packages");
    fs::create_dir_all(&packages)?;
    let good = Tgi {
        type_id: types::LDES,
        group: 3,
        instance: 11,
    };
    let bad = Tgi {
        instance: 12,
        ..good
    };
    let unsupported = Tgi {
        instance: 13,
        ..good
    };
    let mut description = 32u16.to_le_bytes().to_vec();
    description.extend([0; 24]);
    let text = "Test name that must stay private";
    description.extend((text.len() as u32).to_le_bytes());
    description.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    description.extend([0; 24]);
    description.extend(20u32.to_le_bytes());
    description.extend(15u32.to_le_bytes());
    description.extend([0; 52]);
    let mut writer = PackageWriter::new();
    writer.add(good, &description, true)?;
    writer.add(bad, &32u16.to_le_bytes(), true)?;
    writer.add(unsupported, &99u16.to_le_bytes(), true)?;
    writer.add(
        lot::companion_key(good, types::LOT_ROOF),
        &4u32.to_le_bytes(),
        false,
    )?;
    writer.add(
        Tgi {
            group: 6,
            ..lot::companion_key(good, types::LOT_LOCATION)
        },
        &5u32.to_le_bytes(),
        false,
    )?;
    fs::write(packages.join("FullBuild0.package"), writer.finish()?)?;
    let mut sibling = PackageWriter::new();
    sibling.add(good, &description, false)?;
    fs::write(packages.join("FullBuild1.package"), sibling.finish()?)?;
    cargo_bin_cmd!("s3inspect")
        .arg("lot-links")
        .arg(root.path())
        .arg("--issues")
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "{good}\t32\tparsed\tmissing\tmissing\tmissing\tmissing"
        )))
        .stdout(predicate::str::contains(format!(
            "{good}	32	parsed	missing	present	missing	missing"
        )))
        .stdout(predicate::str::contains(format!("{bad}	32	malformed")))
        .stdout(predicate::str::contains(format!(
            "{unsupported}	99	unsupported"
        )))
        .stdout(predicate::str::contains(text).not())
        .stderr(predicate::str::contains("truncated LDES common fields"))
        .stderr(predicate::str::contains("unsupported LDES version 99"));
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn reads_the_building_graphs_of_an_installed_residential_lot() -> anyhow::Result<()> {
    let Some(root) = std::env::var_os("OPENHOOD_GAME_DIR") else {
        return Ok(());
    };
    let world = std::path::PathBuf::from(root)
        .join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
    let package = Package::open(&world)?;
    let key: Tgi = "D063545B:00000000:6C11001B1FD9D1B0".parse()?;
    let read = |key| {
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .ok_or_else(|| anyhow::anyhow!("missing {key} in selected world"))?;
        Ok::<_, anyhow::Error>(package.read(entry)?)
    };
    let descriptor = read(key)?;
    let descriptor = lot::parse_description(&descriptor)?;
    assert_eq!(descriptor.class, 0);
    let roof = lot::parse_roof(&read(lot::companion_key(key, types::LOT_ROOF))?)?;
    assert!(!roof.pieces.is_empty());
    let keys = read(lot::companion_key(key, types::LOT_KEYS))?;
    let keys = lot::parse_key_table(&keys)?;
    assert_eq!(keys.keys.len(), 331);
    assert!(keys.keys.contains_key(&roof.material_refs[0]));
    let height_key = Tgi {
        type_id: types::LOT_GRID,
        group: 0x0093_d6d4,
        ..key
    };
    let raw_heights = read(height_key)?;
    let heights = lot::parse_height_grid(&raw_heights)?;
    assert_eq!(heights.size, descriptor.dimensions.map(|size| size + 1));
    assert_eq!(heights.levels, 4);
    let ground = heights
        .level(0)
        .unwrap()
        .fold([f32::MAX, f32::MIN], |[min, max], y| {
            [min.min(y), max.max(y)]
        });
    assert!(ground[0] < ground[1]);
    let render_lot = oh_tools::lot_data::installed::read_lot(&world, key)?.spec;
    assert_eq!(render_lot.size, descriptor.dimensions);
    for z in 0..heights.size[1] {
        for x in 0..heights.size[0] {
            assert_eq!(
                render_lot.terrain.heights[(z * heights.size[0] + x) as usize],
                heights.sample(0, x, z).expect("ground sample"),
            );
        }
    }
    println!(
        "{height_key}: {:?}, {} elevation planes, ground range {ground:?}",
        heights.size, heights.levels
    );
    let placement_keys = read(Tgi {
        group: 0x00f0_b54d,
        ..lot::companion_key(key, types::LOT_KEYS)
    })?;
    let placement_keys = lot::parse_key_table(&placement_keys)?;
    let placements = read(lot::companion_key(key, types::LOT_OBJECTS))?;
    let placements = lot::parse_placements(&placements)?;
    let (first, _) = lot::parse_placement_prefix(placements.records)?;
    assert_eq!(placement_keys.keys[&first.catalog_ref].type_id, types::OBJD);
    assert!(first
        .components
        .iter()
        .all(|component| placements.component_versions.contains_key(component)));
    let mut records = Vec::new();
    placements.read_records(&placement_keys, |record| records.push(record))?;
    assert_eq!(records.len(), 64);
    assert_eq!(records[0].prefix.id, first.id);
    let transform = records[0].transform.as_ref().unwrap();
    assert!((transform.position[1] - placements.origin[1] - 0.75).abs() < 1e-5);
    println!(
        "{key}: {} object records, {} component versions, first OBJD {}",
        placements.record_count,
        placements.component_versions.len(),
        placement_keys.keys[&first.catalog_ref]
    );
    let terrain = read(lot::companion_key(key, types::LOT_TERRAIN_LAYERS))?;
    let terrain = lot::parse_terrain_layers(&terrain)?;
    assert_eq!(terrain.layers.len(), 3);
    for (index, layer) in terrain.layers.iter().enumerate() {
        assert_eq!(keys.keys[&layer.texture_ref].type_id, types::DDS);
        let mask_key = Tgi {
            type_id: types::LOT_TERRAIN_PAINT,
            group: 0x00d4_daa4 + u32::try_from(index)?,
            ..key
        };
        let mask = read(mask_key)?;
        let mask = lot::parse_terrain_mask(&mask)?;
        assert_eq!(mask.size, descriptor.dimensions.map(|size| 4 * size + 1));
        let block_count = mask
            .size
            .into_iter()
            .map(|size| size.div_ceil(4))
            .product::<u32>();
        let counts = (0..block_count as usize)
            .flat_map(|index| mask.block(index).expect("validated mask block"))
            .fold([0, 0, 0], |mut counts, sample| {
                counts[match sample {
                    0 => 0,
                    255 => 2,
                    _ => 1,
                }] += 1;
                counts
            });
        println!(
            "{mask_key}: {:?}, {} explicit blocks, padded sample counts {counts:?}",
            mask.size,
            mask.explicit_blocks()
        );
    }
    let mut shape_types = std::collections::BTreeSet::new();
    for piece in &roof.pieces {
        shape_types.insert(keys.keys[&piece.shape_ref].type_id);
        for ([start, end], dimension) in piece
            .start
            .into_iter()
            .zip(piece.end)
            .map(|(start, end)| [start, end])
            .zip(descriptor.dimensions)
        {
            assert!([start, end]
                .into_iter()
                .all(|value| (0. ..=dimension as f32).contains(&value)));
        }
    }
    println!(
        "{key}: residential {:?}, {} roof pieces",
        descriptor.dimensions,
        roof.pieces.len()
    );
    println!(
        "{key}: roof material type {:08X}, roof shape types {shape_types:X?}",
        keys.keys[&roof.material_refs[0]].type_id
    );
    let wall_keys: Vec<_> = package
        .entries()
        .iter()
        .map(|entry| entry.tgi)
        .filter(|entry| entry.type_id == types::LOT_WALL && entry.instance == key.instance)
        .collect();
    assert_eq!(wall_keys.len(), 5);
    for key in wall_keys {
        let data = read(key)?;
        let walls = lot::parse_walls(&data)?;
        assert_eq!(walls.grid_size, descriptor.dimensions.map(|size| size + 1));
        assert!(walls.vertices.values().all(|point| point
            .position
            .into_iter()
            .zip(descriptor.dimensions)
            .all(|(coordinate, max)| (0. ..=max as f32).contains(&coordinate))));
        println!(
            "{key}: graph {}, {} vertices, {} edges",
            walls.kind,
            walls.vertices.len(),
            walls.edges.len()
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn matches_wall_attributes_and_object_attachments_in_the_viewer_lot() -> anyhow::Result<()> {
    use std::collections::{BTreeMap, BTreeSet};

    let root = std::env::var_os("OPENHOOD_GAME_DIR")
        .ok_or_else(|| anyhow::anyhow!("set OPENHOOD_GAME_DIR to the local game installation"))?;
    let world = std::path::PathBuf::from(&root)
        .join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
    let package = Package::open(&world)?;
    let key: Tgi = "D063545B:00000000:6C11001BA64BDAF0".parse()?;
    let read = |type_id, group| {
        let key = Tgi {
            type_id,
            group,
            instance: key.instance,
        };
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .ok_or_else(|| anyhow::anyhow!("missing {key} in selected world"))?;
        Ok::<_, anyhow::Error>(package.read(entry)?)
    };
    let wall = lot::parse_walls(&read(types::LOT_WALL, 0x002e_7b1a)?)?;
    let ids: BTreeSet<_> = wall.edges.iter().map(|e| e.id).collect();
    let surface = lot::parse_wall_edge_attributes(&read(types::LOT_WALL_ATTRIBUTES, 0x004b_faab)?)?;
    assert_eq!(ids.len(), 91);
    assert!(surface.keys().copied().eq(ids.iter().copied()));
    for group in [0x0082_079a, 0x00dd_33e4] {
        let alternative =
            lot::parse_wall_edge_attributes(&read(types::LOT_WALL_ATTRIBUTES, group)?)?;
        assert_eq!(surface, alternative);
    }
    let compositor = lot::parse_compositor(&read(types::WALL_FLOOR_COMPOSITOR, 0)?)?;
    assert!(surface
        .values()
        .flat_map(|edge| edge.sides)
        .all(|index| { index == u16::MAX || usize::from(index) < compositor.entries.len() }));

    let raw_keys = read(types::LOT_KEYS, 0x00f0_b54d)?;
    let keys = lot::parse_key_table(&raw_keys)?;
    let raw_placements = read(types::LOT_OBJECTS, 0)?;
    let placements = lot::parse_placements(&raw_placements)?;
    let mut ids = BTreeSet::new();
    let mut slots = Vec::new();
    let mut slot_owners = BTreeMap::new();
    let mut plants = BTreeMap::new();
    placements.read_records(&keys, |object| {
        ids.insert(object.prefix.id);
        if let Some(key) = object.slots_ref.and_then(|ordinal| keys.keys.get(&ordinal)) {
            slot_owners.insert(object.prefix.id, *key);
        }
        if let Some(transform) = object.transform {
            if let Some(group) = object.plants {
                assert_eq!(group.object_id_low, object.prefix.id as u32);
                let plant_origin = glam::Vec4::from_array(group.instances[0].columns[3]).truncate();
                assert!(plant_origin.distance(glam::Vec3::from_array(transform.position)) < 0.001);
                plants.insert(group.model, group.instances);
            }
            if let Some(parent) = transform.parent {
                assert_eq!(transform.position, [0.; 3]);
                slots.push(parent);
            }
        }
    })?;
    assert_eq!(ids.len(), 58);
    let hedge: Tgi = "00B552EA:00000000:7883D1198EDB2B93".parse()?;
    let tree: Tgi = "00B552EA:00000000:90AE9AD36AB5D6AB".parse()?;
    assert_eq!(plants[&hedge].len(), 4);
    assert_eq!(plants[&tree].len(), 1);
    let heading = glam::Quat::from_rotation_y(-placements.heading);
    let origin = glam::Vec3::from_array(placements.origin);
    for (instance, expected) in
        plants[&hedge]
            .iter()
            .zip([[16.5, 3.5], [3.0, 14.5], [3.5, 15.5], [5.0, 16.0]])
    {
        let point = heading * (glam::Vec4::from_array(instance.columns[3]).truncate() - origin);
        assert!((point.x - expected[0]).abs() < 0.001);
        assert!((point.z - expected[1]).abs() < 0.001);
    }
    assert_eq!(slots.len(), 7);
    assert!(slots
        .iter()
        .all(|slot| ids.contains(&slot.object_id) && slot.slot_hash != 0));
    let raw_build_keys = read(types::LOT_KEYS, 0)?;
    let build_keys = lot::parse_key_table(&raw_build_keys)?;
    let raw_compositor = read(types::WALL_FLOOR_COMPOSITOR, 0)?;
    let rules = lot::parse_compositor_rules(&raw_compositor, &build_keys)?;
    assert_eq!(rules.len(), 406);
    let presets = lot::parse_compositor_presets(&raw_compositor)?;
    assert_eq!(presets.len(), 59);
    assert!(presets
        .iter()
        .all(
            |preset| build_keys.keys[&preset.external_ordinal].type_id == 0x044a_e110
                && preset
                    .references
                    .iter()
                    .all(|ordinal| build_keys.keys.contains_key(ordinal))
        ));
    assert!(rules
        .values()
        .flat_map(|rule| &rule.parameters)
        .any(|p| p.property == 0xb017_48da && p.encoding == 7 && p.value.len() == 4));
    assert!(compositor
        .entries
        .iter()
        .flat_map(|entry| &entry.rules)
        .all(|id| rules.contains_key(id)));
    let roof = lot::parse_roof(&read(types::LOT_ROOF, 0)?)?;
    assert_eq!(roof.pieces.len(), 1);
    let style_key = build_keys.keys[&roof.pieces[0].shape_ref];
    let pattern_key = build_keys.keys[&roof.material_refs[0]];
    assert_eq!(style_key.type_id, types::ROOF_STYLE);
    assert_eq!(pattern_key.type_id, types::ROOF_PATTERN);
    let install = oh_vfs::GameInstall::discover(std::path::Path::new(&root))?;
    let catalog = oh_vfs::Vfs::new(install.sources().to_vec())?;
    let read_catalog = |key| {
        let entry = catalog
            .get(&key)
            .ok_or_else(|| anyhow::anyhow!("missing {key} in installed catalog"))?;
        catalog.read(&entry)
    };
    for attachment in &slots {
        let key = slot_owners[&attachment.object_id];
        assert_eq!(key.type_id, types::RSLT);
        let bytes = read_catalog(key)?;
        let graph = oh_formats::rcol::parse(&bytes)?;
        let containment = oh_formats::slots::parse_containment(&graph)?;
        let slot = &containment[&attachment.slot_hash];
        assert!(slot.offset.is_none());
        let rig_key = Tgi {
            type_id: types::RIG,
            ..key
        };
        let bytes = read_catalog(rig_key)?;
        let rig = oh_formats::rig::parse(&bytes)?;
        let skeleton = oh_anim::Skeleton::from_rig(&rig)?;
        let pose = skeleton.rest_pose()?;
        let bone = skeleton.slot(slot.bone).expect("containment bone");
        let original = glam::Vec3::from_array(slot.rows.map(|row| row[3]));
        let actual = pose.world()[bone].w_axis.truncate();
        assert!(original.distance(actual) < 1e-4);
        let rows = pose.world()[bone].transpose().to_cols_array_2d();
        for (a, b) in slot.rows.iter().flatten().zip(rows[..3].iter().flatten()) {
            assert!((a - b).abs() < 1e-4);
        }
    }
    let style = oh_formats::objd::parse_roof_style(&read_catalog(style_key)?)?;
    assert_eq!(style.kind, 2);
    assert_eq!(style.flags, 0);
    let [top, underside, sides] =
        oh_formats::objd::parse_roof_pattern(&read_catalog(pattern_key)?)?;
    let spec = oh_tools::lot_data::installed::read_lot(&world, key)?.spec;
    let mut wall_masks = 0;
    for instance in &spec.objects {
        let data = read_catalog(instance.model.0)?;
        let object = oh_formats::objd::parse(&data)?;
        for mask in object.wall_cutouts {
            let Some(texture) = mask.mask else { continue };
            assert!(catalog.get(&texture).is_some());
            wall_masks += 1;
        }
    }
    assert_eq!(wall_masks, 20);
    assert_eq!(underside, sides);
    let proxy = read_catalog(top.ok_or_else(|| anyhow::anyhow!("missing roof top proxy"))?)?;
    let material = oh_formats::objd::parse_vpxy_references(&proxy)?
        .into_iter()
        .find(|link| link.key.type_id == types::MATD)
        .ok_or_else(|| anyhow::anyhow!("missing roof top material link"))?;
    let bytes = read_catalog(material.key)?;
    let textures = oh_formats::rcol::parse(&bytes)?.material_textures()?;
    let diffuse = textures
        .iter()
        .find(|binding| binding.parameter == oh_formats::rcol::DIFFUSE_MAP)
        .ok_or_else(|| anyhow::anyhow!("missing roof top diffuse"))?;
    assert!(catalog.get(&diffuse.texture).is_some());
    println!(
        "{key}: roof style {style_key}, pattern {pattern_key}, diffuse {}",
        diffuse.texture
    );
    println!(
        "{key}: {} matched wall edges, {} slot attachments",
        surface.len(),
        slots.len()
    );
    Ok(())
}
