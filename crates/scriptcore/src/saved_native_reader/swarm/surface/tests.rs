use super::super::{
    emitter,
    graph::{tests::TestHost, Graph, View, IDENTITY},
    meta::tests::{effect_with, placement},
};
use super::*;
use crate::route_search::world_lot::tests::{lot_package, lot_package_at};
use oh_assets::swarm::LoadedParticleEffect;
use oh_formats::{
    lot,
    swarm::{CommandTarget, ComponentPlacement, ParticleRecord, VisualCommand, VisualNode},
};

pub(in super::super) fn building() -> Result<Building> {
    building_of(lot_package(0., [1, 2]))
}

fn building_of(package: oh_dbpf::Package) -> Result<Building> {
    let mut writer = oh_dbpf::PackageWriter::new();
    for entry in package.entries() {
        writer.add(entry.tgi, &package.read(entry)?, false)?;
    }
    let terrain: Vec<_> = [1u32, 3, 3]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .chain([0; 36])
        .collect();
    writer.add(lot::floors::terrain_grid_key(0x77), &terrain, false)?;
    let package = Arc::new(oh_dbpf::Package::from_bytes(writer.finish()?)?);
    Ok(Building::read(package, 0x77)?.unwrap())
}

fn surface(id: u64) -> Surface {
    Surface {
        flags: 1,
        id,
        bounce: 0.5,
        slide: 0.25,
        collision_radius: 0.,
        death_probability: 0.,
        pin_offset: 0.,
        hit_effect: String::new(),
        death_effect: String::new(),
        points: vec![],
    }
}

#[test]
fn register_once_then_test_the_floor_sector_and_the_ceiling() -> Result<()> {
    let lot = building()?;
    assert_eq!(lot.level([0.25, 4.99, 0.1])?, None);
    assert_eq!(lot.level([0.25, 5., 0.1])?, Some(0));
    assert_eq!(lot.level([0.25, 7.999, 0.1])?, Some(0));
    assert_eq!(lot.level([0.25, 8., 0.1])?, Some(1));
    assert!(lot.level_hit(1, [0.25, 7.99, 0.1], 0.)?.is_some());
    assert!(lot.level_hit(1, [0.25, 7.99, 0.9], 0.)?.is_none());
    assert!(lot.level_hit(0, [0.5, 8., 0.5], 0.)?.is_none());
    assert_eq!(lot.level_hit(0, [0.5, 8.1, 0.5], 0.)?, Some([0., -1., 0.]));
    assert!(lot.level_hit(0, [1.5, 8.1, 0.5], 0.)?.is_none());
    assert!(lot.level_hit(0, [1.5, 6.1, 0.5], 1.)?.is_some());
    Ok(())
}

#[test]
fn roll_back_the_substep_and_reflect_velocity_in_the_particle_basis() -> Result<()> {
    let mut pose = IDENTITY;
    pose[1][3] = 5.;
    let floors = Surfaces::register(pose, [0., 5., 0.], Some(Arc::new(building()?)))?;
    let mut random = ParticleRandom::new(20);
    let previous = [-0.1, 0.1, 0.02];
    let mut next = [-0.2, 0.2, -0.1];
    let mut velocity = [1., 2., -3.];
    assert!(floors
        .collide(
            &[surface(LEVEL_FLOOR_SURFACE), surface(WALL_SURFACE)],
            previous,
            &mut next,
            &mut velocity,
            1.,
            &mut random,
        )?
        .is_none());
    assert_eq!(next, previous);
    assert_eq!(velocity, [0.25, 0.5, 1.5]);
    let mut kill = surface(LEVEL_FLOOR_SURFACE);
    kill.collision_radius = 0.02;
    kill.death_probability = 1.;
    next[2] = 0.01;
    assert_eq!(
        floors.collide(&[kill], previous, &mut next, &mut velocity, 1., &mut random)?,
        Some(0)
    );
    assert_eq!(next, previous);
    Ok(())
}

#[test]
fn an_edge_only_blocks_the_registered_storey_and_the_motion_segment() -> Result<()> {
    let mut lot = building()?;
    lot.walls = Walls::new(vec![WallBox {
        a: [1., 0.],
        b: [1., 1.],
        bottom: 0.,
        top: 3.,
        level: 0,
        exact_top: true,
    }]);
    let start = [0.5, 6., 0.5];
    let end = [1.5, 6., 0.5];
    assert_eq!(lot.edge_hit(0, start, end), Some([-1., 0., 0.]));
    assert_eq!(lot.edge_hit(1, start, end), None);
    assert_eq!(lot.edge_hit(0, start, [0.8, 6., 0.5]), None);
    assert_eq!(lot.edge_hit(0, start, [0.5, 6., 1.5]), None);
    Ok(())
}

/// Where the only particle of a nested visual is drawn after each tenth of a
/// second. The band of the visual enlarges it by 1.25 at 40 m; `eyes` are the
/// distances of the camera.
fn zoomed_flight(
    row: ParticleRecord,
    owner: [f32; 3],
    eyes: &[f32],
    host: &mut TestHost,
) -> Result<Vec<[f32; 3]>> {
    let place = |target| VisualCommand {
        placement: ComponentPlacement {
            lod: [1, 2],
            options: [1, 3],
            ..placement()
        },
        target,
    };
    let mut nested = place(CommandTarget::Visual(0));
    nested.placement.lod_scales = vec![[1.; 3], [1., 1.5, 1.]];
    let mut effect = effect_with(Vec::new(), Vec::new());
    effect.emitters = vec![row];
    effect.lod_distances = vec![0., 80.];
    effect.subvisuals = vec![VisualNode {
        flags: 0,
        seed: 0,
        lod_distances: vec![0., 80.],
        extended_lod_weights: [0.; 3],
        commands: vec![place(CommandTarget::Particle(0))],
    }];
    effect.commands = vec![nested];
    let source = Arc::new(LoadedParticleEffect {
        effect: Arc::new(effect),
        textures: Default::default(),
    });
    let mut graph = Graph::new(source, host)?;
    let (mut rng, mut mixer) = (ParticleRandom::new(1), Default::default());
    let mut pose = IDENTITY;
    for (row, at) in pose.iter_mut().zip(owner) {
        row[3] = at;
    }
    graph.start(&mut mixer, Some(pose), &mut rng)?;
    let mut places = Vec::new();
    for distance in eyes {
        let view = View {
            eye: [owner[0], owner[1], owner[2] + distance],
            forward: [0., 0., -1.],
        };
        graph.advance(0.1, pose, view, &mut rng, &mut mixer, host)?;
        graph.visit([1.; 4], &mut |_, d| places.push(d.position));
    }
    Ok(places)
}

fn single(surface: Surface) -> ParticleRecord {
    let mut row = emitter::tests::row(1 << 12 | 1);
    row.emitter.physics_type = 1;
    (row.emitter.rate, row.emitter.rate_cycles) = (vec![1.], 1);
    row.emitter.lifetime = [100.; 2];
    row.environment.surfaces = vec![surface];
    row
}

#[test]
fn a_zoomed_nested_visual_meets_the_floor_and_the_wall_where_it_is_drawn() -> Result<()> {
    let mut lot = building_of(lot_package_at(0x77, [500., 5., 300.], 0., [1, 2], &[0]))?;
    lot.walls = Walls::new(vec![WallBox {
        a: [1., 0.],
        b: [1., 1.],
        bottom: 0.,
        top: 3.,
        level: 0,
        exact_top: true,
    }]);
    let mut host = TestHost::default();
    host.lot = Some(Arc::new(lot));
    let mut eyes = [40.; 10];
    // The size of the band changes after the storey was found.
    eyes[0] = 8.;
    let mut distances = |id, direction: [f32; 3], toward: fn([f32; 3]) -> f32| {
        let mut row = single(surface(id));
        row.emitter.emit_direction = [direction; 2];
        row.emitter.emit_speed = [1.; 2];
        let places = zoomed_flight(row, [500.5, 5.5, 300.1], &eyes, &mut host)?;
        assert_eq!(places.len(), eyes.len());
        anyhow::Ok(places.into_iter().map(toward).collect::<Vec<_>>())
    };
    let floor = distances(LEVEL_FLOOR_SURFACE, [0., 0., -1.], |p| p[1] - 5.)?;
    let wall = distances(WALL_SURFACE, [-1., 0., 0.], |p| 501. - p[0])?;
    for left in [floor, wall] {
        let nearest = left.iter().copied().fold(f32::MAX, f32::min);
        // It comes near, turns back and never passes.
        assert!((-1e-3..0.1).contains(&nearest), "{left:?}");
        assert!(left[9] > nearest + 0.1, "{left:?}");
    }
    Ok(())
}

#[test]
fn a_zoomed_nested_visual_is_born_on_the_snow_and_the_water() -> Result<()> {
    let mut host = TestHost::default();
    host.ground = Some([10., 0.5, 0.25]);
    // The snow lies below the particle: 1.25 m along X from the emitter. The
    // water has the level below the emitter.
    for (id, height) in [(SNOW_SURFACE, 12.5), (WATER_SURFACE, 11.875)] {
        let mut row = single(Surface {
            id,
            ..emitter::tests::snow(2, Some(0.125))
        });
        row.emitter.emit_volume = [[-1., 0., 0.]; 2];
        row.emitter.emit_speed = [0.; 2];
        let places = zoomed_flight(row, [2., 1., 3.], &[40.], &mut host)?;
        assert_eq!(places.len(), 1, "{id:#x}");
        assert!((places[0][0] - 3.25).abs() < 1e-4, "{places:?}");
        assert!((places[0][1] - height).abs() < 1e-4, "{places:?}");
    }
    Ok(())
}

/// Steps of the length of a particle's and longer ones, on and off the grid
/// lines. Returns how many of them crossed a wall.
fn compare_with_every_wall(walls: &Walls, levels: [i32; 2], size: [f32; 2]) -> usize {
    let mut random = ParticleRandom::new(7);
    let mut hits = 0;
    for round in 0..200_000 {
        let level = levels[0] + round % (levels[1] - levels[0] + 1);
        let reach = [0.02, 0.5, 6.][round as usize % 3];
        let mut from = size.map(|side| random.uniform([-1., side + 1.]));
        if round % 5 == 0 {
            from[0] = from[0].round();
        }
        let to = from.map(|v| v + random.uniform([-reach, reach]));
        let found = walls.crossed(level, from, to);
        assert_eq!(
            found,
            walls.crossed_of_all(level, from, to),
            "{level} {from:?} {to:?}"
        );
        hits += usize::from(found.is_some());
    }
    hits
}

#[test]
fn walls_by_cell_answer_like_a_walk_over_all_walls() {
    let mut random = ParticleRandom::new(3);
    let list = (0..150)
        .map(|index| {
            let a = [0; 2].map(|_| random.uniform([0., 12.]).floor());
            // Along X, along Z and both diagonals, one to three tiles long.
            let length = (1 + index % 3) as f32;
            let way = [[1., 0.], [0., 1.], [1., 1.], [1., -1.]][index % 4];
            WallBox {
                a,
                b: [a[0] + way[0] * length, a[1] + way[1] * length],
                bottom: 0.,
                top: 3.,
                level: (index % 2) as i32,
                exact_top: true,
            }
        })
        .collect();
    let hits = compare_with_every_wall(&Walls::new(list), [0, 1], [12.; 2]);
    assert!(hits > 1000, "{hits}");
}

#[test]
#[ignore = "requires OPENHOOD_TEST_SAVE_WORLD"]
fn installed_walls_by_cell_answer_like_a_walk_over_all_walls() -> Result<()> {
    let lot = largest_saved_lot()?;
    let size = lot.floors.dimensions().map(|side| side as f32);
    let hits = compare_with_every_wall(&lot.walls, lot.floors.levels(), size);
    println!("WALL_CELLS walls={} hits={hits}", lot.walls.list.len());
    assert!(hits > 1000, "{hits}");
    Ok(())
}

/// The saved lot with the most walls.
fn largest_saved_lot() -> Result<Building> {
    use anyhow::Context;
    let file = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("missing save world")?;
    let package = Arc::new(oh_dbpf::Package::open(file)?);
    let mut largest: Option<Building> = None;
    for entry in package.entries() {
        if entry.tgi.type_id != types::LOT_WALL {
            continue;
        }
        let Some(lot) = Building::read(package.clone(), entry.tgi.instance)? else {
            continue;
        };
        if largest
            .as_ref()
            .map_or(true, |best| lot.walls.list.len() > best.walls.list.len())
        {
            largest = Some(lot);
        }
    }
    largest.context("no lot with walls")
}

/// One emitter over the floors and walls of the largest saved lot.
#[test]
#[ignore = "requires OPENHOOD_TEST_SAVE_WORLD"]
fn installed_particles_over_the_largest_lot_take_this_long() -> Result<()> {
    use super::super::emitter::tests;
    use anyhow::Context;
    let lot = largest_saved_lot()?;
    let (walls, levels) = (lot.walls.list.len(), lot.floors.levels());
    // The middle of the ground floor, away from the origin corner.
    let [width, depth] = lot.floors.dimensions().map(|side| side as f32);
    let middle = [width / 2., depth / 2.];
    let y = lot.height(0, middle)?.context("no floor in the middle")? + 1.;
    let (origin, heading) = lot.floors.frame();
    let (sin, cos) = heading.sin_cos();
    let mut pose = IDENTITY;
    pose[0][3] = origin[0] + cos * middle[0] + sin * middle[1];
    pose[1][3] = y;
    pose[2][3] = origin[2] - sin * middle[0] + cos * middle[1];
    let mut times = Vec::new();
    let lot = Arc::new(lot);
    for surfaces in [1 << 12, 0] {
        // A steady count, with and without surfaces.
        let mut row = tests::row(1 << 1 | surfaces);
        row.emitter.physics_type = 1;
        row.emitter.lifetime = [100.; 2];
        row.emitter.emit_volume = [[-5., -5., -0.5], [5., 5., 0.5]];
        row.emitter.emit_direction = [[-1.; 3], [1.; 3]];
        row.emitter.emit_speed = [1.; 2];
        row.environment.surfaces = vec![surface(LEVEL_FLOOR_SURFACE), surface(WALL_SURFACE)];
        row.emitter.rate = vec![500.];
        let mut host = TestHost::default();
        host.lot = Some(lot.clone());
        let mut graph = Graph::new(tests::visual(row), &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), Default::default());
        let view = View {
            eye: pose.map(|row| row[3]),
            forward: [0., 0., -1.],
        };
        graph.start(&mut mixer, Some(pose), &mut rng)?;
        graph.advance(1. / 60., pose, view, &mut rng, &mut mixer, &mut host)?;
        assert_eq!(graph.particle_counts(), [500]);
        let start = std::time::Instant::now();
        for _ in 0..60 {
            graph.advance(1. / 60., pose, view, &mut rng, &mut mixer, &mut host)?;
        }
        times.push(start.elapsed().as_secs_f64() * 1000. / 60.);
    }
    println!(
        "SURFACE_TIME walls={walls} levels={levels:?} size={width}x{depth} \
         with={:.3} ms without={:.3} ms per frame",
        times[0], times[1]
    );
    Ok(())
}
