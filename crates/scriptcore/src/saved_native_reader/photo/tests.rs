use super::super::{
    physics_bodies::{body, BodySource, BodyState},
    routes::direct_test::flat_ground,
};
use super::*;
use oh_dbpf::Package;
use oh_formats::world_heightmap::{self, WorldHeightmap};

#[test]
#[allow(unsafe_code)]
fn mounted_batch_excludes_the_full_subject_id_and_rejects_a_partial_reply() -> Result<()> {
    use crate::{
        photo_frame::TracePhotoV1,
        route_search::planner::world_blockers::tests::placement_data,
        saved_native_reader::{set_human_spatial, SavedNativeReader, TEST_WORLD},
        saved_world_routing::routing_fixture,
    };
    use oh_world::native_objects::{
        appearance::Appearance, NativeGroupFrame, NativeObjectState, NativeObjects,
        NativeSpatialComponents, NativeTransform,
    };
    let _serial = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
    let mut routing = routing_fixture(7, false);
    let (ground, map) = flat_ground();
    routing.terrain = Terrain::read(&ground, &ground, &map)?;
    routing.heightmap = map;
    let data = placement_data(0x80);
    let placement = oh_formats::lot_routing::parse(&data)?.placement();
    routing.lots.push(placement);
    let id = 0x1234_0000_0000_0007;
    let bystander = NativeObjectState {
        guid: id,
        group: 1,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(NativeGroupFrame::default()),
        spatial: NativeSpatialComponents {
            physics_visible_for_los: Some(false),
            sim: true,
            ..Default::default()
        },
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: Some(0),
        transform: Some(NativeTransform {
            position: placement.local_to_world([2., 1., 0.]),
            rotation: [0., 0., 0., 1.],
            parent: None,
        }),
        location: None,
    };
    let world = NativeObjects::from_saved([bystander])?;
    let _mounted = SavedNativeReader::mount(
        world,
        [],
        vec![],
        1,
        vec![],
        Default::default(),
        Some(routing),
    )?;
    {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let error = Obstacles::active(reader, &[7]).err().unwrap();
        assert_eq!(
            format!("{error:#}"),
            "no collision shape of 1234000000000007 (outfit flags 00000000) in the way of the photo camera"
        );
        assert!(Obstacles::active(reader, &[id]).is_ok());
    }
    assert_eq!(set_human_spatial(id), 1);
    let mut rays = PhotoRaysV1 {
        focus: [0., 1.5, 0.],
        eyes: [[8., 2., 0.]; PHOTO_VIEWS],
        ..Default::default()
    };
    // The world, not the renderer, tells a hidden Sim from a missing model.
    let lot = placement.id();
    let lone = |id: u64| absent_subjects(lot, &asked(lot, &[id]));
    let (cause, states) = lone(id);
    assert_eq!(cause, Cause::Ours, "a visible Sim without a model");
    assert_eq!(
        states,
        "1234000000000007 is visible, but no Sim model was requested"
    );
    assert_eq!(
        lone(0xdead),
        (
            Cause::Ours,
            "000000000000DEAD is not an object of this world".to_owned()
        )
    );
    let removed = Subject {
        guid: 0xdead,
        known: true,
        on_lot: true,
    };
    assert_eq!(
        absent_subjects(lot, &[removed]),
        (
            Cause::Hidden,
            "000000000000DEAD is no longer in the world".to_owned()
        )
    );
    // The Sim stands on the lot when asked, then drives off or visits.
    let place = |lot| {
        let mut readers = READERS.lock().unwrap();
        let locations = &mut readers.active.as_mut().unwrap().locations;
        let mut at = super::super::SavedPlacedLocation::outside(0);
        at.lot = lot;
        locations.insert(id, at);
    };
    place(0x30);
    let elsewhere = asked(lot, &[id]);
    place(lot);
    let before = asked(lot, &[id]);
    assert_eq!(absent_subjects(lot, &before).0, Cause::Ours, "it stayed");
    for (now, at) in [(0, "outside all lots"), (0x30, "on 0000000000000030")] {
        place(now);
        assert_eq!(
            absent_subjects(lot, &before),
            (
                Cause::Left,
                format!("1234000000000007 is no longer on the photo's lot but {at}")
            )
        );
    }
    let (cause, _) = absent_subjects(lot, &elsewhere);
    assert_eq!(cause, Cause::Ours, "it never was on the photo's lot");
    {
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        let shown = Appearance::from_catalog(true, true);
        world.restore_appearance(id, shown.with_saved_visibility(0x8811));
    }
    assert_eq!(
        lone(id),
        (
            Cause::Hidden,
            "1234000000000007 is hidden by the scripts".to_owned()
        )
    );
    let trace: TracePhotoV1 = oh_trace_photo_v1;
    let run = |ids: &[u64], batch: &mut PhotoRaysV1| {
        // SAFETY: this batch and the GUID slice live until the call completes.
        unsafe { trace(placement.id(), ids.as_ptr(), ids.len(), batch) }
    };
    assert_eq!(run(&[7], &mut rays), 1);
    assert!(rays.fractions.iter().all(|&t| t > 0. && t < 0.25));
    assert_eq!(run(&[7, id], &mut rays), 1);
    assert_eq!(rays.fractions, [0.; PHOTO_VIEWS]);
    rays.eyes[11] = rays.focus;
    assert_eq!(run(&[7], &mut rays), 0);
    assert_eq!(rays.fractions, [0.; PHOTO_VIEWS]);
    assert_eq!(run(&[], &mut rays), 0);
    Ok(())
}

#[test]
fn a_picture_missing_through_our_own_fault_outweighs_a_hidden_subject() {
    let missing = Absent::Visible("visible, but its Sim model failed to build");
    let cause = |absent: &[Absent]| {
        let absent: Vec<_> = absent.iter().map(|&why| (7, why)).collect();
        explain(&absent).0
    };
    assert_eq!(cause(&[Absent::Hidden]), Cause::Hidden);
    assert_eq!(cause(&[Absent::Hidden, Absent::Lot]), Cause::Hidden);
    assert_eq!(cause(&[Absent::Gone]), Cause::Hidden);
    assert_eq!(cause(&[Absent::Hidden, Absent::Left(0)]), Cause::Left);
    assert_eq!(cause(&[missing]), Cause::Ours);
    assert_eq!(cause(&[Absent::Hidden, missing]), Cause::Ours);
    assert_eq!(cause(&[Absent::Left(0), missing]), Cause::Ours);
    assert_eq!(cause(&[Absent::Hidden, Absent::Unknown]), Cause::Ours);
    // A photo of a lot alone is not implemented.
    assert_eq!(cause(&[Absent::Lot]), Cause::Ours);
    assert_eq!(
        explain(&[(7, Absent::Hidden), (0x20, Absent::Lot)]).1,
        "0000000000000007 is hidden by the scripts, \
         0000000000000020 is a lot, which has no model"
    );
}

fn placed(source: BodySource, position: Point) -> IndexItem {
    body(
        source,
        BodyState {
            position,
            rotation: [0., 0., 0., 1.],
            shown: false,
            visible_for_los: false,
        },
    )
    .unwrap()
}

fn obstacles<'a>(terrain: &'a Terrain, map: &WorldHeightmap) -> Obstacles<'a> {
    Obstacles {
        terrain,
        dimensions: map.dimensions(),
        sims: Vec::new(),
    }
}

#[test]
fn all_kinds_include_unshown_sims_and_terrain_but_only_inside_the_segment() -> Result<()> {
    let (package, map) = flat_ground();
    let terrain = Terrain::read(&package, &package, &map)?;
    let mut scene = obstacles(&terrain, &map);
    let start = [1., 0., 3.];
    let end = [9., 2., 3.];
    assert!((scene.fraction(start, end)? - 0.5).abs() < 1e-5);
    assert_eq!(scene.fraction([1., 1.1, 3.], end)?, 0.);
    assert_eq!(scene.fraction(start, [3., 0.5, 3.])?, 0.);
    let human = placed(BodySource::Human, [3., 0., 3.]);
    assert_eq!(human.flags, 0x40);
    assert!(line_of_sight::segment(
        start,
        end,
        line_of_sight::LINE_OF_SIGHT_MASK,
        std::slice::from_ref(&human)
    )
    .is_none());
    scene.sims.push(human);
    let expected = (2. - super::super::HUMAN_CAPSULE_RADIUS) / 8.;
    assert!((scene.fraction(start, end)? - expected).abs() < 1e-5);
    let pet = placed(
        BodySource::Species {
            centre: [0., 0.2, 0.],
            half: [0.125, 0.2, 0.3],
        },
        [2., 0., 3.],
    );
    scene.sims.push(pet);
    assert!((scene.fraction(start, end)? - 0.875 / 8.).abs() < 1e-5);
    assert!(scene.fraction(start, start).is_err());
    assert!(scene.fraction(start, [f32::NAN; 3]).is_err());
    Ok(())
}

#[test]
fn one_batch_keeps_the_order_of_rotated_lot_rays() -> Result<()> {
    let (package, map) = flat_ground();
    let terrain = Terrain::read(&package, &package, &map)?;
    let mut scene = obstacles(&terrain, &map);
    scene.sims.push(placed(BodySource::Human, [12., 1., 10.]));
    let mut rays = PhotoRaysV1 {
        focus: [0., 0.5, 0.],
        eyes: [[8., 1., 0.]; PHOTO_VIEWS],
        ..Default::default()
    };
    rays.eyes[7] = [0., 1., 8.];
    let hits = scene.trace(&rays, |[x, y, z]| [10. + z, 1. + y, 10. - x])?;
    assert_eq!(hits.iter().filter(|&&t| t > 0.).count(), 1);
    assert!((0.0..0.25).contains(&hits[7]));
    Ok(())
}

#[test]
#[ignore = "requires the installed Sunset Valley world and Pets, no save"]
fn installed_uphill_segment_and_small_dog_use_the_physical_surfaces() -> Result<()> {
    use oh_formats::species_definitions::{species_box, RESOURCE_KEY};
    use oh_vfs::{GameInstall, Vfs};
    let game =
        std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("missing game")?);
    let package =
        Package::open(game.join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world"))?;
    let entry = package
        .entries()
        .iter()
        .find(|e| {
            e.tgi.type_id == world_heightmap::TYPE_ID && e.tgi.group == 0 && e.tgi.instance == 1
        })
        .context("heightmap")?;
    let map = WorldHeightmap::parse(&package.read(entry)?)?;
    let terrain = Terrain::read(&package, &package, &map)?;
    let mut scene = obstacles(&terrain, &map);
    let [width, depth] = map.dimensions();
    let mut slope = None;
    'search: for z in (1..depth - 1).step_by(3) {
        for x in (1..width - 9).step_by(3) {
            let x = x as f32 + 0.25;
            let z = z as f32 + 0.25;
            if map.sample_height(x + 8., z).unwrap() < map.sample_height(x, z).unwrap() + 7. {
                continue;
            }
            let y = terrain.height(x, z).unwrap() as f32 + 0.6;
            let start = [x, y, z];
            let end = [x + 8., y + 4.4, z];
            let t = scene.fraction(start, end)?;
            if t > 0. && t < 1. {
                let surface = terrain.height(x + 8. * t, z).unwrap() as f32;
                assert!((surface - (y + 4.4 * t)).abs() < 0.001);
                slope = Some(t);
                break 'search;
            }
        }
    }
    let fraction = slope.context("no uphill intersection in the installed terrain")?;
    let vfs = Vfs::new(GameInstall::discover(&game)?.sources().to_vec())?;
    let definitions = vfs
        .get(&RESOURCE_KEY)
        .context("installed species definitions")?;
    let shape = species_box(&vfs.read(&definitions)?, 0x520)?.context("small dog")?;
    let position = [5., 1_000., 6.];
    let pet = placed(
        BodySource::Species {
            centre: shape.centre,
            half: shape.half,
        },
        position,
    );
    let [x, y, z] = pet.center;
    scene.sims.push(pet);
    let hit = scene.fraction([x - 2., y, z], [x + 2., y, z])?;
    assert!((hit - (2. - shape.half[0]) / 4.).abs() < 1e-5);
    eprintln!("Terrain and species intersections verified, uphill fraction {fraction:.3}");
    Ok(())
}
