use super::*;

fn slope() -> Terrain {
    let chunk = Chunk {
        scale: [0.5, 0.25, 0.5],
        bounds: [[-8, -8, -8], [8, 8, 8]],
        nodes: vec![Node::Leaf { first: 0, count: 2 }],
        vertices: vec![[-8, -8, -8], [-8, -8, 8], [8, 8, 8], [8, 8, -8]],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
    };
    Terrain {
        size: [1, 1],
        max_height: 200,
        blocks: vec![Block::new(chunk)],
        surface: None,
    }
}

#[test]
fn material_grid_rounds_to_even_and_respects_the_world_edge() {
    let mut terrain = slope();
    assert_eq!(terrain.surface_at([1., 1.]), Err(Unsupported));
    let mut bytes = [1_u32, 4, 4, 16, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    bytes.push(0);
    bytes.extend(1..17);
    terrain.surface = Some(surface::Map::Stored(bytes));
    assert_eq!(terrain.surface_at([1.5, 2.5]), Ok(11));
    assert_eq!(terrain.surface_at([0.5, 1.]), Ok(5));
    assert_eq!(terrain.surface_at([-0.51, 1.]), Ok(0));
    assert_eq!(terrain.surface_at([3.5, 0.]), Ok(0));
    if let Some(surface::Map::Stored(bytes)) = &mut terrain.surface {
        bytes[16] = 1;
    }
    assert_eq!(terrain.surface_at([0., 0.]), Err(Unsupported));
}

#[test]
fn missing_world_map_rebuilds_the_cell_in_chunk_layer_order() -> anyhow::Result<()> {
    fn words(bytes: &mut Vec<u8>, values: &[u32]) {
        bytes.extend(values.iter().flat_map(|v| v.to_le_bytes()));
    }
    let mut table = 12u16.to_le_bytes().to_vec();
    words(&mut table, &[0, 256, 256, 1, 10, 3]);
    for layer in 0..3 {
        words(&mut table, &[types::DDS, 0, layer, 0, 0]);
    }
    words(&mut table, &[3, 12, 0, 4, 0, 22, 0]);
    words(&mut table, &[1, 31, 0, 0, 256, 256, 0, 0, 3]);
    table.extend([0, 2, 1]);
    let mut paint = Vec::new();
    words(&mut paint, &[0xa5ff_0300, 256, 256, 16, 16, 3, 3]);
    words(&mut paint, &[5 + 4 * 256, 256]);
    paint.push(0);
    for tile in 0..256u16 {
        paint.extend(tile.to_be_bytes());
        paint.extend([1, 255]);
    }
    for (slot, weights) in [(1, [2, 3, 25, 128, 12]), (2, [0, 0, 25, 255, 13])] {
        paint.resize(paint.len().next_multiple_of(4), 0);
        words(&mut paint, &[264, 1]);
        paint.extend([slot, 0, 0, 0]);
        paint.extend(weights);
        paint.extend([0; 251]);
    }
    let map = surface::Map::fallback(None, &table, || Ok(paint.clone()))?;
    // The first two points straddle one percent, then a tie, an early
    // majority and a heavier lower layer. The next tile has no overlay.
    for (x, expected) in [(0, 12), (1, 4), (2, 4), (3, 4), (4, 22), (16, 12), (256, 0)] {
        assert_eq!(map.sample([x, 0]), Ok(expected));
    }
    paint.pop();
    assert!(surface::Map::fallback(None, &table, || Ok(paint)).is_err());
    Ok(())
}

#[test]
fn vertical_ray_uses_the_chunk_origin_and_anisotropic_scale() {
    let terrain = slope();
    for (x, z, expected) in [
        (124., 124., 98.),
        (126., 127., 99.),
        (130., 127., 101.),
        (132., 132., 102.),
    ] {
        assert_eq!(terrain.height(x, z), Ok(expected));
        let [nx, ny, nz] = terrain.normal(x, z).unwrap();
        assert!((nx + 1. / 5_f32.sqrt()).abs() <= f32::EPSILON);
        assert!((ny - 2. / 5_f32.sqrt()).abs() <= f32::EPSILON);
        assert_eq!(nz, 0.);
    }
    for (x, z) in [
        (0., 0.),
        (-0.01, 128.),
        (256., 128.),
        (128., 256.),
        (f32::NAN, 128.),
    ] {
        assert_eq!(terrain.height(x, z), Ok(-100.));
        assert_eq!(terrain.normal(x, z), Ok([0., 1., 0.]));
    }
}

#[test]
fn horizontal_hits_report_a_parameter_of_the_original_delta() {
    let terrain = slope();
    let cast = |x, dx| {
        terrain
            .hit([0, 0], [x, 101., 128.], [dx, 0., 0.])
            .unwrap()
            .map(|hit| hit.0)
    };
    assert_eq!(cast(126., 8.), Some(0.5));
    assert_eq!(cast(132., -8.), Some(0.25));
    // The ray itself reaches past the endpoint. The caller clips the segment.
    assert_eq!(cast(126., 2.), Some(2.));
    assert_eq!(cast(126., -2.), None);
    assert_eq!(cast(126., 0.), None);
    assert_eq!(
        terrain.hit([256, 0], [126., 101., 128.], [8., 0., 0.]),
        Ok(None)
    );
}

#[test]
fn split_plane_and_ties_pick_the_original_leaf_and_last_matching_face() {
    let mut terrain = slope();
    let block = &mut terrain.blocks[0];
    let chunk = &mut block.chunk;
    chunk.nodes = vec![
        Node::Split {
            axis: 0,
            plane: 0.,
            child: 1,
        },
        Node::Leaf { first: 0, count: 0 },
        Node::Leaf { first: 0, count: 2 },
    ];
    chunk.triangles[1].swap(1, 2);
    assert_eq!(terrain.height(127., 128.), Ok(-100.));
    assert_eq!(terrain.height(128., 128.), Ok(100.));
    assert!(terrain.normal(128., 128.).unwrap()[1] < 0.);
    let hit = terrain
        .hit([8, 8], [126., 101., 128.], [8., 0., 0.])
        .unwrap()
        .unwrap();
    assert_eq!(hit.0, 0.5);
    assert!(hit.1 < 0.);
}

/// Independent 2D coverage check, including edges, for gaps in the mesh.
fn covered(chunk: &Chunk, x: f32, z: f32) -> bool {
    let x = f64::from((x - 128.) / chunk.scale[0]);
    let z = f64::from((z - 128.) / chunk.scale[2]);
    chunk.triangles.iter().any(|face| {
        let v = face.map(|i| {
            let [a, _, b] = chunk.vertices[usize::from(i)];
            [f64::from(a) - x, f64::from(b) - z]
        });
        let edges = [[0, 1], [1, 2], [2, 0]].map(|[a, b]| v[a][0] * v[b][1] - v[a][1] * v[b][0]);
        edges.iter().any(|&d| d != 0.)
            && (edges.iter().all(|&d| d >= 0.) || edges.iter().all(|&d| d <= 0.))
    })
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR"]
fn installed_world_collision_blocks_accept_vertical_rays() -> anyhow::Result<()> {
    let game = std::path::PathBuf::from(
        std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?,
    );
    let mut worlds = 0;
    let mut chunks = 0;
    let mut hits = 0;
    let mut skipped = 0;
    let mut roots = vec![game.clone()];
    for n in 1..=11 {
        roots.push(game.join(format!("EP{n}")));
    }
    let empty = Package::from_bytes(oh_dbpf::PackageWriter::new().finish()?)?;
    let mut paths = Vec::new();
    if let Some(path) = std::env::var_os("OPENHOOD_TEST_WORLD") {
        paths.push(std::path::PathBuf::from(path));
    }
    for root in roots {
        let folder = root.join("GameData/Shared/NonPackaged/Worlds");
        if !folder.is_dir() {
            continue;
        }
        for entry in std::fs::read_dir(folder)? {
            paths.push(entry?.path());
        }
    }
    for path in paths {
        if path.extension().and_then(|ext| ext.to_str()) != Some("world") {
            continue;
        }
        let package = Package::open(path)?;
        if !package
            .entries()
            .iter()
            .any(|e| e.tgi.type_id == types::WORLD_TERRAIN_COLLISION)
        {
            continue;
        }
        let source = package
            .entries()
            .iter()
            .find(|e| e.tgi.type_id == types::WORLD_HEIGHTMAP)
            .context("missing heightmap")?;
        let map = WorldHeightmap::parse(&package.read(source)?)?;
        let terrain = Terrain::read(&empty, &package, &map)?;
        worlds += 1;
        chunks += terrain.blocks.len();
        for z in 0..terrain.size[1] {
            for x in 0..terrain.size[0] {
                for (dx, dz) in [(128., 128.), (32.125, 64.75), (192.75, 221.25)] {
                    let pos = [x as f32 * 256. + dx, z as f32 * 256. + dz];
                    let h = terrain.height(pos[0], pos[1]).unwrap();
                    if h == -100. {
                        if covered(&terrain.blocks[z * terrain.size[0] + x].chunk, dx, dz) {
                            skipped += 1;
                        }
                        continue;
                    }
                    hits += 1;
                    assert!(h.is_finite());
                    let n = terrain.normal(pos[0], pos[1]).unwrap();
                    assert!((dot(n, n) - 1.).abs() < 1e-5);
                }
            }
        }
    }
    eprintln!("worlds={worlds} chunks={chunks} hits={hits} skipped={skipped}");
    assert_eq!(skipped, 0);
    assert!(worlds > 0 && hits > chunks * 2);
    Ok(())
}
