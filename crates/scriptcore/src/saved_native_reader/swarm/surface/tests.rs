use super::super::graph::IDENTITY;
use super::*;
use crate::route_search::world_lot::tests::lot_package;
use oh_formats::lot;

pub(in super::super) fn building() -> Result<Building> {
    let package = lot_package(0., [1, 2]);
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
    lot.walls.push(WallBox {
        a: [1., 0.],
        b: [1., 1.],
        bottom: 0.,
        top: 3.,
        level: 0,
        exact_top: true,
    });
    let start = [0.5, 6., 0.5];
    let end = [1.5, 6., 0.5];
    assert_eq!(lot.edge_hit(0, start, end), Some([-1., 0., 0.]));
    assert_eq!(lot.edge_hit(1, start, end), None);
    assert_eq!(lot.edge_hit(0, start, [0.8, 6., 0.5]), None);
    assert_eq!(lot.edge_hit(0, start, [0.5, 6., 1.5]), None);
    Ok(())
}
