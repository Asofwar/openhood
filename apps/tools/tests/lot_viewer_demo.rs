mod support;

use oh_dbpf::{Package, PackageWriter, Tgi};
use oh_render::preview::{
    wgpu, CameraView, CascadeSettings, PreviewRenderer, RenderTarget, SceneBatches, SceneLight,
    SceneRenderer,
};
use oh_tools::{
    lot_data::{
        demo, installed,
        objects::{LotObjects, ObjectStatus},
        structures::{prepare_structures, BuildingView, RoofVisibility, StructureKind},
        viewer::{open_lot, LotFrameOptions, LotFrameStatus},
    },
    viewer_data::TextureOptions,
};
use oh_vfs::Vfs;
use oh_world::lot::LotScene;

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with an installed base world"]
fn installed_monotone_presets_use_binary_materials() -> anyhow::Result<()> {
    use anyhow::Context;
    use oh_formats::{lot, objd, types};

    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
    let world = std::path::PathBuf::from(root)
        .join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
    let description = "D063545B:00000000:6C11001BA64BDAF0".parse()?;
    let lot = installed::read_lot(&world, description)?;
    assert!(
        lot.issues
            .iter()
            .all(|issue| !issue.contains("inline model preset")),
        "{:?}",
        lot.issues
    );
    let package = Package::open(&world)?;
    let resource = |key| {
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .with_context(|| format!("missing resource {key}"))?;
        Ok::<_, anyhow::Error>(package.read(entry)?)
    };
    let decode =
        |preset: &lot::CompositorPreset<'_>, keys: &lot::KeyTable<'_>| -> anyhow::Result<_> {
            assert_eq!(preset.version, 2);
            let references = preset
                .references
                .iter()
                .map(|ordinal| keys.keys.get(ordinal).copied().context("preset reference"))
                .collect::<anyhow::Result<Vec<_>>>()?;
            objd::parse_inline_material(preset.material, &references)
                .with_context(|| format!("inline preset {}", preset.external_ordinal))
        };

    let key_table = lot::companion_key(description, types::LOT_KEYS);
    let object_keys = resource(Tgi {
        group: 0x00f0_b54d,
        ..key_table
    })?;
    let object_keys = lot::parse_key_table(&object_keys)?;
    let objects = resource(lot::companion_key(description, types::LOT_OBJECTS))?;
    let mut object_presets = Vec::new();
    lot::parse_placements(&objects)?.read_records(&object_keys, |placement| {
        if let Some(preset) = placement.model_preset {
            object_presets.push(decode(&preset, &object_keys));
        }
    })?;
    let object_presets = object_presets
        .into_iter()
        .collect::<anyhow::Result<Vec<_>>>()?;
    assert_eq!(object_presets.len(), 50);
    assert_eq!(
        object_presets
            .iter()
            .map(|material| material.textures.len())
            .sum::<usize>(),
        590
    );

    let keys = resource(key_table)?;
    let keys = lot::parse_key_table(&keys)?;
    let compositor = resource(lot::companion_key(
        description,
        types::WALL_FLOOR_COMPOSITOR,
    ))?;
    let finishes = lot::parse_compositor_presets(&compositor)?
        .iter()
        .map(|preset| decode(preset, &keys))
        .collect::<anyhow::Result<Vec<_>>>()?;
    assert_eq!(finishes.len(), 59);
    assert_eq!(
        finishes
            .iter()
            .map(|material| material.textures.len())
            .sum::<usize>(),
        827
    );
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_USER_DIR and a local wgpu adapter"]
fn renders_installed_lot_ground_and_catalog_objects() -> anyhow::Result<()> {
    // The draw distance comes from Options.ini, and without it there is no fog.
    anyhow::ensure!(
        std::env::var_os("OPENHOOD_USER_DIR").is_some(),
        "set OPENHOOD_USER_DIR to a user folder with Options.ini"
    );
    let root = std::env::var_os("OPENHOOD_GAME_DIR")
        .ok_or_else(|| anyhow::anyhow!("set OPENHOOD_GAME_DIR to the local game installation"))?;
    let world = std::path::PathBuf::from(root)
        .join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
    let larger = installed::read_lot(&world, "D063545B:00000000:6C11001B1FD9D1B0".parse()?)?.spec;
    for (id, height, count) in [(1, 0.75, 168), (2, 3.75, 0)] {
        assert!(larger
            .levels
            .iter()
            .any(|level| level.id == id && level.elevation == height));
        assert_eq!(
            larger
                .floors
                .iter()
                .filter(|floor| floor.level == id)
                .count(),
            count
        );
    }
    let imposter: Tgi = "01661233:00B0C507:6C11001BA64BDAF0".parse()?;
    let override_dir = tempfile::tempdir()?;
    let override_path = override_dir.path().join("other-world.package");
    let mut overrides = PackageWriter::new();
    for key in [
        imposter,
        Tgi {
            type_id: oh_formats::types::DDS,
            ..imposter
        },
    ] {
        overrides.add(key, b"unrelated world data", false)?;
    }
    std::fs::write(&override_path, overrides.finish()?)?;
    let preset = format!(
        "world:{}#D063545B:00000000:6C11001BA64BDAF0",
        world.display()
    );
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let check = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 128,
            ..Default::default()
        },
    )?;
    let target = RenderTarget::new(&device, [256, 192]);
    {
        let coast = format!(
            "world:{}#D063545B:00000000:6C11001E9341C330",
            world.display()
        );
        let mut lot = open_lot(
            &coast,
            &[],
            0,
            128 * 1024 * 1024,
            (&device, &queue),
            &preview,
        )?;
        lot.configure_clear_noon_lighting()?;
        // Both eyes clear the terrain and straddle the lot-local sea level, -4.6565285 m.
        let mut camera = lot.start;
        camera.eye = [0.1, -4.25, 39.9].into();
        let above = camera
            .view(target.size)?
            .terrain_fog()
            .expect("clear-noon fog above the residential coast");
        camera.eye.y = -5.0;
        assert_eq!(camera.view(target.size)?.terrain_fog(), Some(above));
    }
    {
        // The authored composite chains fit this budget alongside local paint.
        // The six 1024² close-terrain chains do not.
        let mut low_budget = open_lot(
            &preset,
            std::slice::from_ref(&override_path),
            0,
            32 * 1024 * 1024,
            (&device, &queue),
            &preview,
        )?;
        assert!(low_budget.uses_live_world_terrain_paint());
        assert!(low_budget.has_world_terrain_light_maps());
        assert!(low_budget.has_world_terrain_normal_maps());
        let camera = low_budget.start.view(target.size)?;
        let (status, _) = low_budget.draw(
            (&device, &queue),
            &preview,
            &renderer,
            &target,
            &camera,
            &LotFrameOptions {
                view: BuildingView::Exterior,
                roofs: RoofVisibility::ExteriorOnly,
                light: SceneLight {
                    shadows: false,
                    ..SceneLight::default()
                },
            },
        )?;
        assert!(status
            .issues
            .iter()
            .any(|issue| issue.starts_with("Close world ground camera sampling:")));
        assert!(status
            .issues
            .iter()
            .all(|issue| !issue.starts_with("World ground camera sampling:")));
        assert_eq!(status.world_terrain_near_chunks, None);
        assert!(!status.used_world_terrain_shadow);
    }
    let mut lot = open_lot(
        &preset,
        &[override_path],
        0,
        128 * 1024 * 1024,
        (&device, &queue),
        &preview,
    )?;
    assert!(lot.uses_live_terrain_paint());
    assert!(lot.uses_live_world_terrain_paint());
    assert!(lot.has_world_terrain_light_maps());
    assert!(lot.has_world_terrain_normal_maps());
    assert_eq!(lot.world_terrain_mesh_chunks(), 2);
    assert_eq!(lot.neighborhood_lod_count(), 34);
    let noon_direction = lot.configure_clear_noon_lighting()?;
    let [x, y, z] = noon_direction;
    assert!((x + 0.110_684).abs() < 1e-5, "noon light X: {x}");
    assert!((y - 0.946_189).abs() < 1e-5, "noon light Y: {y}");
    assert!((z - 0.304_099).abs() < 1e-5, "noon light Z: {z}");
    let spec = lot.simulation_lot().unwrap();
    assert_eq!(spec.size, [20, 30]);
    assert_eq!(
        spec.rooms
            .iter()
            .map(|room| (room.id, room.level))
            .collect::<Vec<_>>(),
        [(1, 0), (2, 0), (3, 0)]
    );
    assert_eq!(spec.rooms[0].bounds.min, [10, 9]);
    assert_eq!(spec.rooms[0].bounds.max, [16, 15]);
    assert_eq!(spec.rooms[1].bounds.min, [13, 4]);
    assert_eq!(spec.rooms[1].bounds.max, [16, 9]);
    for (object, room) in [(15, 2), (37, 1)] {
        let mirror = spec
            .objects
            .iter()
            .find(|placement| placement.id == object)
            .unwrap();
        assert_eq!((mirror.level, mirror.room), (0, Some(room)));
    }
    // 61 saved objects, three of them in slots with an adjustment, and the borders of the flower beds: 18 segments and 18 posts.
    assert_eq!(spec.objects.len(), 97);
    let ground = spec.floors.iter().filter(|floor| floor.level == 0).count();
    assert_eq!(ground, 177);
    let upper: std::collections::BTreeSet<_> = spec
        .floors
        .iter()
        .filter(|floor| floor.level != 0)
        .map(|floor| (floor.level, floor.bounds.min, floor.bounds.max))
        .collect();
    let expected_upper = (4..16)
        .flat_map(|x| (4..15).map(move |z| (1, [x, z], [x + 1, z + 1])))
        .collect();
    assert_eq!(upper, expected_upper);
    assert_eq!(spec.walls.len(), 67);
    let actual_building = lot.structures().expect("installed building");
    let mut visible = Vec::new();
    for (eye_x, should_draw) in [(8., false), (10., true)] {
        actual_building.visible_parts(
            [eye_x, 2., 4.5],
            BuildingView::Cutaway(0),
            RoofVisibility::ExteriorOnly,
            &mut visible,
        )?;
        assert_eq!(
            visible.iter().any(|&index| {
                let part = &actual_building.parts()[index];
                part.kind == StructureKind::Wall && part.id == 0 && !part.lowered()
            }),
            should_draw,
            "cutaway of the west-facing wall at eye X={eye_x}"
        );
    }
    let cut_walls = spec
        .walls
        .iter()
        .filter(|wall| !wall.openings.is_empty())
        .count();
    println!("{cut_walls} walls with catalog mask geometry");
    assert_eq!(cut_walls, 10);
    assert_eq!(spec.roofs.len(), 1);
    const SLOPE_INDICES: u32 = 624 * 6;
    const TRIM_INDICES: u32 = 100 * 6;
    let (roof_indices, roof_part) = actual_building
        .parts()
        .iter()
        .enumerate()
        .find(|(index, part)| {
            part.kind == StructureKind::Roof
                && actual_building.mesh().parts[*index].len()
                    == (2 * SLOPE_INDICES + TRIM_INDICES) as usize
        })
        .map(|(index, part)| (actual_building.mesh().parts[index].clone(), part))
        .expect("624 cells on each roof surface and 100 perimeter strips");
    assert_eq!(roof_part.material, spec.roofs[0].material);
    let mesh = actual_building.mesh();
    let trim_start = roof_indices.start + SLOPE_INDICES;
    let underside_start = trim_start + TRIM_INDICES;
    let slopes = &mesh.triangles[roof_indices.start as usize..trim_start as usize];
    for (cell, corners) in slopes.as_chunks::<6>().0.iter().enumerate() {
        let (column, row) = (cell % 26, cell / 26);
        let (start_x, start_z) = (3.5 + column as f32 * 0.5, 3.5 + row as f32 * 0.5);
        let [base_u, base_v] = if matches!(column, 12 | 13) {
            [204.5, 0.5]
        } else {
            [0.5, 306.5]
        };
        let mut corners_seen = [0; 4];
        for &index in corners {
            let vertex = &mesh.vertices[index as usize];
            let [x, y, z] = vertex.position;
            let (dx, dz) = ((x - start_x) * 2., (z - start_z) * 2.);
            assert!([0., 1.].contains(&dx) && [0., 1.].contains(&dz));
            corners_seen[dx as usize + 2 * dz as usize] += 1;
            let (u, v) = if column < 13 {
                (dz, 1. - dx)
            } else {
                (1. - dz, dx)
            };
            assert_eq!(
                vertex.uv,
                [(base_u + 100. * u) / 512., (base_v + 100. * v) / 512.]
            );
            assert!((y - (5.15329 - (x - 10.).abs() * 0.3443276)).abs() < 0.0001);
            assert!(vertex.normal[1] > 0.);
        }
        let diagonal = if (column + row) % 2 == 0 {
            [2, 1, 1, 2]
        } else {
            [1, 2, 2, 1]
        };
        assert_eq!(corners_seen, diagonal);
    }
    let strips = trim_start..underside_start;
    for (strip, quad) in strips.step_by(6).enumerate() {
        let p =
            (0..6).map(|offset| &mesh.vertices[mesh.triangles[quad as usize + offset] as usize]);
        let vertices: Vec<_> = p.collect();
        let [x, top, z] = vertices[0].position;
        assert!(
            x == 3.5 || x == 16.5 || z == 3.5 || z == 15.5,
            "roof strip {strip} outside the perimeter"
        );
        assert_eq!(vertices[1].position, [x, top - 0.25, z]);
        assert_eq!(vertices[0].uv, [408.5 / 512., 408.5 / 512.]);
        assert_eq!(vertices[1].uv, [408.5 / 512., 508.5 / 512.]);
        assert_eq!(vertices[2].uv, [508.5 / 512., 508.5 / 512.]);
        assert_eq!(vertices[5].uv, [508.5 / 512., 408.5 / 512.]);
    }
    let underside = &mesh.triangles[underside_start as usize..roof_indices.end as usize];
    assert_eq!(underside.len(), 1248 * 3);
    let lo = 0.5 / 512.;
    let hi = 508.5 / 512.;
    let uv_corners = [[lo, lo], [hi, lo], [lo, hi], [hi, hi]];
    for (cell, corners) in underside.as_chunks::<6>().0.iter().enumerate() {
        let (x, z) = (cell % 26, cell / 26);
        let (start_x, start_z) = (3.5 + x as f32 * 0.5, 3.5 + z as f32 * 0.5);
        let (point_order, uv_order) = if (x + z) % 2 == 0 {
            ([1, 3, 0, 3, 2, 0], [0, 1, 2, 1, 3, 2])
        } else {
            ([0, 1, 2, 1, 3, 2], [0, 3, 2, 0, 1, 3])
        };
        for ((&index, point), uv) in corners.iter().zip(point_order).zip(uv_order) {
            let vertex = &mesh.vertices[index as usize];
            let x = start_x + (point % 2) as f32 * 0.5;
            let z = start_z + (point / 2) as f32 * 0.5;
            assert_eq!([vertex.position[0], vertex.position[2]], [x, z]);
            assert!((vertex.position[1] - (4.90329 - (x - 10.).abs() * 0.3443276)).abs() < 0.0001);
            assert!(vertex.normal[1] < 0.);
            assert_eq!(vertex.uv, uv_corners[uv]);
        }
    }
    let tree_key: Tgi = "319E4F1D:00000000:000000000000046B".parse()?;
    let tree = spec
        .objects
        .iter()
        .find(|object| object.model.0 == tree_key)
        .expect("installed Monotone tree");
    assert_eq!(tree.scale, 1.069_011_1);
    let structures = prepare_structures(&spec)?.unwrap();
    let roof_part = structures
        .parts()
        .iter()
        .position(|part| part.kind == StructureKind::Roof)
        .unwrap();
    let roof_mesh = structures.mesh();
    let indices = roof_mesh.parts[roof_part].clone();
    assert_eq!(indices.len(), 12);
    let world = Package::open(&world)?;
    let room_indices: Vec<_> = world
        .entries()
        .iter()
        .filter(|entry| {
            entry.tgi.type_id == oh_formats::types::ROOM_INDEX
                && entry.tgi.group == oh_formats::lot::room_grid::INDEX_GROUP
        })
        .collect();
    assert_eq!(room_indices.len(), 92);
    for entry in room_indices {
        oh_formats::lot::room_grid::parse_index(&world.read(entry)?)?;
    }
    // The gables are walls with finishes of their own, not cut out of the distance model.
    assert!(!spec.materials.iter().any(|material| {
        material.texture.is_some_and(|texture| {
            texture.0.type_id == oh_formats::types::DDS
                && texture.0.group == imposter.group
                && texture.0.instance == imposter.instance
        })
    }));
    let find = |key: Tgi| world.entries().iter().find(|entry| entry.tgi == key);
    let bytes = world.read(find(imposter).expect("installed lot distance model"))?;
    let model = oh_formats::rcol::parse(&bytes)?;
    let lod = model.lods()?.into_iter().next().unwrap();
    let reference = model.decode_lod(&lod, |key| {
        find(key).and_then(|entry| world.read(entry).ok())
    })?;
    for index in indices {
        let p = roof_mesh.vertices[roof_mesh.triangles[index as usize] as usize].position;
        assert!(
            reference
                .positions
                .iter()
                .any(|q| p.iter().zip(q).all(|(a, b)| (a - b).abs() < 0.001)),
            "unmatched roof position {p:?}"
        );
    }
    assert_eq!(spec.terrain.layers.len(), 4);
    assert!(spec
        .terrain
        .layers
        .iter()
        .all(|layer| layer.coverage_size == Some([81, 121])));
    let camera = lot.start.view(target.size)?;
    println!("clear-noon terrain fog: {:?}", camera.terrain_fog());
    assert_eq!(
        camera.gamma_curve().map(|curve| curve.channels()),
        Some([0.4; 3])
    );
    let sky = camera.sky_gradient().expect("installed clear-noon sky");
    let descriptor = world.read(
        find("D063545B:00000000:6C11001BA64BDAF0".parse()?).expect("installed Monotone descriptor"),
    )?;
    let descriptor = oh_formats::lot::parse_description(&descriptor)?;
    assert_eq!(
        sky.world_dome(),
        Some((descriptor.origin, descriptor.heading))
    );
    assert_eq!(
        sky.colors(),
        [
            [100, 120, 185],
            [100, 120, 185],
            [70, 75, 180],
            [90, 95, 235]
        ]
        .map(|rgb| rgb.map(|channel| channel as f32 / 255.))
    );
    let [sky_x, sky_y, sky_z] = sky.toward_sun();
    assert!((sky_y - 0.939_692_6).abs() < 1e-5);
    assert!((sky_z * x - sky_x * z).abs() < 1e-5);
    let options = LotFrameOptions {
        view: BuildingView::Exterior,
        roofs: RoofVisibility::ExteriorOnly,
        light: SceneLight {
            toward_light: noon_direction,
            ..SceneLight::default()
        },
    };
    // Debug builds take about 66 s to settle against 5 s in release, almost all of it object
    // and resource decoding; the exterior probe is captured right after the last load. Fail
    // on a stall instead of total time: the longest measured gap between changes is 6 s.
    let stall_window = std::time::Duration::from_secs(20);
    let mut progress = None;
    let mut last_progress = std::time::Instant::now();
    let status = loop {
        let (status, _) = lot.draw(
            (&device, &queue),
            &preview,
            &renderer,
            &target,
            &camera,
            &options,
        )?;
        if status.pending_resources == 0 && status.loading == 0 && status.used_exterior_probe {
            break status;
        }
        let current = (
            status.pending_resources,
            status.loading,
            status.used_exterior_probe,
        );
        if progress != Some(current) {
            progress = Some(current);
            last_progress = std::time::Instant::now();
        }
        assert!(
            last_progress.elapsed() < stall_window,
            "lot loading stalled at {current:?}: {:?}",
            status.issues
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    assert!(lot.has_captured_exterior_diffuse(), "{:?}", status.issues);
    assert!(lot.has_capture_sky(), "{:?}", status.issues);
    assert!(status.world_terrain_near_chunks.is_some());
    assert!(status.world_terrain_mesh_draws > 0, "{:?}", status.issues);
    let texture_issues = status
        .issues
        .iter()
        .filter(|issue| issue.starts_with("Image "))
        .count();
    println!(
        "catalog draw: {}/{} placements, {texture_issues} image issues, {} hidden",
        status.drawn, status.placed, status.hidden,
    );
    for issue in status
        .issues
        .iter()
        .filter(|issue| issue.starts_with("Object "))
    {
        println!("{issue}");
    }
    assert_eq!(status.drawn, 97, "{:?}", status.issues);
    assert!(
        !status
            .issues
            .iter()
            .any(|issue| issue.contains("SpeedTree model")),
        "{:?}",
        status.issues
    );
    println!("{} objects with authored diffuse", status.authored_diffuse);
    assert_eq!(status.authored_diffuse, 50, "{:?}", status.issues);
    assert_eq!(texture_issues, 0, "{:?}", status.issues);
    assert!(status.next_animation_frame.is_some());
    assert!(
        status.issues.iter().any(|issue| {
            issue.contains("finish programs identified for 178 wall sides and 309 floor cells")
        }),
        "{:?}",
        status.issues
    );
    assert!(
        status.issues.iter().all(|issue| {
            !issue.contains("gable walls")
                && !issue.contains("upper wall edges")
                && !issue.contains("Skipped 24 wall edges")
        }),
        "{:?}",
        status.issues
    );
    assert!(
        status
            .issues
            .iter()
            .all(|issue| !issue.starts_with("Surface material ")),
        "{:?}",
        status.issues
    );
    assert!(
        status.issues.iter().all(|issue| {
            !issue.starts_with("Close world ground material: ")
                && !issue.starts_with("World ground material: ")
                && !issue.starts_with("World ground camera sampling: ")
                && !issue.starts_with("Close world ground camera sampling: ")
                && !issue.starts_with("World terrain LOD transition: ")
                && !issue.starts_with("World camera profile: ")
                && !issue.starts_with("World terrain light maps: ")
                && !issue.starts_with("World lot rooms: ")
                && !issue.starts_with("Local lot paint: ")
                && !issue.starts_with("Local paint camera sampling: ")
                && !issue.starts_with("DefaultSpecProbe: ")
                && !issue.starts_with("CASDiffuseProbe: ")
                && !issue.starts_with("Clear-noon exterior diffuse probe: ")
                && !issue.starts_with("Clear-noon sky: ")
                && !issue.starts_with("Clear-noon capture sky: ")
                && !issue.starts_with("Exterior probe filter: ")
                && !issue.starts_with("Exterior reflection probe: ")
                && !issue.contains("FlatMirror reflection probe is unavailable")
        }),
        "{:?}",
        status.issues
    );
    assert!(
        status
            .issues
            .iter()
            .all(|issue| !issue.starts_with("Terrain material ")),
        "{:?}",
        status.issues
    );
    let pixels = support::read_texture(&device, &queue, target.color.texture())?;
    let (pixels, remainder) = pixels.as_chunks::<4>();
    assert!(remainder.is_empty());
    let background = &pixels[0];
    assert!(pixels.iter().filter(|pixel| *pixel != background).count() > 500);
    let [x, _, z] = camera.eye();
    let high_camera = CameraView::look_at(
        [x, 575., z],
        camera.target(),
        target.size[0] as f32 / target.size[1] as f32,
        [0.08, 2_000.],
    )?;
    let (high, _) = lot.draw(
        (&device, &queue),
        &preview,
        &renderer,
        &target,
        &high_camera,
        &options,
    )?;
    assert_eq!(high.world_terrain_near_chunks, Some(0));
    assert!(high.used_world_terrain_shadow);

    // Look straight down outside the residential boundary. The lot-local mesh
    // and its catalog objects cannot cover this pixel.
    let outside = CameraView::look_at(
        [-8., 20., 15.],
        [-8., 0., 15.],
        target.size[0] as f32 / target.size[1] as f32,
        [0.08, 100.],
    )?;
    let outside_options = LotFrameOptions {
        light: SceneLight {
            shadows: false,
            ..options.light
        },
        ..options
    };
    renderer.draw(
        (&device, &queue),
        &preview,
        &target,
        &outside,
        &SceneBatches::default(),
        outside_options.light,
    )?;
    let empty = support::read_texture(&device, &queue, target.color.texture())?;
    let (outside_status, _) = lot.draw(
        (&device, &queue),
        &preview,
        &renderer,
        &target,
        &outside,
        &outside_options,
    )?;
    let covered = support::read_texture(&device, &queue, target.color.texture())?;
    let center = (target.size[0] * (target.size[1] / 2) + target.size[0] / 2) as usize;
    assert!(
        outside_status.world_terrain_mesh_draws > 0,
        "{:?}",
        outside_status.issues
    );
    assert_ne!(covered[center], empty[center]);

    // This point projects inside the authored opening for the nearby LDES
    // 6C11001BA64BDBA0. The associated distance model fills that opening.
    let neighbor = CameraView::look_at(
        [41., 35., 15.],
        [41., 0., 15.],
        target.size[0] as f32 / target.size[1] as f32,
        [0.08, 100.],
    )?;
    let (neighbor_status, _) = lot.draw(
        (&device, &queue),
        &preview,
        &renderer,
        &target,
        &neighbor,
        &outside_options,
    )?;
    let neighbor_pixels = support::read_texture(&device, &queue, target.color.texture())?;
    assert!(
        neighbor_status.neighborhood_lod_draws > 0,
        "{:?}",
        neighbor_status.issues
    );
    assert_ne!(neighbor_pixels[center], empty[center]);
    assert!(pollster::block_on(check.pop()).is_none());
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and a local wgpu adapter"]
fn draws_full_installed_world_at_the_default_context_budget() -> anyhow::Result<()> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR")
        .ok_or_else(|| anyhow::anyhow!("set OPENHOOD_GAME_DIR to the local game installation"))?;
    let world = std::path::PathBuf::from(root)
        .join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
    let key: Tgi = "D063545B:00000000:6C11001BA64BDAF0".parse()?;
    let preset = format!("world:{}#{key}", world.display());
    let package = Package::open(&world)?;
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == key)
        .ok_or_else(|| anyhow::anyhow!("missing Monotone LDES {key}"))?;
    let description = package.read(entry)?;
    let description = oh_formats::lot::parse_description(&description)?;

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 64,
            ..Default::default()
        },
    )?;
    let target = RenderTarget::new(&device, [97, 73]);
    let mut lot = open_lot(
        &preset,
        &[],
        0,
        256 * 1024 * 1024,
        (&device, &queue),
        &preview,
    )?;
    assert_eq!(lot.world_terrain_mesh_chunks(), 64);
    assert_eq!(lot.neighborhood_lod_count(), 91);

    let options = LotFrameOptions {
        view: BuildingView::Exterior,
        roofs: RoofVisibility::ExteriorOnly,
        light: SceneLight {
            shadows: false,
            ..SceneLight::default()
        },
    };
    // Both points are beyond the previous X=1280 coverage. The second point
    // lies on the authored opaque roof of lot 6C11001BCDB063E0.
    let (sin, cos) = description.heading.sin_cos();
    let center = (target.size[0] * (target.size[1] / 2) + target.size[0] / 2) as usize;
    for (world_x, world_z, on_neighbor) in [(1400., 1100., false), (1396.5, 1023.167, true)] {
        let dx = world_x - description.origin[0];
        let dz = world_z - description.origin[2];
        let [x, z] = [dx * cos - dz * sin, dx * sin + dz * cos];
        let camera = CameraView::look_at(
            [x, 100., z],
            [x, 0., z],
            target.size[0] as f32 / target.size[1] as f32,
            [0.1, 200.],
        )?;
        renderer.draw(
            (&device, &queue),
            &preview,
            &target,
            &camera,
            &SceneBatches::default(),
            options.light,
        )?;
        let empty = support::read_texture(&device, &queue, target.color.texture())?;
        let (status, _) = lot.draw(
            (&device, &queue),
            &preview,
            &renderer,
            &target,
            &camera,
            &options,
        )?;
        let actual = support::read_texture(&device, &queue, target.color.texture())?;
        assert!(
            status.distant_world_terrain_mesh_draws > 0,
            "{:?}",
            status.issues
        );
        if on_neighbor {
            assert!(status.neighborhood_lod_draws > 0, "{:?}", status.issues);
        }
        assert_ne!(
            actual[center], empty[center],
            "world point {world_x}, {world_z}"
        );
    }

    assert!(lot.has_sea_surface(), "missing authored ocean surface");
    let water_options = LotFrameOptions {
        view: BuildingView::Cutaway(1),
        ..options
    };
    let dx = 100. - description.origin[0];
    let dz = 100. - description.origin[2];
    let [x, z] = [dx * cos - dz * sin, dx * sin + dz * cos];
    // As in the running game, which does not turn on the light of the lot tools.
    let mut look = |from: f32, toward: f32| -> anyhow::Result<LotFrameStatus> {
        let view = CameraView::look_at(
            [x, from, z],
            [x, toward, z],
            target.size[0] as f32 / target.size[1] as f32,
            [0.1, 100.],
        )?;
        let gpu = (&device, &queue);
        Ok(lot
            .draw(gpu, &preview, &renderer, &target, &view, &water_options)?
            .0)
    };
    let above = look(30., -50.)?;
    assert!(above.sea_surface_drawn, "{:?}", above.issues);
    let below = look(-50., 30.)?;
    assert!(!below.sea_surface_drawn, "the sea hides what is below it");
    lot.configure_clear_noon_lighting()?;

    // The narrow top view excludes the sparse tile at world origin [768, 1024].
    // The fitted light volume includes it and other meshes outside the color view.
    let shadow_view = CameraView::look_at_with_horizontal_fov(
        [-8., 575., 15.],
        [-8., 0., 15.],
        target.size[0] as f32 / target.size[1] as f32,
        [0.08, 2000.],
        8_f32.to_radians(),
    )?;
    let shadow_options = LotFrameOptions {
        light: SceneLight {
            toward_light: [0.45, 0.82, 0.55],
            shadows: true,
            ..water_options.light
        },
        ..water_options
    };
    let (shadow, _) = lot.draw(
        (&device, &queue),
        &preview,
        &renderer,
        &target,
        &shadow_view,
        &shadow_options,
    )?;
    assert!(shadow.used_world_terrain_shadow, "{:?}", shadow.issues);
    eprintln!(
        "world terrain meshes: {} shadow, {} color",
        shadow.world_terrain_shadow_casters, shadow.world_terrain_mesh_draws
    );
    assert!(
        shadow.world_terrain_shadow_casters > shadow.world_terrain_mesh_draws,
        "expected offscreen casters, got {} shadow and {} color terrain meshes",
        shadow.world_terrain_shadow_casters,
        shadow.world_terrain_mesh_draws
    );
    assert!(pollster::block_on(validation.pop()).is_none());
    Ok(())
}

#[test]
fn courtyard_loads_original_models_without_game_packages() -> anyhow::Result<()> {
    let mut scene = LotScene::default();
    scene.replace(demo::courtyard())?;
    let lot = scene.snapshot().unwrap();
    assert_eq!(lot.levels.len(), 2);
    assert!(lot.walls.iter().any(|wall| !wall.openings.is_empty()));
    assert!(!lot.roofs.is_empty());
    let directory = tempfile::tempdir()?;
    let vfs = Vfs::with_cache(vec![], &directory.path().join("empty.idx"))?;
    let assets = demo::open_assets(
        vfs,
        1,
        64 * 1024,
        0,
        TextureOptions {
            bc: false,
            max_dimension: 64,
        },
    )?;
    let mut objects = LotObjects::new(&lot, 40.)?;
    let camera = CameraView::look_at([12., 30., 35.], [12., 0., 10.], 1., [0.1, 100.])?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let frame = objects.update(&assets, &camera);
        if !frame
            .objects
            .values()
            .any(|status| *status == ObjectStatus::Loading)
        {
            assert!(frame.groups.len() >= 3);
            assert!(frame.groups.iter().any(|group| group.instances.len() >= 4));
            assert_eq!(
                frame
                    .objects
                    .values()
                    .filter(|status| matches!(status, ObjectStatus::Missing(_)))
                    .count(),
                1
            );
            assert!(frame.missing_textures.is_empty());
            return Ok(());
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn renders_the_same_demo_through_the_combined_lot_viewer_path() -> anyhow::Result<()> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let check = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(
        &device,
        &preview,
        CascadeSettings {
            resolution: 128,
            ..Default::default()
        },
    )?;
    let target = RenderTarget::new(&device, [256, 192]);
    let mut lot = open_lot(
        demo::PRESET,
        &[],
        0,
        8 * 1024 * 1024,
        (&device, &queue),
        &preview,
    )?;
    assert!(lot.clear_noon_direction().is_err());
    assert!(!lot.uses_live_terrain_paint());
    assert!(!lot.uses_live_world_terrain_paint());
    let camera = lot.start.view(target.size)?;
    let mut options = LotFrameOptions {
        view: BuildingView::Exterior,
        roofs: RoofVisibility::ExteriorOnly,
        light: SceneLight::default(),
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let (status, _) = lot.draw(
            (&device, &queue),
            &preview,
            &renderer,
            &target,
            &camera,
            &options,
        )?;
        if status.pending_resources == 0 && status.loading == 0 {
            assert_eq!(
                (status.drawn, status.placed, status.expected_omissions),
                (15, 16, 1)
            );
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let exterior = support::read_texture(&device, &queue, target.color.texture())?;
    options.view = BuildingView::Cutaway(1);
    let (status, _) = lot.draw(
        (&device, &queue),
        &preview,
        &renderer,
        &target,
        &camera,
        &options,
    )?;
    assert_eq!(status.drawn, 13);
    let cutaway = support::read_texture(&device, &queue, target.color.texture())?;
    assert!(
        exterior
            .iter()
            .zip(&cutaway)
            .filter(|(a, b)| a != b)
            .count()
            > 500
    );
    lot.set_individual_object_draws(true);
    let (individual, _) = lot.draw(
        (&device, &queue),
        &preview,
        &renderer,
        &target,
        &camera,
        &options,
    )?;
    assert_eq!(individual.drawn, status.drawn);
    assert!(individual.object_draw_calls > status.object_draw_calls);
    assert_eq!(
        cutaway,
        support::read_texture(&device, &queue, target.color.texture())?
    );
    assert!(pollster::block_on(check.pop()).is_none());
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and a local wgpu adapter"]
fn minified_monotone_carpet_does_not_alias() -> anyhow::Result<()> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR")
        .ok_or_else(|| anyhow::anyhow!("set OPENHOOD_GAME_DIR to the local game installation"))?;
    let world = std::path::PathBuf::from(root)
        .join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
    let preset = format!(
        "world:{}#D063545B:00000000:6C11001BA64BDAF0",
        world.display()
    );
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    let target = RenderTarget::new(&device, [1024, 768]);
    let mut lot = open_lot(
        &preset,
        &[],
        0,
        256 * 1024 * 1024,
        (&device, &queue),
        &preview,
    )?;
    let noon = lot.configure_clear_noon_lighting()?;
    let mut camera = lot.start;
    camera.aim_at([6., 15.3, -8.4].into(), [9., 0., 8.].into());
    let view = camera.view(target.size)?;
    let options = LotFrameOptions {
        view: BuildingView::Cutaway(0),
        roofs: RoofVisibility::Hidden,
        light: SceneLight {
            toward_light: noon,
            ..SceneLight::default()
        },
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        let (status, _) = lot.draw(
            (&device, &queue),
            &preview,
            &renderer,
            &target,
            &view,
            &options,
        )?;
        if status.pending_resources == 0 && status.loading == 0 {
            break;
        }
        anyhow::ensure!(
            std::time::Instant::now() < deadline,
            "lot did not finish loading"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let pixels = support::read_texture(&device, &queue, target.color.texture())?;
    // The living-room carpet seen from the street: a patterned finish minified about
    // eight times. Without a mip chain neighbouring pixels jump by ~28 levels (moiré);
    // the filtered chain keeps them near 8.
    let (mut total, mut count) = (0., 0);
    for y in 240..300 {
        for x in 660..779 {
            let a = pixels[y * 1024 + x];
            let b = pixels[y * 1024 + x + 1];
            total += (0..3).map(|c| f32::from(a[c].abs_diff(b[c]))).sum::<f32>() / 3.;
            count += 1;
        }
    }
    let contrast = total / count as f32;
    assert!(contrast < 15., "carpet neighbour contrast {contrast}");
    Ok(())
}
