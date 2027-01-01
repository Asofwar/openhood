use super::super::precipitation::tests::{save, Stage};
use super::*;
use std::time::Instant;

/// Asks for tiles until the camera has all it wants. Returns the asked and the dropped ones.
fn settle(tiles: &mut Tiles<[u32; 2]>) -> [Vec<[u32; 2]>; 2] {
    let mut done = [Vec::new(), Vec::new()];
    while let Some(tile) = tiles.next() {
        done[0].push(tile);
        done[1].extend(tiles.hold(tile, tile));
    }
    done
}

#[test]
fn a_camera_asks_for_the_tiles_it_comes_to_and_old_ones_go() {
    let settings = TerrainLod::default();
    // A strip of the world. The lot has the tile at [512, 256].
    let known = (0..8)
        .flat_map(|x| [[x * 256, 256], [x * 256, 512]])
        .filter(|tile| *tile != [512, 256]);
    let mut tiles = Tiles::new(known.collect());
    let mut look = |x: f32, height: f32| {
        tiles.look(settings.chunks_around([x, 500.], height));
        let done = settle(&mut tiles);
        assert!(tiles.held.len() <= KEPT);
        for tile in &tiles.wanted {
            assert!(tiles.held.iter().any(|(held, _)| held == tile));
        }
        done
    };
    let none: [Vec<[u32; 2]>; 2] = Default::default();
    // The tile of the lot itself is never asked for.
    assert_eq!(
        look(700., 50.),
        [vec![[512, 512], [768, 256], [768, 512]], vec![]]
    );
    // A camera that stands still, or moves a little, needs nothing new.
    assert_eq!(look(700., 50.), none);
    assert_eq!(look(760., 50.), none);
    assert_eq!(look(1000., 50.), [vec![[1024, 256], [1024, 512]], vec![]]);
    // Going back and forth over a border costs nothing.
    assert_eq!(look(700., 50.), none);
    assert_eq!(look(1000., 50.), none);
    // The tile left first goes first.
    assert_eq!(
        look(1300., 50.),
        [vec![[1280, 256], [1280, 512]], vec![[512, 512]]]
    );
    assert_eq!(
        look(1800., 50.)[1],
        [[768, 256], [768, 512], [1024, 256], [1024, 512]]
    );
    // From high above the land is distant.
    assert_eq!(look(300., 700.), none);
}

#[test]
fn a_tile_that_cannot_be_prepared_is_not_asked_for_again() {
    let mut tiles = Tiles::<()>::new([[0, 0], [256, 0]].into());
    tiles.look(vec![[0, 0], [256, 0]]);
    assert_eq!(tiles.next(), Some([0, 0]));
    tiles.failed.insert([0, 0]);
    assert_eq!(tiles.next(), Some([256, 0]));
    tiles.hold([256, 0], ());
    assert_eq!(tiles.next(), None);
}

/// The lowest and the highest point of a border for each metre along it, none
/// where the mesh leaves a lot out. Every tile has a skirt that hangs from its border.
fn border(mesh: &PreparedMesh, axis: usize, at: f32) -> Vec<Option<[f32; 2]>> {
    let mut heights = vec![None; TILE_METRES as usize];
    let start = |along: f32| (along / TILE_METRES as f32).floor() * TILE_METRES as f32;
    for face in mesh.triangles.as_chunks::<3>().0 {
        let points = face.map(|index| mesh.vertices[index as usize].position);
        for [a, b] in [[0, 1], [1, 2], [2, 0]].map(|pair| pair.map(|index| points[index])) {
            if (a[axis] - at).abs() > 0.01 || (b[axis] - at).abs() > 0.01 {
                continue;
            }
            let [from, to] = [a[2 - axis], b[2 - axis]];
            if (to - from).abs() < 0.01 {
                continue;
            }
            let first = start((from + to) / 2.);
            for (metre, height) in heights.iter_mut().enumerate() {
                let share = (first + metre as f32 + 0.5 - from) / (to - from);
                if (0. ..=1.).contains(&share) {
                    let y = a[1] + (b[1] - a[1]) * share;
                    let [low, high] = height.get_or_insert([y, y]);
                    (*low, *high) = (low.min(y), high.max(y));
                }
            }
        }
    }
    heights
}

pub(in super::super) fn sunset_valley() -> Result<PathBuf> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
    Ok(PathBuf::from(root).join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world"))
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with an installed base world"]
fn installed_sharp_tiles_meet_each_other_and_the_distant_ones() -> Result<()> {
    let world = match std::env::var_os("OPENHOOD_TEST_WORLD") {
        Some(world) => world.into(),
        None => sunset_valley()?,
    };
    let load = |tile: [u32; 2]| -> Result<([PreparedMesh; 2], Rim)> {
        let ground = WorldGround {
            world: world.clone(),
            lot_origin: [0.; 2],
            lot_axes: [[1., 0.], [0., 1.]],
            mask_origin: tile,
            mask_size: [TILE_METRES; 2],
            layers: Vec::new(),
        };
        let chunk = world_mesh::load(&world, &ground, 0., &[tile], WorldMeshLevels::Both)?
            .pop()
            .context("no tile")?;
        let meshes = [
            chunk.dense.context("dense")?,
            chunk.sparse.context("sparse")?,
        ];
        Ok((meshes, chunk.rim))
    };
    // Metres where the sharp ground stands off its distant neighbour, as authored and joined.
    let mut steps = [0; 2];
    // The largest step between the surfaces, the open metres and all metres.
    let mut seams = [(0f32, 0, 0); 2];
    for x in 2..6 {
        for z in 2..6 {
            let tile = [x * 256, z * 256];
            let ([dense, _], rim) = load(tile)?;
            for axis in [0, 2] {
                let mut other = tile;
                other[axis / 2] += 256;
                let at = other[axis / 2] as f32;
                let mine = border(&dense, axis, at);
                let (others, _) = load(other)?;
                let ([mut joined, _], _) = load(tile)?;
                rim.level(
                    distant_neighbours(tile, |tile| tile == other),
                    &mut joined.vertices,
                );
                let distant = border(&others[1], axis, at);
                for (steps, mine) in steps.iter_mut().zip([&mine, &border(&joined, axis, at)]) {
                    *steps += (mine.iter().zip(&distant))
                        .filter(|(mine, other)| {
                            matches!((mine, other), (Some(a), Some(b)) if (a[1] - b[1]).abs() > 0.05)
                        })
                        .count();
                }
                for (seam, other) in seams.iter_mut().zip(others) {
                    for pair in mine.iter().zip(border(&other, axis, at)) {
                        let (Some([low, high]), Some([other_low, other_high])) = pair else {
                            continue;
                        };
                        seam.0 = seam.0.max((high - other_high).abs());
                        seam.1 += usize::from(low.max(other_low) > high.min(other_high));
                        seam.2 += 1;
                    }
                }
            }
        }
    }
    eprintln!("sharp and distant neighbours, (step, open, all): {seams:?}");
    eprintln!("metres with a step to a distant neighbour, (authored, joined): {steps:?}");
    assert!(steps[1] * 50 < steps[0], "{steps:?}");
    for (_, open, all) in seams {
        assert!(all > 32 * 200, "only {all} metres of border");
        assert_eq!(open, 0, "{seams:?}");
    }
    Ok(())
}

/// Pictures of a place far from the lot, before and after its land is prepared.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with an installed base world and a wgpu adapter"]
fn installed_land_away_from_the_lot_becomes_sharp() -> Result<()> {
    let world = sunset_valley()?;
    let path = world.to_str().context("the path is not Unicode")?;
    let mut stage = Stage::open_lot(path, "6C11001BA64BDAF0", 1 << 30)?;
    let place = stage
        .lot
        .near_land
        .as_ref()
        .context("no land")?
        .place
        .clone();
    // A street on a tile that the lot does not touch.
    let vfs = stage.lot.assets.shared_vfs();
    let lot = (place.origin, place.heading);
    let streets = installed::roads::load_tile(&place.world, &vfs, lot, [1024, 1536])?;
    let street = (streets.context("no streets")?.chunks.pop())
        .and_then(|chunk| chunk.dense)
        .context("no dense streets")?;
    let aim = street.vertices[street.triangles[street.triangles.len() / 3] as usize].position;
    let pose = [[aim[0] - 18., aim[1] + 14., aim[2] - 18.], aim];
    let begin = Instant::now();
    while begin.elapsed().as_secs() < 4 {
        stage.render(pose, BuildingView::Exterior, false)?;
        stage.device.poll(wgpu::PollType::wait_indefinitely())?;
    }
    let before = stage.picture()?;
    save("land-away-before", &before)?;
    let mut asked = 0;
    while let Some(tile) = stage.lot.wanted_land() {
        let begin = Instant::now();
        let job = stage.lot.prepare_land(tile).context("no job")?;
        let gpu = (&stage.device, &stage.queue);
        let piece = job.run(gpu, &stage.preview, &AtomicBool::new(false))?;
        eprintln!(
            "tile {tile:?}: {} ms, {:.1} MB, streets {}",
            begin.elapsed().as_millis(),
            piece.bytes() as f32 / 1e6,
            piece.streets.is_some()
        );
        let begin = Instant::now();
        assert!(stage.lot.show_land(tile, piece).is_none());
        eprintln!("shown in {} us", begin.elapsed().as_micros());
        asked += 1;
        stage.render(pose, BuildingView::Exterior, false)?;
    }
    assert!((1..=4).contains(&asked), "{asked} tiles");
    let after = stage.picture()?;
    save("land-away-after", &after)?;
    let changed = before.pixels().zip(after.pixels()).filter(|(a, b)| a != b);
    assert!(changed.count() > (before.width() * before.height() / 10) as usize);
    assert_eq!(stage.lot.release_land().len(), asked);
    Ok(())
}
