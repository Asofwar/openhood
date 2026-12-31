use super::super::{mounted, Unsupported};
use crate::{
    route_search::geometry::tests::Fixture,
    save_resource_scope::mount_saved_world,
    saved_native_reader::{SavedNativeReader, READERS, TEST_WORLD},
    saved_world_routing::routing_fixture,
};
use oh_dbpf::{Package, PackageWriter, Tgi};
use oh_formats::{lot, lot_routing, types};
use oh_world::native_objects::{
    NativeGroupFrame, NativeLocation, NativeObjectState, NativeObjects, NativeSpatialComponents,
    NativeTransform,
};
use std::sync::Arc;

#[path = "basement_tests.rs"]
mod basement;
#[path = "built_lot_tests.rs"]
mod built_lots;
#[path = "built_platform_tests.rs"]
mod built_platforms;
#[path = "component_tests.rs"]
mod components;
#[path = "created_shape_tests.rs"]
mod created_shapes;
#[path = "cut_tests.rs"]
mod cuts;
#[path = "door_tests.rs"]
mod doors;
#[path = "edited_lot_tests.rs"]
mod edited_lots;
#[path = "kind_tests.rs"]
mod kinds;
#[path = "lane_tests.rs"]
mod lanes;
#[path = "lot_edit_tests.rs"]
mod lot_edits;
#[path = "option_tests.rs"]
pub(in crate::saved_native_reader) mod options;
#[path = "place_sweep_tests.rs"]
mod place_sweep;
#[path = "refusal_tests.rs"]
mod refusals;
#[path = "sight_tests.rs"]
mod sight;
#[path = "special_lot_tests.rs"]
mod special_lot;
#[path = "stair_state_tests.rs"]
mod stair_state;
#[path = "grid_tests.rs"]
mod tool_grid;
#[path = "unshaped_deck_tests.rs"]
mod unshaped_decks;

const LOT: u64 = 73;
const DEFINITION: Tgi = Tgi {
    type_id: types::OBJD,
    group: 0,
    instance: 101,
};
const FREE_MODEL: Tgi = Tgi {
    instance: 102,
    ..DEFINITION
};
const MOVABLE_MODEL: Tgi = Tgi {
    instance: 103,
    ..DEFINITION
};
const WALL_MODEL: Tgi = Tgi {
    instance: 104,
    ..DEFINITION
};
const JIG_MODEL: Tgi = Tgi {
    instance: 105,
    ..DEFINITION
};
/// Secondary flag 1 asks for a check of the storey below.
const STOREY_MODEL: Tgi = Tgi {
    instance: 106,
    ..DEFINITION
};
/// Sets the catalog key that version 0x19 adds.
const LEVEL_KEY_MODEL: Tgi = Tgi {
    instance: 107,
    ..DEFINITION
};
/// The placement words of the inventing scrap catalog.
const SCRAP_MODEL: Tgi = Tgi {
    instance: 108,
    ..DEFINITION
};
/// Object flag 3 puts the catalog into the door category.
const DOOR_MODEL: Tgi = Tgi {
    instance: 109,
    ..DEFINITION
};
/// A door whose script adds its passages, as garage doors do.
const GARAGE_MODEL: Tgi = Tgi {
    instance: 110,
    ..DEFINITION
};
/// A footprint with one placement and routing area, 0.45 m along X.
const FOOTPRINT: Tgi = Tgi {
    type_id: oh_formats::footprint::TYPE_ID,
    ..DEFINITION
};
const SLOTS: Tgi = Tgi {
    type_id: lot::RSLT_TYPE,
    ..DEFINITION
};

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

pub(in crate::saved_native_reader) fn catalog_definition(
    version: u32,
    placement: &[u32],
) -> Vec<u8> {
    level_key_definition(version, placement, 0)
}

/// From version 0x19 the record ends with the floor cutout fields, an
/// empty shell hash list and the index of a key, here key 1 of a table
/// whose key 0 is empty. A zero `level_key` leaves key 1 empty as well.
fn level_key_definition(version: u32, placement: &[u32], level_key: u32) -> Vec<u8> {
    let mut body = words(&[0]); // No material presets.
    if version >= 0x16 {
        body.push(0); // Empty instance name.
    }
    // The common product has its own version, independent of the OBJD version.
    body.extend(words(&[12, 0, 0, 0, 0])); // Version and two 64-bit string keys.
    body.extend([0; 2]); // Empty internal name and description.
    body.extend(words(&[0; 3])); // Price and two product fields.
    body.push(0); // Catalog status.
    body.extend(0u64.to_le_bytes()); // Thumbnail.
    body.push(0);
    body.extend(words(&[0; 2])); // Environment score and fire type.
    body.extend([0; 2]); // Stealable and repossessable.
    body.extend(words(&[0; 2])); // Sort priority and model link.
    assert_eq!(placement.len(), if version >= 0x1a { 6 } else { 5 });
    body.extend(words(placement));
    body.extend([0; 2]); // No wall cutouts or script.
    body.extend(words(&[0; 9])); // Diagonal link, ambience, categories and masks.
    if version < 0x19 {
        let mut definition = words(&[version, 4 + body.len() as u32, 0]);
        definition.extend(body);
        return definition;
    }
    // The slot placement flags follow the key.
    body.extend(words(&[0, 0, 0, 0, 0, 1, 0]));
    let mut definition = words(&[version, 4 + body.len() as u32, 36]);
    definition.extend(body);
    let kind = if level_key == 0 { 0 } else { types::OBJD };
    definition.extend(words(&[2, 0, 0, 0, 0, kind, 0, level_key, 0]));
    definition
}

fn package(
    [x, y, z, heading]: [f32; 4],
    houseboat: bool,
    scene: &Scene,
) -> (Arc<Package>, lot_routing::LotPlacement) {
    let mut writer = PackageWriter::new();
    if let Some(stairs) = scene.stairs {
        let key = Tgi {
            type_id: lot::MODULAR_STAIRS_TYPE,
            group: 0,
            instance: LOT,
        };
        writer.add(key, stairs, false).unwrap();
    }
    let key = |type_id, group| Tgi {
        type_id,
        group,
        instance: LOT,
    };
    let mut desc = 69u16.to_le_bytes().to_vec();
    desc.extend([0; 36]);
    desc.extend(words(&[
        x.to_bits(),
        y.to_bits(),
        z.to_bits(),
        heading.to_bits(),
        6,
        4,
        0,
        0,
    ]));
    desc.extend([0; 62]);
    desc.push(u8::from(houseboat));
    writer.add(key(types::LDES, 0), &desc, false).unwrap();
    let mut floor = words(&[1, 7, 5, 1]);
    floor.extend(words(&[0; 35]));
    writer
        .add(lot::floors::height_grid_key(LOT), &floor, false)
        .unwrap();
    let mut mask = words(&[1, 6, 4, 1]);
    if houseboat {
        // A 6 x 4 deck uses the inner 4 x 2 cells. The final row and column
        // of the pattern grid are padding. Remove one sector at (4, 1).
        let mut patterns = words(&[1, 7, 5, 1]);
        for x in 0..=6 {
            for z in 0..=4 {
                let vertex = x == 6 || z == 4;
                let interior = (1..5).contains(&x) && (1..3).contains(&z);
                if !vertex {
                    mask.push(if interior { 0xff } else { 0xf0 });
                }
                for sector in 0..4 {
                    let covered = (vertex || interior) && (x, z, sector) != (4, 1, 0);
                    patterns.extend((if covered { 2u16 } else { 0 }).to_le_bytes());
                }
            }
        }
        writer
            .add(lot::floors::floor_pattern_key(LOT), &patterns, false)
            .unwrap();
    } else {
        mask.extend([15; 24]);
        mask[16 + 2 * 4] = 0;
        // No painted floor anywhere on the ground.
        let mut patterns = words(&[1, 7, 5, 1]);
        patterns.extend([0; 7 * 5 * 4 * 2]);
        writer
            .add(lot::floors::floor_pattern_key(LOT), &patterns, false)
            .unwrap();
    }
    writer
        .add(lot::floors::floor_mask_key(LOT), &mask, false)
        .unwrap();
    let mut deck = words(&[1, 6, 4, 1]);
    for cell in 0..24 {
        deck.extend(words(
            &[if !houseboat && cell == 3 * 4 + 2 {
                41
            } else {
                u32::MAX
            }; 4],
        ));
    }
    writer
        .add(lot::floors::deck_foundation_key(LOT), &deck, false)
        .unwrap();
    // Definition 0 has one room, on the last tile (5, 3).
    let mut rooms = words(&[1, 6, 4, 1]);
    for cell in 0..24 {
        rooms.extend((if cell == 23 { 21i16 } else { 0 }).to_le_bytes().repeat(4));
    }
    writer
        .add(lot::rooms::definition_key(LOT, 0), &rooms, false)
        .unwrap();
    for (kind, room) in [(2, 9i16), (3, 17i16)] {
        let mut grid = words(&[1, 6, 4, 1]);
        grid.extend(room.to_le_bytes().repeat(4 * 24));
        writer
            .add(lot::rooms::definition_key(LOT, kind), &grid, false)
            .unwrap();
    }
    let wall = words(&[
        1,
        0,
        7,
        5,
        0,
        0,
        0,
        2,
        1,
        2f32.to_bits(),
        1f32.to_bits(),
        0,
        2,
        3f32.to_bits(),
        2f32.to_bits(),
        0,
        1,
        0,
        1,
        1,
        1,
        0,
        2,
        0,
    ]);
    writer
        .add(key(types::LOT_WALL, 0x002e_7b1e), &wall, false)
        .unwrap();
    let mut geometry = Fixture::on_floor(-i32::from(scene.basement));
    let obstacle = geometry.shape(3, 6, 8, 1., 0);
    let traversable = geometry.shape(3, 9, 1, 1., 0);
    let mut shapes = vec![(obstacle, 1 << 18), (traversable, 1 << 29)];
    if let Some(selector) = scene.cover {
        let square = [[0., 0.], [6., 0.], [6., 4.], [0., 4.]];
        shapes.push((geometry.outlined_shape(selector, &square), u64::MAX));
    }
    if scene.generated {
        geometry.owner = Some(8);
        let square = |x| [[x, 0.25], [x + 0.5, 0.25], [x + 0.5, 0.75], [x, 0.75]];
        let groups: [&[_]; 2] = [&square(1.25), &square(0.25)];
        shapes.push((geometry.object_shape(1, &groups), 1 << 18));
    }
    if scene.unshaped {
        shapes.clear();
    }
    geometry.leaf(0, &shapes);
    let bytes = geometry.bytes();
    writer
        .add(key(types::LOT_LOCATION, 0), &bytes, false)
        .unwrap();
    // A saved lot reaches half a metre past its tiles, further than the
    // routing tree of the fixture.
    let mut whole = bytes.clone();
    for (index, bound) in [-0.5_f32, -0.5, 6.5, 4.5].into_iter().enumerate() {
        whole[223 + index * 4..][..4].copy_from_slice(&bound.to_le_bytes());
    }
    let placement = lot_routing::parse(&whole).unwrap().placement();
    let definition = catalog_definition(0x15, &[2, 0, 0x1c, 0, 0]);
    let profile = oh_formats::objd::routing(&definition).unwrap();
    assert_eq!((profile.object_flags, profile.movement_flags), (2, 0x1c));
    writer.add(DEFINITION, &definition, false).unwrap();
    let mut effect = b"RSLT".to_vec();
    effect.extend(words(&[4, 0, 0, 1, 0, 0, 45, 23]));
    let unit = 1_f32.to_bits();
    effect.extend(words(&[unit, 0, 0, 0, 0, unit, 0, 0, 0, 0, unit, 0, 0]));
    let mut table = words(&[
        3,
        1,
        0,
        0,
        1,
        1,
        0,
        lot::RSLT_TYPE,
        0,
        44,
        effect.len() as u32,
    ]);
    table.extend(effect);
    writer.add(SLOTS, &table, false).unwrap();
    // One RCOL chunk at offset 44: version 6, one area, no slot areas.
    let mut area = b"FTPT".to_vec();
    area.extend(words(&[6]));
    area.extend([1, 1, 0, 0, 0, 0]);
    area.extend(words(&[7]));
    area.push(4);
    let square = [0.45, 0.3, 0.55, 0.3, 0.55, 0.6, 0.45, 0.6];
    area.extend(words(&square.map(f32::to_bits)));
    area.extend(words(&[0, 1, 0]));
    area.push(0);
    area.extend(words(&[0.45, 0.3, 0.55, 0.6].map(f32::to_bits)));
    area.push(0);
    let kind = FOOTPRINT.type_id;
    let mut chunk = words(&[3, 1, 0, 0, 1, 1, 0, kind, 0, 44, area.len() as u32]);
    chunk.extend(area);
    writer.add(FOOTPRINT, &chunk, false).unwrap();
    let definition = catalog_definition(0x15, &[0; 5]);
    writer.add(FREE_MODEL, &definition, false).unwrap();
    // The placement words of the UFO abduction jig.
    let definition = catalog_definition(0x1a, &[0x2_0000, 0, 0, 0x1c, 0, 0]);
    writer.add(JIG_MODEL, &definition, false).unwrap();
    let definition = catalog_definition(0x1a, &[0x3_0000, 0x2002, 0, 0x10, 0, 0]);
    writer.add(STOREY_MODEL, &definition, false).unwrap();
    let definition = level_key_definition(0x1a, &[0x3_0000, 0x2000, 0, 0x10, 0, 0], 7);
    assert!(oh_formats::objd::has_level_one_key(&definition).unwrap());
    writer.add(LEVEL_KEY_MODEL, &definition, false).unwrap();
    let definition = catalog_definition(0x15, &[8, 0, 0, 0, 0]);
    writer.add(DOOR_MODEL, &definition, false).unwrap();
    let definition = catalog_definition(0x15, &[0x10_0008, 0, 0, 0, 0]);
    writer.add(GARAGE_MODEL, &definition, false).unwrap();
    let definition = catalog_definition(0x16, &[0x1_0000, 0, 0x10, 0, 1]);
    writer.add(SCRAP_MODEL, &definition, false).unwrap();
    for (key, wall) in [(MOVABLE_MODEL, 0), (WALL_MODEL, 2)] {
        let definition = catalog_definition(0x1a, &[0x3_0000, 0x2000, wall, 0x10, 0, 0]);
        let profile = oh_formats::objd::routing(&definition).unwrap();
        assert_eq!(
            (profile.object_flags, profile.secondary_flags),
            (0x3_0000, 0x2000)
        );
        assert_eq!(
            (profile.wall_placement, profile.movement_flags),
            (wall, 0x10)
        );
        assert!(!oh_formats::objd::has_level_one_key(&definition).unwrap());
        writer.add(key, &definition, false).unwrap();
    }
    let mut package = Package::from_bytes(writer.finish().unwrap()).unwrap();
    if scene.basement {
        package = basement::dig(package);
    }
    if let Some(missing) = scene.missing {
        assert!(package.entries().iter().any(|entry| entry.tgi == missing));
    }
    if scene.missing.is_some() || !scene.replaced.is_empty() {
        package = replace(package, scene.missing, scene.replaced.clone());
    }
    (Arc::new(package), placement)
}

/// The package without `missing` and with `resources` in place of its own.
fn replace(base: Package, missing: Option<Tgi>, resources: Vec<(Tgi, Vec<u8>)>) -> Package {
    let mut writer = PackageWriter::new();
    for entry in base.entries() {
        if missing != Some(entry.tgi) && resources.iter().all(|(key, _)| *key != entry.tgi) {
            let bytes = base.read(entry).unwrap();
            writer.add(entry.tgi, &bytes, false).unwrap();
        }
    }
    for (key, bytes) in resources {
        writer.add(key, &bytes, false).unwrap();
    }
    Package::from_bytes(writer.finish().unwrap()).unwrap()
}

fn request() -> mounted::Request {
    mounted::Request {
        object: 7,
        start: [1.5, 5., 1.5],
        direction: -1,
        initial: -1,
        flags: 0x14,
        lot: mounted::LotOptions {
            facings: 1,
            ..Default::default()
        },
        world_only: false,
        radius: 5.,
    }
}

/// Only the changed object and what hangs from it get new range records, and
/// every answer is that of records built afresh.
#[test]
fn range_records_and_sight_bodies_follow_each_change_of_an_object() {
    use crate::saved_native_reader::{
        destroy_saved, detach_from_parent,
        motion::set_object_rotation,
        query_speed::{assert_range_follows, range_order},
        range_query_candidates,
        route_candidates::{assert_sight_follows, open_sight},
        set_human_spatial, set_object_hidden, set_object_position, set_spatial_shape,
        sight::bridge::remember_bounds,
        tool_edit, QueryKind, Reader, SavedSpatialShape,
    };
    use oh_formats::species_definitions::SpeciesBox;
    use oh_world::native_objects::appearance::Appearance;
    let model = |instance| Tgi {
        type_id: types::VPXY,
        group: 0,
        instance,
    };
    let scene = Scene {
        physics: true,
        furniture_body: true,
        ..Scene::default()
    };
    let follows = |what: &str, partly: bool, changed: &[u64]| {
        assert_range_follows(what, partly, changed);
        assert_sight_follows(what, partly, changed);
    };
    with_lot_scene([0., 5., 0., 0.], false, &scene, |_| {
        let edit = |change: &dyn Fn(&mut Reader)| {
            change(READERS.lock().unwrap().active.as_mut().unwrap());
        };
        remember_bounds(model(0x7117), [[0., 0., 0.], [1., 1., 3.]]);
        remember_bounds(model(0x7118), [[0., 0., 0.], [2., 2., 2.]]);
        edit(&|reader| {
            reader.pending_adds_started = true;
            reader.lot_ids.insert(LOT);
            for guid in [7, 8, 9] {
                let appearance = Appearance::from_catalog(true, true);
                reader.world.restore_appearance(guid, appearance);
            }
            let first = model(0x7117);
            reader.world.set_model_source(8, first, Some(first));
        });
        assert_eq!([set_human_spatial(7), set_human_spatial(9)], [1; 2]);
        assert!(range_query_candidates([0.; 3], 5., QueryKind::Collect).is_some());
        assert_eq!(range_order(), [7, 8, 9]);
        open_sight();
        follows("untouched", true, &[]);
        // An undo puts the object back where it was in the order.
        let suspended = tool_edit::suspend(8);
        follows("taken out by an edit", true, &[8]);
        assert_eq!(range_order(), [7, 9]);
        tool_edit::restore_suspended(suspended);
        follows("undone", true, &[8]);
        assert_eq!(range_order(), [7, 8, 9]);
        set_object_rotation(8, 0.75);
        follows("turned", true, &[8]);
        set_object_position(9, [9., 5., 6.]);
        follows("moved", true, &[9]);
        assert_eq!(crate::slots::attach_to_slot(8, 9, 45, 0, 0), 0);
        follows("attached", true, &[8]);
        set_object_position(9, [11., 5., 6.]);
        follows("moved with an attached object", true, &[8, 9]);
        set_object_hidden(9, u32::MAX);
        follows("hidden", true, &[9]);
        set_object_hidden(9, 0);
        follows("shown", true, &[9]);
        let species = SavedSpatialShape::Species(SpeciesBox {
            centre: [0., 0.4, 0.],
            half: [0.2, 0.4, 0.6],
        });
        assert_eq!(set_spatial_shape(9, species), 1);
        follows("another body", true, &[9]);
        edit(&|reader| {
            let second = model(0x7118);
            reader.world.set_model_source(8, second, Some(second));
        });
        follows("another model", true, &[8]);
        assert_eq!(detach_from_parent(8), 1);
        assert_range_follows("detached in place", true, &[]);
        // A sight body also has the lot and level of its object's Location,
        // which a detached object takes from where it stands.
        assert_sight_follows("detached in place", true, &[8]);
        edit(&|reader| reader.world.advance_material_blends(0.1));
        follows("drawing only", true, &[]);
        // A change that names no object, such as an edit of a lot.
        edit(&|reader| reader.query_revision += 1);
        follows("unnamed", false, &[]);
        assert!(destroy_saved(8).unwrap().is_some());
        follows("destroyed", true, &[8]);
    });
}

fn with_lot(run: impl FnOnce(&Package)) {
    with_lot_frame([0., 5., 0., 0.], run);
}

fn with_lot_frame(frame: [f32; 4], run: impl FnOnce(&Package)) {
    with_lot_kind(frame, false, run)
}

fn with_lot_kind(frame: [f32; 4], houseboat: bool, run: impl FnOnce(&Package)) {
    with_lot_scene(frame, houseboat, &Scene::default(), run)
}

/// Changes to the standard lot fixture.
struct Scene<'a> {
    /// World position of the Sim (GUID 7).
    sim: [f32; 3],
    /// Where the frame of the Sim's group was when its pose was stored.
    sim_origin: [f32; 3],
    /// How the Sim is turned.
    sim_rotation: [f32; 4],
    /// The lot's saved modular stairs resource.
    stairs: Option<&'a [u8]>,
    /// A resource the save package lacks.
    missing: Option<Tgi>,
    /// The whole lot lies under a routing shape of this selector.
    cover: Option<i8>,
    /// Resources the save package has instead of the standard ones.
    replaced: Vec<(Tgi, Vec<u8>)>,
    /// The Sims have a Physics component.
    physics: bool,
    /// The furniture has a script, a Model and a Physics component.
    furniture_body: bool,
    /// The furniture has a saved routing shape on floor 0: an area on tile
    /// (1, 0) and the step of a stair on tile (0, 0).
    generated: bool,
    /// No routing shape covers a cell. Shapes that arrive in play split the
    /// tree, which the coarse leaf of the standard ones does not allow.
    /// GUIDs 11 and 12 are saved objects without a shape, and the model
    /// of 12 cannot be read.
    unshaped: bool,
    /// Level -1 with a basement and a pool, and the routing shapes on it.
    basement: bool,
    /// Level of the furniture (GUID 8).
    furniture_level: i32,
}

impl Default for Scene<'_> {
    fn default() -> Self {
        Self {
            sim: [8., 5., 6.],
            sim_origin: [0.; 3],
            sim_rotation: [0., 0., 0., 1.],
            stairs: None,
            missing: None,
            cover: None,
            replaced: Vec::new(),
            physics: false,
            furniture_body: false,
            generated: false,
            unshaped: false,
            basement: false,
            furniture_level: 0,
        }
    }
}

fn with_lot_scene(frame: [f32; 4], houseboat: bool, scene: &Scene, run: impl FnOnce(&Package)) {
    use crate::{footprints::FootprintState, saved_native_reader::footprints::ObjectFootprint};
    use oh_formats::footprint::{Area, Footprint};
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // The callback stays set for the whole process, so an earlier test must
    // not leave its answer to this one.
    *OVERLAP_ANSWER.lock().unwrap() = (0, Vec::new());
    let (package, lot) = package(frame, houseboat, scene);
    let _resources = mount_saved_world(package.clone(), None, None).unwrap();
    let mut routing = routing_fixture(7, false);
    let (terrain, heights) = crate::saved_native_reader::routes::direct_test::flat_ground();
    routing.terrain =
        crate::route_search::height::terrain::Terrain::read(&terrain, &terrain, &heights).unwrap();
    routing.heightmap = heights;
    routing.extents = Some([0., 0., 16., 16.]);
    routing.sea_level = Some(0.);
    routing.lots.push(lot);
    routing.portal_locks.insert(LOT, false);
    if scene.generated {
        let mut key = lot::floors::floor_mask_key(LOT);
        (key.type_id, key.group) = (types::LOT_LOCATION, 0);
        let entry = package.entries().iter().find(|e| e.tgi == key).unwrap();
        routing.lots.clear();
        routing.add_lot(&package.read(entry).unwrap()).unwrap();
        routing.lots.clear();
        routing.lots.push(lot);
    }
    let sim = NativeObjectState {
        guid: 7,
        group: 2,
        group_origin: scene.sim_origin,
        group_heading: 0.,
        destination_frame: Some(NativeGroupFrame::default()),
        spatial: NativeSpatialComponents {
            query_visible: true,
            sim: true,
            model: true,
            steering: true,
            physics_visible_for_los: scene.physics.then_some(true),
            ..Default::default()
        },
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: Some(DEFINITION),
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: Some(1),
        transform: Some(NativeTransform {
            position: [0, 1, 2].map(|i| scene.sim[i] + scene.sim_origin[i]),
            rotation: scene.sim_rotation,
            parent: None,
        }),
        location: Some(NativeLocation {
            flags: 0,
            x: scene.sim[0],
            z: scene.sim[2],
            level: i32::MAX,
        }),
    };
    let furniture = NativeObjectState {
        guid: 8,
        group_origin: [0.; 3],
        group: LOT,
        spatial: NativeSpatialComponents {
            footprint: true,
            model: scene.furniture_body,
            query_visible: scene.furniture_body,
            physics_visible_for_los: scene.furniture_body.then_some(true),
            ..Default::default()
        },
        catalog: None,
        managed_record: scene.furniture_body.then_some(1),
        location: Some(NativeLocation {
            flags: 0,
            x: 1.,
            z: 0.,
            level: scene.furniture_level,
        }),
        transform: Some(NativeTransform {
            position: [1., 0., 0.],
            ..sim.transform.unwrap()
        }),
        ..sim.clone()
    };
    let owner = NativeObjectState {
        guid: 9,
        slot_resource: Some(SLOTS),
        spatial: NativeSpatialComponents {
            slots: true,
            footprint: true,
            ..sim.spatial
        },
        ..sim.clone()
    };
    let effect = NativeObjectState {
        guid: 10,
        catalog: Some(Tgi {
            type_id: oh_world::native_objects::effect::EFFECT_OBJECT,
            ..DEFINITION
        }),
        spatial: NativeSpatialComponents {
            effect: true,
            ..Default::default()
        },
        managed_record: None,
        transform: Some(NativeTransform {
            parent: Some(oh_world::native_objects::NativeParent {
                guid: owner.guid,
                slot_hash: 45,
                flags: [0; 2],
            }),
            ..sim.transform.unwrap()
        }),
        ..sim.clone()
    };
    let mut objects = vec![sim, furniture, owner, effect];
    if scene.unshaped {
        // A saved object on the lot without a saved routing shape.
        objects.push(NativeObjectState {
            guid: 11,
            managed_record: Some(2),
            ..objects[1].clone()
        });
        let mut unreadable = objects[4].clone();
        unreadable.guid = 12;
        unreadable.spatial.model = true;
        unreadable.visual = Some(Tgi {
            type_id: types::MODL,
            group: 0,
            instance: 0xDEAD,
        });
        objects.push(unreadable);
    }
    let _mount = SavedNativeReader::mount(
        NativeObjects::from_saved(objects).unwrap(),
        [],
        vec![],
        2,
        vec![],
        Default::default(),
        Some(routing),
    )
    .unwrap();
    let area = |name, flags, intersection, x| Area {
        name,
        priority: 0,
        flags,
        intersection,
        surface_type: 1,
        extra_mask: None,
        surface_attributes: 0,
        level_offset: 0,
        height: None,
        bounds: [x, 0.3, x + 0.1, 0.6],
        points: vec![[x, 0.3], [x + 0.1, 0.3], [x + 0.1, 0.6], [x, 0.6]],
    };
    let resource = Footprint {
        version: 6,
        areas: vec![
            area(1, 1, 0, 0.05),
            area(2, 1, 4, 0.45),
            area(3, 1, 0, 0.45),
        ],
        slots: vec![],
    };
    let state = FootprintState::created([None; 2], [Some(&resource), None]).unwrap();
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .footprints
        .insert(8, ObjectFootprint::Loaded(state));
    run(&package);
}

fn model_request(key: Tgi) -> mounted::Request {
    footprint_request(key, None)
}

/// A created object, with the Footprint component when it has resource keys.
fn footprint_request(key: Tgi, footprint: Option<[Option<Tgi>; 2]>) -> mounted::Request {
    component_request(key, footprint, true)
}

/// As [`footprint_request`], with or without the Model component.
fn component_request(
    key: Tgi,
    footprint: Option<[Option<Tgi>; 2]>,
    model: bool,
) -> mounted::Request {
    use crate::saved_native_reader::{
        add_object_to_managers, publish_object, stage_object, DETACHED_POSITION,
    };
    use oh_world::native_objects::appearance::Appearance;
    let object = stage_object(
        key,
        None,
        None,
        footprint,
        true,
        Appearance::from_catalog(model, true),
    )
    .unwrap();
    assert!(publish_object(object));
    assert_eq!(
        add_object_to_managers(object.guid, 0, DETACHED_POSITION, [0., 0., 1.]),
        1
    );
    let mut query = request();
    query.object = object.guid;
    query.flags = 0x5c0;
    query.lot.facings = 255;
    query
}

#[test]
fn a_sim_with_empty_placement_lists_and_an_attached_effect_still_tests_the_octagon() {
    use crate::{footprints::SavedFootprint, saved_native_reader::footprints::ObjectFootprint};
    with_lot(|package| {
        let search = |flags| {
            let mut query = request();
            query.object = 9;
            query.flags = flags;
            mounted::find(query, Some(package), |_, _| Ok(true))
        };
        // Missing component data must not silently select the fallback.
        assert_eq!(search(0), Err(Unsupported));
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.footprints.insert(
                9,
                ObjectFootprint::Saved(SavedFootprint {
                    registered: true,
                    angle: Some(0.),
                    resources: [None; 2],
                    states: Default::default(),
                }),
            );
        }
        assert_eq!(search(2), Ok(Some(([1.5, 5., 1.5], 0.))));
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let Some(ObjectFootprint::Loaded(furniture)) = reader.footprints.get_mut(&8) else {
                unreachable!()
            };
            assert!(furniture.enable(3, true));
            let active = furniture.clone();
            reader.footprints.insert(9, ObjectFootprint::Loaded(active));
        }
        // An active area takes the place of the octagon.
        assert_ne!(search(0), Ok(Some(([1.5, 5., 1.5], 0.))));
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let Some(ObjectFootprint::Loaded(owner)) = reader.footprints.get_mut(&9) else {
                unreachable!()
            };
            assert!(owner.enable(3, false));
        }
        assert_eq!(search(0), Ok(Some(([1.5, 5., 1.5], 0.))));
        // With routing required, furniture blocks the first reachable centre.
        assert_eq!(search(0x10), Ok(Some(([0.5, 5., 0.5], 0.))));
    });
}

#[test]
fn placement_tests_the_whole_outline_and_only_ignores_named_obstacles() {
    use crate::saved_native_reader::footprints::ObjectFootprint;
    with_lot(|package| {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let Some(ObjectFootprint::Loaded(furniture)) = reader.footprints.get_mut(&8) else {
            unreachable!()
        };
        assert!(furniture.enable(3, true));
        let world = super::SavedSearchWorld::for_lot_queries(
            reader,
            package,
            &reader.routes.cache,
            &|_, _| None,
        )
        .unwrap();
        let subject = super::PlacementSubject::new(reader, 7, 0).unwrap();
        let fits = |local, ignored| {
            subject.can_place(
                &world,
                super::PlacementTest {
                    lot: LOT,
                    local,
                    angle: 0.,
                    options: 0,
                    height: 0.,
                    ignored,
                },
            )
        };
        assert_eq!(fits([1.5, 0.5], &[9]), Ok(false));
        assert_eq!(fits([1.5, 0.5], &[8]), Ok(true));
        // The neighbouring floor hole starts at X = 2.
        assert_eq!(fits([1.75, 0.5], &[8]), Ok(true));
        assert_eq!(fits([1.76, 0.5], &[8]), Ok(false));
        assert_eq!(fits([0.25, 0.5], &[]), Ok(true));
        assert_eq!(fits([0.24, 0.5], &[]), Ok(false));
    });
}

#[test]
fn a_rotated_platform_lifts_the_answer_only_after_validation() {
    use crate::route_search::world::SavedSearchWorld;
    with_lot_frame([10.25, 5., 27.75, 0.25], |package| {
        {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let world = SavedSearchWorld::for_lot_queries(
                reader,
                package,
                &reader.routes.cache,
                &|_, _| None,
            )
            .unwrap();
            world.lot(LOT).unwrap().deck.cache_kind(41, Some(5));
        }
        let mut query = model_request(FREE_MODEL);
        // The world centre of (3, 2) with the translation applied before
        // the sine terms. Summing the rotated axes first shifts X by one ULP.
        query.start = [14.259704, 5., 29.306368];
        query.lot.facings = 1;
        let answer = mounted::find(query, Some(package), |point, angle| {
            assert_eq!(point, [14.259704, 5., 29.306368]);
            assert_eq!(angle, 0.);
            Ok(true)
        });
        assert_eq!(answer, Ok(Some(([14.259704, 5.1875, 29.306368], 0.25))));
    });
}

#[test]
fn houseboat_direct_search_uses_the_stationary_frame_and_only_the_inner_tiles() {
    // The stationary lot is outside the world's main 16 x 16 terrain.
    with_lot_kind([8., 3., 24., 0.], true, |package| {
        let mut query = request();
        query.flags = 2 | 0x8_0000;
        query.start = [8.25, 3., 24.25];
        query.lot.room = 9;
        query.lot.platform = 17;
        assert_eq!(
            mounted::find(query, Some(package), |_, _| Ok(true)),
            Ok(Some(([10.5, 3., 26.5], 0.)))
        );
        let mut model = model_request(FREE_MODEL);
        model.start = [8.25, 3., 24.25];
        model.lot.facings = 1;
        model.radius = 10.;
        let mut points = Vec::new();
        let answer = mounted::find(model, Some(package), |[x, _, z], _| {
            points.push([x as i32 - 8, z as i32 - 24]);
            Ok(false)
        });
        assert_eq!(answer, Ok(None));
        assert_eq!(points[0], [2, 2]);
        points.sort_unstable();
        // One diagonal wall occupies tile (2, 1). The model has no contour.
        assert_eq!(
            points,
            [[1, 1], [1, 2], [2, 2], [3, 1], [3, 2], [4, 1], [4, 2]]
        );
    });
}

#[test]
#[allow(unsafe_code)]
fn a_houseboat_pose_requires_the_covered_sectors_without_moving_the_anchor() {
    use crate::saved_native_reader::placement_pqi;
    use std::ptr::null;

    with_lot_kind([0., 5., 0., 0.], true, |_| {
        let rotation = [0_f32, 0., 0., 1.];
        let at = |x, z| {
            let point = [x, 5_f32, z];
            unsafe {
                placement_pqi::test(
                    7,
                    0,
                    null(),
                    point.as_ptr().cast(),
                    rotation.as_ptr().cast(),
                )
            }
        };
        // Tangency is allowed. One centimetre farther crosses the unbuilt rim.
        assert_eq!(at(1.25, 1.5), 1);
        assert_eq!(at(1.24, 1.5), 0);
        assert_eq!(at(0.5, 1.5), 0);
        assert_eq!(at(4.5, 1.5), 0);
        assert_eq!(at(4.5, 2.5), 1);
        assert!(READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .unimplemented
            .is_empty());
    });
}

#[test]
fn crossing_a_houseboat_keeps_the_world_sequence() {
    with_lot_kind([6., 1., 8., 0.], true, |package| {
        let collect = |world_only| {
            let mut query = request();
            query.start = [5.75, 20., 9.25];
            query.flags = 0;
            query.radius = 2.;
            query.world_only = world_only;
            let mut seen = Vec::new();
            assert_eq!(
                mounted::find(query, Some(package), |point, _| {
                    seen.push(point);
                    Ok(false)
                }),
                Ok(None)
            );
            seen
        };
        let points = collect(false);
        assert!(points.contains(&[6.75, 1., 9.25]));
        assert_eq!(points, collect(true));
    });
}

#[test]
fn world_rejection_searches_the_crossed_lot_before_the_next_world_step() {
    with_lot_frame([6., 1., 8., 0.], |package| {
        let mut query = request();
        query.start = [5.75, 20., 9.25];
        query.flags = 0;
        query.radius = 2.;
        let mut seen = Vec::new();
        let result = mounted::find(query, Some(package), |point, _| {
            assert!(READERS.try_lock().is_ok());
            seen.push(point);
            Ok(point[0].fract() == 0.5)
        });
        assert_eq!(
            seen,
            [[5.75, 1., 9.25], [6.75, 1., 9.25], [7.5, 1., 9.5]],
            "{result:?}",
        );
        assert_eq!(result.unwrap().unwrap().0, seen[2]);
    });
}

#[test]
fn a_crossing_keeps_the_original_radius_and_exhausts_each_lot_once() {
    with_lot_frame([6., 1., 8., 0.], |package| {
        let collect = |world_only, radius| {
            let mut query = request();
            query.start = [5.75, 20., 9.25];
            query.flags = 0;
            query.radius = radius;
            query.world_only = world_only;
            let mut seen = Vec::new();
            let result = mounted::find(query, Some(package), |point, _| {
                assert!(READERS.try_lock().is_ok());
                seen.push(point);
                Ok(false)
            });
            assert_eq!(result, Ok(None));
            seen
        };
        let only = collect(true, 2.);
        let all = collect(false, 2.);
        let is_world = |p: &&[f32; 3]| p[0].fract() == 0.75;
        assert_eq!(only.len(), 13);
        assert_eq!(
            all.iter().filter(is_world).copied().collect::<Vec<_>>(),
            only
        );
        let lot = all
            .iter()
            .filter(|p| !is_world(p))
            .copied()
            .collect::<Vec<_>>();
        assert!(!lot.is_empty());
        assert_eq!(all[2..2 + lot.len()], lot);
        for (i, p) in lot.iter().enumerate() {
            assert!(!lot[..i].contains(p));
        }
        // The first tile is 1.27 m from the original center, but just 0.35 m
        // from the crossing. A radius of 1 m excludes it.
        let narrow = collect(false, 1.);
        assert!(!narrow.contains(&[7.5, 1., 9.5]));
        assert!(narrow.contains(&[6.5, 1., 9.5]));
    });
}

#[test]
fn a_world_hit_and_a_callback_error_both_preempt_lot_probes() {
    with_lot_frame([6., 1., 8., 0.], |package| {
        for error in [false, true] {
            let mut query = request();
            query.start = [5.75, 1., 9.25];
            query.flags = 0;
            // Any lot probe would stop here as unsupported.
            query.lot.facings = 0x100;
            let mut calls = 0;
            let result = mounted::find(query, Some(package), |[x, _, _], _| {
                calls += 1;
                if x < 6. {
                    Ok(false)
                } else if error {
                    Err(Unsupported)
                } else {
                    Ok(true)
                }
            });
            assert_eq!(calls, 2);
            if error {
                assert_eq!(result, Err(Unsupported));
            } else {
                assert_eq!(result.unwrap().unwrap().0, [6.75, 1., 9.25]);
            }
        }
    });
}

#[test]
fn a_model_without_a_footprint_does_not_inherit_the_sim_outline() {
    with_lot(|package| {
        let query = model_request(FREE_MODEL);
        let mut calls = Vec::new();
        let answer = mounted::find(query, Some(package), |point, angle| {
            assert!(READERS.try_lock().is_ok());
            calls.push((point, angle));
            Ok(calls.len() == 2)
        })
        .unwrap();
        // The first tile contains furniture. A diagonal wall rejects the
        // next one. The third tile lacks a floor mask but still has a height.
        assert_eq!(calls[0].0, [1.5, 5., 1.5]);
        assert_eq!(calls[1].0, [2.5, 5., 0.5]);
        assert_eq!(answer, Some(calls[1]));
        assert!(calls
            .iter()
            .all(|(_, angle)| (0..8).any(|i| *angle == i as f32 * mounted::angle_step())));
    });
}

#[test]
fn a_catalog_model_without_placement_areas_still_tests_the_tile_and_route_centre() {
    with_lot(|package| {
        let place = |key, flags| {
            let mut query = model_request(key);
            query.flags = flags;
            mounted::find(query, Some(package), |_, _| Ok(true))
                .map(|result| result.map(|(point, _)| point))
        };
        // The first centre is blocked on the route grid, the next tile
        // has a diagonal wall, and the third has no supporting Sim floor.
        assert_eq!(place(MOVABLE_MODEL, 0x14), Ok(Some([2.5, 5., 0.5])));
        assert_eq!(place(MOVABLE_MODEL, 4), Ok(Some([1.5, 5., 1.5])));
        // Without an area of its own no wall is asked for.
        assert_eq!(place(WALL_MODEL, 0x14), Ok(Some([2.5, 5., 0.5])));
    });
}

#[test]
fn catalog_rules_without_a_footprint_hold_on_upper_storeys() {
    with_lot(|_| {
        let [model, plain, scrap, storey, keyed, wall] = [
            MOVABLE_MODEL,
            FREE_MODEL,
            SCRAP_MODEL,
            STOREY_MODEL,
            LEVEL_KEY_MODEL,
            WALL_MODEL,
        ]
        .map(|key| model_request(key).object);
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let accepts = |id, level| super::PlacementSubject::new(reader, id, level).is_ok();
        for level in [-2, -1, 0, 1, 2] {
            assert!(accepts(model, level), "{level}");
            assert!(accepts(plain, level), "{level}");
            assert!(accepts(scrap, level), "{level}");
            assert!(accepts(wall, level), "{level}");
        }
        // The storey below is checked above the ground floor.
        assert!(accepts(storey, 0) && accepts(storey, -1));
        assert!(!accepts(storey, 1));
        assert!(!accepts(storey, 2));
        // The extra key matters on level 1 only.
        assert!(accepts(keyed, 0) && accepts(keyed, -1));
        assert!(!accepts(keyed, 1));
        assert!(accepts(keyed, 2));
    });
}

#[test]
fn a_steered_model_follows_the_ordinary_model_rules() {
    with_lot(|_| {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let sim = reader
            .world
            .handle_for_guid(7)
            .and_then(|h| reader.world.get(h))
            .unwrap();
        let object = |catalog, spatial| NativeObjectState {
            guid: 40,
            catalog: Some(catalog),
            spatial,
            ..sim.clone()
        };
        let steered = NativeSpatialComponents {
            model: true,
            steering: true,
            steering_kind: 2,
            ..Default::default()
        };
        let check = |catalog, spatial, level| {
            crate::saved_native_reader::placement::subject::ordinary_subject(
                &object(catalog, spatial),
                level,
            )
        };
        // The lot test reads Steering only to waive the building zone check.
        assert_eq!(check(FREE_MODEL, steered, 1), Ok(()));
        assert_eq!(check(MOVABLE_MODEL, steered, 0), Ok(()));
        assert_eq!(check(MOVABLE_MODEL, steered, 1), Ok(()));
        assert_eq!(check(WALL_MODEL, steered, 1), Err(Unsupported));
        // Neither a missing model nor an effect changes that.
        let bare = [
            NativeSpatialComponents {
                model: false,
                ..steered
            },
            NativeSpatialComponents {
                effect: true,
                ..steered
            },
        ];
        for spatial in bare {
            assert_eq!(check(FREE_MODEL, spatial, 0), Ok(()));
        }
    });
}

#[test]
fn a_room_of_definition_three_is_not_enough_for_a_platform() {
    with_lot(|_| {
        for point in [[0.5, 5., 0.5], [6., 5., 4.], [7., 5., 4.]] {
            assert_eq!(super::super::is_on_platform(point), 0);
        }
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        assert!(!reader.unimplemented.contains_key("World_IsOnPlatformImpl"));
    });
}

#[test]
fn skip_route_obstacle_diagonal_wall_and_floor_hole_before_validation() {
    with_lot(|package| {
        let mut calls = vec![];
        let result = mounted::find(request(), Some(package), |point, angle| {
            assert!(READERS.try_lock().is_ok());
            calls.push((point, angle));
            Ok(calls.len() == 2)
        });
        assert_eq!(result, Ok(Some(([0.5, 5., 0.5], 0.))));
        assert_eq!(calls, [([1.5, 5., 0.5], 0.), ([0.5, 5., 0.5], 0.)]);
    });
}

/// The line of a search whose places the script rejects, after its inputs.
fn why_not(package: &Package, query: &mounted::Request) -> String {
    let log = super::SearchLog::default();
    let found = mounted::search(query, Some(package), &log, |_, _| Ok(false));
    let line = log.line(query, &found);
    line[line.find(" lot=").unwrap() + 1..].to_owned()
}

/// A diver that could not come up and the horses of Appaloosa Plains stayed
/// hidden because these rules said nothing.
#[test]
fn a_search_without_a_place_names_what_rejected_each_candidate() {
    crate::route_search::height::foundation::TEST_KINDS
        .with(|kinds| kinds.borrow_mut().insert(41, 5));
    with_lot(|package| {
        let mut query = request();
        query.radius = f32::MAX;
        let every = |query: &mounted::Request| {
            let line = why_not(package, query);
            let number = |word: &str| word.split_once('=').unwrap().1.parse::<u32>().unwrap();
            let mut words = line.split(' ').skip(2);
            let tried = number(words.next().unwrap());
            assert_eq!(words.next(), Some("result=none"));
            assert_eq!(words.map(number).sum::<u32>(), tried, "{line}");
            line
        };
        assert_eq!(
every(&query),
"lot=0000000000000049 level=0 candidates=24 result=none script=20 subject_no_floor=1 subject_no_route=1 tile_centre_blocked=1 tile_diagonal_wall=1"
);
        query.flags = 0;
        assert_eq!(
every(&query),
"lot=0000000000000049 level=0 candidates=24 result=none script=22 subject_no_floor=1 tile_diagonal_wall=1"
);
        query.lot.room = 13;
        assert_eq!(
every(&query),
"lot=0000000000000049 level=0 candidates=24 result=none tile_diagonal_wall=1 tile_other_room=23"
);
        // The room of the start is another one.
        query.flags = 2;
        assert_eq!(
            why_not(package, &query),
            "lot=0000000000000049 level=none candidates=0 result=none lot_start_room=1"
        );
        (query.flags, query.lot.facings) = (0, 0x100);
        assert_eq!(
            why_not(package, &query),
            "lot=0000000000000049 level=none candidates=0 result=refused refusal=lot_options"
        );
        query.object = 12345;
        assert_eq!(
            why_not(package, &query),
            "lot=none level=none candidates=0 result=none object_missing=1"
        );
    });
    with_lot_frame([6., 1., 8., 0.], |package| {
        let mut query = request();
        query.start = [5.75, 20., 9.25];
        (query.flags, query.radius) = (0, 2.);
        assert_eq!(
            why_not(package, &query),
            "lot=none level=none candidates=20 result=none script=20"
        );
        (query.flags, query.world_only) = (0x10, true);
        assert_eq!(
            why_not(package, &query),
            "lot=none level=none candidates=13 result=none script=13"
        );
    });
}

#[test]
fn an_occupied_tile_and_an_occupied_outline_have_names_of_their_own() {
    use crate::saved_native_reader::footprints::ObjectFootprint;
    with_lot(|package| {
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let Some(ObjectFootprint::Loaded(state)) = reader.footprints.get_mut(&8) else {
                unreachable!()
            };
            // A placement area without the routing bit on tile (1, 0).
            assert!(state.enable(3, true));
        }
        let mut query = request();
        for (flags, name) in [
            (super::CHECK_TILE, "tile_occupied"),
            (0, "subject_occupied"),
        ] {
            query.flags = flags;
            let line = why_not(package, &query);
            assert!(line.contains(&format!(" {name}=")), "{line}");
            assert_eq!(line.matches("occupied=").count(), 1, "{line}");
        }
    });
}

#[test]
fn mismatched_anchor_and_unsupported_queries_have_different_outcomes() {
    with_lot(|package| {
        let mut query = request();
        query.object = 8;
        assert_eq!(
            mounted::find(query, Some(package), |_, _| unreachable!()),
            Err(Unsupported)
        );
        let mut query = request();
        query.flags |= 2;
        query.lot.room = 13;
        assert_eq!(
            mounted::find(query, Some(package), |_, _| unreachable!()),
            Ok(None)
        );
        let mut query = request();
        query.lot.facings = 0x100;
        assert_eq!(
            mounted::find(query, Some(package), |_, _| unreachable!()),
            Err(Unsupported)
        );
    });
}

#[test]
fn custom_depth_on_a_lot_tests_the_floor_and_keeps_its_height() {
    with_lot(|package| {
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .routing
            .as_mut()
            .unwrap()
            .sea_level = Some(6.);
        let place = |sea, range| {
            let mut query = request();
            query.start = [1., 5., 1.];
            query.radius = 0.;
            query.flags = super::depth::CUSTOM | sea;
            query.lot.depth = range;
            mounted::find(query, Some(package), |_, _| Ok(true))
        };
        assert_eq!(place(super::IN_SEA, [0., 1.]), Ok(None));
        assert_eq!(
            place(super::IN_SEA, [1., 2.]),
            Ok(Some(([1.5, 5., 1.5], 0.)))
        );
        // Without AllowInSea the sea is no ground.
        assert_eq!(place(0, [1., 2.]), Ok(None));
    });
}

#[test]
fn a_traversable_centre_can_still_block_the_placement_outline() {
    with_lot(|package| {
        let search = |flags| {
            let mut query = request();
            query.start = [4., 5., 2.];
            query.radius = 0.;
            query.flags = flags;
            mounted::find(query, Some(package), |_, _| Ok(true))
        };
        assert_eq!(search(4), Ok(Some(([4.5, 5., 2.5], 0.))));
        assert_eq!(search(0x14), Ok(None));
    });
}

#[test]
fn one_exempt_area_relaxes_the_tile_test_but_not_the_other_areas_at_the_centre() {
    use crate::saved_native_reader::footprints::ObjectFootprint;
    with_lot(|package| {
        let enable = |name| {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let Some(ObjectFootprint::Loaded(state)) = reader.footprints.get_mut(&8) else {
                unreachable!()
            };
            assert!(state.enable(name, true));
        };
        let first = || {
            mounted::find(request(), Some(package), |_, _| Ok(true))
                .unwrap()
                .unwrap()
                .0
        };
        enable(1);
        assert_eq!(first(), [0.5, 5., 0.5]);
        enable(2);
        assert_eq!(first(), [1.5, 5., 0.5]);
        enable(3);
        assert_eq!(first(), [0.5, 5., 0.5]);
    });
}

#[test]
#[allow(unsafe_code)]
fn placement_pqi_tests_the_supplied_pose_and_only_skips_matching_guids() {
    use crate::footprints::SavedFootprint;
    use crate::saved_native_reader::{footprints::ObjectFootprint, placement_pqi};
    use std::ptr::null;

    with_lot(|_| {
        // The Sim has an attached effect and a footprint component with no areas.
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .footprints
            .insert(
                9,
                ObjectFootprint::Saved(SavedFootprint {
                    registered: true,
                    angle: Some(0.),
                    resources: [None; 2],
                    states: Default::default(),
                }),
            );
        let at = |point: [f32; 3], ignored: Option<u64>| {
            let mut ids = 1_i32.to_ne_bytes().to_vec();
            ids.extend(ignored.unwrap_or_default().to_ne_bytes());
            let rotation = [0_f32, 0., 0., 1.];
            let list = if ignored.is_some() {
                ids.as_ptr().cast()
            } else {
                null()
            };
            unsafe {
                placement_pqi::test(9, 0, list, point.as_ptr().cast(), rotation.as_ptr().cast())
            }
        };
        let spot = [1.5, 5., 0.5];
        assert_eq!(at(spot, None), 1);
        // The adjacent tile has no floor. A search for another spot would succeed.
        assert_eq!(at([2.5, 5., 0.5], None), 0);
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let Some(ObjectFootprint::Loaded(state)) = reader.footprints.get_mut(&8) else {
                unreachable!()
            };
            assert!(state.enable(3, true));
        }
        assert_eq!(at(spot, None), 0);
        assert_eq!(at(spot, Some((1 << 40) | 8)), 0);
        assert_eq!(at(spot, Some(8)), 1);
        let supported = READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .unimplemented
            .is_empty();
        assert!(supported);
    });
}

#[test]
#[allow(unsafe_code)]
fn automation_placement_borrows_exclusions_and_keeps_success_outputs() {
    use crate::native::safearray;
    use crate::saved_native_reader::{footprints::ObjectFootprint, placement_pqi};
    use std::{
        ffi::c_void,
        ptr::{addr_of_mut, null_mut},
    };

    with_lot(|_| {
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let Some(ObjectFootprint::Loaded(obstacle)) = reader.footprints.get_mut(&8) else {
                unreachable!()
            };
            assert!(obstacle.enable(3, true));
        }
        let point = [1.5_f32, 5., 0.5];
        let rotation = [0_f32, 0., 0., 1.];
        let mut count = u32::MAX;
        let mut kinds = null_mut::<c_void>();
        let mut owners = null_mut::<c_void>();
        let n = addr_of_mut!(count).cast();
        let k = addr_of_mut!(kinds).cast();
        let o = addr_of_mut!(owners).cast();
        // SAFETY: all three output slots stay initialized and live until the
        // final call, and the caller releases each surviving descriptor.
        let test = |ignored| unsafe {
            placement_pqi::diagnose_automation(
                "World_TestObjectPlacementPQEI",
                7,
                0,
                ignored,
                point.as_ptr().cast(),
                rotation.as_ptr().cast(),
                placement_pqi::errors::Outputs::new(1, n, k, o, false),
            )
        };
        assert_eq!(test(null_mut()), 0);
        assert_eq!(count, 1);
        let previous = (kinds, owners);
        let ignored = safearray::allocate(&[8_u64]).unwrap();
        count = 42;
        assert_eq!(test(ignored), 1);
        assert_eq!(count, 42);
        assert_eq!((kinds, owners), previous);
        unsafe {
            assert_eq!(safearray::read::<u64>(kinds), Some(Some(vec![0x11])));
            assert_eq!(safearray::read::<u64>(owners), Some(Some(vec![8])));
            assert_eq!(safearray::read::<u64>(ignored), Some(Some(vec![8])));
            for descriptor in [kinds, owners, ignored] {
                safearray::destroy(descriptor);
            }
        }
    });
}

#[test]
#[allow(unsafe_code)]
fn placement_pqi_checks_the_supplied_outline_without_searching_for_a_clear_tile() {
    use crate::saved_native_reader::placement_pqi;
    use std::ptr::null;

    with_lot(|_| {
        let model = model_request(MOVABLE_MODEL).object;
        let at = |object, flags, point: [f32; 3]| {
            let rotation = [0_f32, 0., 0., 1.];
            unsafe {
                placement_pqi::test(
                    object,
                    flags,
                    null(),
                    point.as_ptr().cast(),
                    rotation.as_ptr().cast(),
                )
            }
        };
        // The edge of the octagon intersects a route blocker. Its centre is clear.
        let edge = [4.5, 5., 2.5];
        assert_eq!(at(7, 0, edge), 1);
        assert_eq!(at(7, 0x10, edge), 0);
        assert_eq!(at(7, 0x10, [0.5, 5., 0.5]), 1);
        // A plain model has no outline. Only the tile search probes the centre.
        assert_eq!(at(model, 0x10, [1.5, 5., 1.5]), 1);
        let readers = READERS.lock().unwrap();
        assert!(readers.active.as_ref().unwrap().unimplemented.is_empty());
    });
}

fn refused_steps() -> Vec<crate::saved_native_reader::placement::Step> {
    crate::saved_native_reader::placement::STEPS.with(|steps| steps.take())
}

#[test]
fn every_search_step_names_its_refusal_once() {
    use crate::saved_native_reader::placement::Step;
    use std::collections::HashSet;

    refused_steps();
    let about = || "object=F000000000008C50 flags=0x56 candidates=3".to_owned();
    let mut names = HashSet::new();
    for &step in Step::ALL {
        // The line is only built for a refusal.
        assert!(step.named(Ok(1), || unreachable!()).is_ok());
        assert!(step.named::<u8>(Err(Unsupported), about).is_err());
        let name = step.name();
        assert!(name.starts_with("search_"));
        assert!(names.insert(name), "{name} names two steps");
    }
    assert_eq!(refused_steps(), Step::ALL);
    // A covering step stays silent when a rule inside named the refusal.
    let inner = || Step::LotFloor.named::<u8>(Err(Unsupported), about);
    assert!(Step::LotContour.covering(inner, about).is_err());
    assert_eq!(refused_steps(), [Step::LotFloor]);
    assert!(Step::LotContour
        .covering::<u8>(|| Err(Unsupported), about)
        .is_err());
    assert_eq!(refused_steps(), [Step::LotContour]);
}

#[test]
fn a_refusal_inside_the_lot_search_is_recorded_under_its_step() {
    use crate::saved_native_reader::placement::Step;

    with_lot(|package| {
        refused_steps();
        let query = model_request(MOVABLE_MODEL);
        // The validator refuses the first tile the search offers.
        let found = mounted::find(query, Some(package), |_, _| Err(Unsupported));
        assert_eq!(found, Err(Unsupported));
        assert_eq!(refused_steps(), [Step::LotValidator]);
        // Without the save package the search stops before its first step.
        assert_eq!(
            mounted::find(request(), None, |_, _| Ok(true)),
            Err(Unsupported)
        );
        assert_eq!(refused_steps(), [Step::WorldPackage]);
    });
}

#[test]
fn a_refusal_of_the_world_walk_or_a_crossed_lot_is_recorded_under_the_innermost_step() {
    use crate::saved_native_reader::placement::{Step, REFUSED};

    with_lot_frame([6., 1., 8., 0.], |package| {
        let walk = |world_only, facings, refuse_lot: bool| {
            let mut query = request();
            query.start = [5.75, 20., 9.25];
            query.flags = 0;
            query.radius = 2.;
            query.world_only = world_only;
            query.lot.facings = facings;
            refused_steps();
            REFUSED.with(|refused| refused.borrow_mut().take());
            let found = mounted::find(query, Some(package), |point, _| {
                let world = point[0].fract() == 0.75;
                if world == refuse_lot {
                    Ok(false)
                } else {
                    Err(Unsupported)
                }
            });
            assert_eq!(found, Err(Unsupported));
            refused_steps()
        };
        assert_eq!(walk(true, 1, false), [Step::WorldValidator]);
        // The walk moves on to the lot, whose own step is the only one named.
        assert_eq!(walk(false, 1, true), [Step::LotValidator]);
        // A lot rule that names itself leaves the crossing step silent.
        assert_eq!(walk(false, 0x100, true), []);
        let rule = REFUSED.with(|refused| refused.borrow_mut().take());
        assert_eq!(rule.as_deref(), Some("lot_options"));
    });
}

#[test]
#[allow(unsafe_code)]
fn placement_pqi_accepts_a_pose_off_the_world_plane() {
    use crate::saved_native_reader::placement_pqi;
    use std::ptr::null;

    const INF: f32 = f32::INFINITY;
    with_lot(|_| {
        let model = model_request(MOVABLE_MODEL).object;
        let at = |object, flags, point: [f32; 3]| {
            let rotation = [0_f32, 0.8902196, 0., -0.4555317];
            unsafe {
                placement_pqi::test(
                    object,
                    flags,
                    null(),
                    point.as_ptr().cast(),
                    rotation.as_ptr().cast(),
                )
            }
        };
        let unsupported = || {
            READERS
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .unimplemented
                .get("World_TestObjectPlacementPQI")
                .copied()
        };
        // FindGoodLocationNearby from Vector3.Invalid snaps Y to -100 and
        // asks for a routable pose. No lot holds such a point, every
        // height sample there is -100, and no moving body reaches it.
        for point in [[INF, -100., INF], [-INF, 5., 1.5], [1.5, INF, f32::NAN]] {
            for object in [model, 7] {
                assert_eq!(at(object, 0x10, point), 1);
                assert_eq!(at(object, 0x20_0010, point), 1);
            }
        }
        assert_eq!(unsupported(), None);
        // The pond and surface tests at such a point are not established,
        // and neither is a height that is not a number above the world.
        for flags in [0x40_0000, 0x800, 0x1000, 0x2_0000] {
            assert_eq!(at(model, flags, [INF, -100., INF]), 0);
        }
        assert_eq!(at(model, 0x10, [1.5, f32::NAN, 1.5]), 0);
        assert_eq!(unsupported(), Some(5));
    });
}

#[test]
#[allow(unsafe_code)]
fn allow_off_lot_only_matters_for_an_outline_that_leaves_the_lot() {
    use crate::saved_native_reader::placement_pqi;
    use std::ptr::null;

    // Routable, streets, sidewalks and AllowOffLot, as a UFO jig at a mailbox.
    const JIG: u32 = 0x4_0190;
    with_lot(|package| {
        let model = model_request(MOVABLE_MODEL);
        let at = |object, flags, point: [f32; 3]| {
            let rotation = [0_f32, 0., 0., 1.];
            unsafe {
                placement_pqi::test(
                    object,
                    flags,
                    null(),
                    point.as_ptr().cast(),
                    rotation.as_ptr().cast(),
                )
            }
        };
        let unsupported = || {
            READERS
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .unimplemented
                .get("World_TestObjectPlacementPQI")
                .copied()
        };
        // A plain model and a Sim octagon inside the lot ignore the bit.
        assert_eq!(at(model.object, JIG, [1.5, 5., 1.5]), 1);
        assert_eq!(at(7, JIG, [0.5, 5., 0.5]), at(7, 0x190, [0.5, 5., 0.5]));
        // The lot search adds StayInRoom and only yields tiles inside the lot.
        let search = |flags| {
            let mut query = model_request(MOVABLE_MODEL);
            query.flags = flags;
            // The first facing of each tile is random, so compare the point.
            mounted::find(query, Some(package), |_, _| Ok(true))
                .map(|found| found.map(|(point, _)| point))
        };
        assert_eq!(search(JIG | 2), Ok(Some([2.5, 5., 0.5])));
        assert_eq!(search(0x192), search(JIG | 2));
        assert_eq!(unsupported(), None);
        // The centre is inside the lot, the octagon is not. Without the bit
        // the bounds test refuses. With it, the original skips that test.
        let edge = [0.1, 5., 0.5];
        assert_eq!(at(7, 0, edge), 0);
        assert_eq!(unsupported(), None);
        assert_eq!(at(7, JIG, edge), 0);
        assert_eq!(unsupported(), Some(1));
    });
}

#[test]
#[allow(unsafe_code)]
fn placement_pqi_distinguishes_missing_inputs_from_unsupported_constraints() {
    use crate::saved_native_reader::placement_pqi;
    use std::ptr::null;

    with_lot(|_| {
        let point = [1.5_f32, 5., 1.5];
        let pointer = point.as_ptr().cast();
        let bad_count = -1_i32;
        let bad = std::ptr::addr_of!(bad_count).cast();
        unsafe {
            assert_eq!(placement_pqi::test(u64::MAX, 0, bad, pointer, null()), 0);
            assert_eq!(placement_pqi::test(7, 0, bad, null(), null()), 0);
            assert_eq!(placement_pqi::test(7, 0, null(), pointer, null()), 1);
            let mut count = 7u32;
            let mut types = std::ptr::null_mut::<std::ffi::c_void>();
            let mut data = std::ptr::null_mut::<std::ffi::c_void>();
            let output = placement_pqi::errors::Outputs::new(
                7,
                std::ptr::addr_of_mut!(count).cast(),
                std::ptr::addr_of_mut!(types).cast(),
                std::ptr::addr_of_mut!(data).cast(),
                false,
            );
            assert_eq!(
                placement_pqi::diagnose(
                    "World_TestObjectPlacementPQE",
                    7,
                    0,
                    null(),
                    pointer,
                    null(),
                    output
                ),
                1
            );
            assert_eq!(count, 7);
            assert!(types.is_null() && data.is_null());
            let rotation = [0.0f32, 0.0, 0.0, 1.0];
            for (method, argument) in [
                ("World_TestObjectPlacementP", null()),
                ("World_TestObjectPlacementPQ", rotation.as_ptr().cast()),
            ] {
                assert_eq!(
                    placement_pqi::pose(method, 7, 0, null(), pointer, argument),
                    1
                );
                assert_eq!(
                    placement_pqi::pose(method, 7, 0, null(), null(), argument),
                    0
                );
                assert_eq!(placement_pqi::pose(method, 7, 0, bad, pointer, argument), 0);
                assert_eq!(
                    READERS
                        .lock()
                        .unwrap()
                        .active
                        .as_ref()
                        .unwrap()
                        .unimplemented
                        .get(method),
                    Some(&1)
                );
            }
            assert_eq!(placement_pqi::test(7, 0x200, null(), pointer, null()), 1);
            assert_eq!(placement_pqi::test(7, 0, bad, pointer, null()), 0);
        }
        let count = READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .unimplemented
            .get("World_TestObjectPlacementPQI")
            .copied();
        assert_eq!(count, Some(1));
    });
}

#[allow(unsafe_code)]
fn standard_search(
    call: super::super::PlacementCall,
    ignored: *mut std::ffi::c_void,
) -> (i8, [f32; 3]) {
    use std::ptr::{addr_of_mut, null_mut};
    let mut point = [-1_f32; 3];
    let mut angle = -1_f32;
    // SAFETY: the caller keeps the exclusion buffer alive through the call.
    let found = unsafe {
        super::super::find_at_depth(
            7,
            [1.5, 5., 0.5],
            -1,
            -1,
            1,
            0x14,
            -1,
            -1,
            null_mut(),
            ignored,
            call,
            addr_of_mut!(point).cast(),
            addr_of_mut!(angle).cast(),
            false,
            1,
            5.,
        )
    };
    (found, point)
}

fn block_first_tile() {
    use crate::saved_native_reader::footprints::ObjectFootprint;
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let Some(ObjectFootprint::Loaded(furniture)) = reader.footprints.get_mut(&8) else {
        unreachable!()
    };
    assert!(furniture.enable(3, true));
}

/// The furniture area covers the first tile unless the search excludes it.
/// Otherwise the spiral continues at the neighbouring tile.
const FREE: [f32; 3] = [1.5, 5., 0.5];
const NEXT: [f32; 3] = [0.5, 5., 0.5];

#[test]
#[allow(unsafe_code)]
fn the_standard_search_reads_its_counted_exclusions_on_a_lot() {
    use super::super::PlacementCall::Standard;
    use std::ptr::null_mut;

    with_lot(|_| {
        block_first_tile();
        let counted = |ids: &[u64]| {
            let mut bytes = (ids.len() as i32).to_ne_bytes().to_vec();
            bytes.extend(ids.iter().flat_map(|id| id.to_ne_bytes()));
            standard_search(Standard, bytes.as_mut_ptr().cast())
        };
        assert_eq!(counted(&[8]), (1, FREE));
        assert_eq!(counted(&[]), (1, NEXT));
        assert_eq!(standard_search(Standard, null_mut()), (1, NEXT));
        let readers = READERS.lock().unwrap();
        assert!(readers.active.as_ref().unwrap().unimplemented.is_empty());
    });
}

#[test]
#[allow(unsafe_code)]
fn the_original_standard_import_borrows_a_safearray_of_exclusions() {
    use super::super::PlacementCall::StandardAutomation;
    use crate::native::safearray;
    use std::ptr::null_mut;

    with_lot(|_| {
        block_first_tile();
        let array = safearray::allocate(&[8_u64]).unwrap();
        let excluded = standard_search(StandardAutomation, array);
        // SAFETY: the search only borrowed the descriptor.
        unsafe {
            assert_eq!(safearray::read::<u64>(array), Some(Some(vec![8])));
            safearray::destroy(array);
        }
        assert_eq!(excluded, (1, FREE));
        assert_eq!(standard_search(StandardAutomation, null_mut()), (1, NEXT));
        let readers = READERS.lock().unwrap();
        assert!(readers.active.as_ref().unwrap().unimplemented.is_empty());
    });
}

/// A jig-like model: an outside ground area and an air area one storey up.
fn jig_request() -> u64 {
    use crate::{footprints::FootprintState, saved_native_reader::footprints::ObjectFootprint};
    use oh_formats::footprint::{Area, Footprint, AREA_ENABLED};
    let object = model_request(JIG_MODEL).object;
    let area = |name, level_offset, surface_type| Area {
        name,
        priority: 0,
        flags: 1 | AREA_ENABLED,
        intersection: 8,
        surface_type,
        extra_mask: None,
        surface_attributes: 2,
        level_offset,
        height: None,
        bounds: [-0.4, -0.4, 0.4, 0.4],
        points: vec![[-0.4, -0.4], [0.4, -0.4], [0.4, 0.4], [-0.4, 0.4]],
    };
    let resource = Footprint {
        version: 6,
        areas: vec![area(0xA1, 1, 0x40), area(0xA3, 0, 3)],
        slots: vec![],
    };
    let state = FootprintState::created([None; 2], [Some(&resource), None]).unwrap();
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .footprints
        .insert(object, ObjectFootprint::Loaded(state));
    object
}

#[test]
#[allow(unsafe_code)]
fn own_areas_answer_an_established_failure_and_name_an_unanswered_check() {
    use crate::saved_native_reader::placement_pqi;
    use std::ptr::null;

    // StreetsAndSidewalks with and without AllowOffLot, not Routable.
    const OFF_LOT: u32 = 0x4_0180;
    let check = |near: bool| {
        let jig = jig_request();
        let at = |flags, point: [f32; 3]| {
            let rotation = [0_f32, 0., 0., 1.];
            unsafe {
                placement_pqi::test(
                    jig,
                    flags,
                    null(),
                    point.as_ptr().cast(),
                    rotation.as_ptr().cast(),
                )
            }
        };
        let unsupported = || {
            READERS
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .unimplemented
                .get("World_TestObjectPlacementPQI")
                .copied()
        };
        // The outside ground area covers a room sector.
        assert_eq!(at(OFF_LOT, [5.5, 5., 3.5]), 0);
        // TemporaryPlacement changes only which areas of other objects count.
        assert_eq!(at(OFF_LOT | 0x40, [5.5, 5., 3.5]), 0);
        // The outline crosses the lot edge without AllowOffLot.
        assert_eq!(at(0x180, [0.2, 5., 2.5]), 0);
        assert_eq!(unsupported(), None);
        // A Sim of unknown shape leaves a clear spot open only when near.
        let answer = (at(OFF_LOT, [0.5, 5., 2.5]), unsupported());
        assert_eq!(answer, if near { (0, Some(1)) } else { (1, None) });
    };
    with_lot(|_| check(false));
    with_unknown_sim_nearby(|_| check(true));
}

#[test]
fn temporary_placement_tests_whole_tiles_against_routing_areas() {
    use crate::saved_native_reader::footprints::ObjectFootprint;
    crate::route_search::height::foundation::TEST_KINDS
        .with(|kinds| kinds.borrow_mut().insert(41, 5));
    with_lot(|package| {
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let Some(ObjectFootprint::Loaded(state)) = reader.footprints.get_mut(&8) else {
                unreachable!()
            };
            // A placement area without the routing bit on tile (1, 0).
            assert!(state.enable(3, true));
        }
        // The delegate accepts only the furnished tile (1, 0).
        let target = [1.5, 5., 0.5];
        let search = |flags| {
            let mut query = model_request(MOVABLE_MODEL);
            query.flags = flags;
            mounted::find(query, Some(package), |point, _| Ok(point == target))
                .map(|found| found.map(|(point, _)| point))
        };
        // PreferEmptyTiles skips it. With TemporaryPlacement the furniture
        // has no routing area for the whole-tile test to hit.
        assert_ne!(search(4), Ok(Some(target)));
        assert_eq!(search(0x44), Ok(Some(target)));
        // A Sim's outline meets the same areas.
        let sim = |flags| {
            let mut sim = request();
            sim.flags = flags;
            sim.radius = f32::MAX;
            mounted::find(sim, Some(package), |point, _| Ok(point == target))
                .map(|found| found.map(|(point, _)| point))
        };
        assert_eq!(sim(0), Ok(None));
        assert_eq!(sim(0x40), Ok(Some(target)));
    });
}

#[test]
#[allow(unsafe_code)]
fn own_areas_skip_an_overlapped_object_without_a_catalog() {
    use crate::saved_native_reader::placement_pqi;
    use std::ptr::null;

    with_unknown_sim_nearby(|_| {
        let jig = jig_request();
        block_first_tile();
        let point = [1.5_f32, 5., 0.5];
        let rotation = [0_f32, 0., 0., 1.];
        // The furniture on tile (1, 0) has no OBJD, so the original skips
        // it and the answer waits for the Sim.
        let result = unsafe {
            placement_pqi::test(
                jig,
                0x4_0180,
                null(),
                point.as_ptr().cast(),
                rotation.as_ptr().cast(),
            )
        };
        let refused = READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .unimplemented
            .get("World_TestObjectPlacementPQI")
            .copied();
        assert_eq!((result, refused), (0, Some(1)));
    });
}

#[test]
#[allow(unsafe_code)]
fn temporary_placement_does_not_change_a_model_without_areas() {
    use crate::saved_native_reader::placement_pqi;
    use std::ptr::null;

    with_lot(|_| {
        let model = model_request(MOVABLE_MODEL).object;
        let at = |flags| {
            let point = [1.5_f32, 5., 1.5];
            let rotation = [0_f32, 0., 0., 1.];
            unsafe {
                placement_pqi::test(
                    model,
                    flags,
                    null(),
                    point.as_ptr().cast(),
                    rotation.as_ptr().cast(),
                )
            }
        };
        // The bit selects other objects' areas for an outline. A model
        // without areas has none, so the answer is the plain one.
        assert_eq!((at(0), at(0x40)), (1, 1));
        let refused = READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .unimplemented
            .get("World_TestObjectPlacementPQI")
            .copied();
        assert_eq!(refused, None);
    });
}

/// One managed question: the two object handles and the subject pose matrix.
type OverlapQuestion = (u64, u64, [[f32; 4]; 4]);

/// Managed answers for the overlap exception and the pairs it was asked about.
static OVERLAP_ANSWER: std::sync::Mutex<(i32, Vec<OverlapQuestion>)> =
    std::sync::Mutex::new((0, Vec::new()));

extern "system" fn overlap_answer(first: u64, second: u64, matrix: &[[f32; 4]; 4]) -> i32 {
    let mut state = OVERLAP_ANSWER.lock().unwrap();
    state.1.push((first, second, *matrix));
    state.0
}

/// A scripted model with a square placement area of half size `half` in
/// the middle of `tile`.
fn scripted_neighbour(catalog: Tgi, tile: [f32; 2], half: f32) -> u64 {
    let object = footprint_request(catalog, Some([None; 2])).object;
    furnish_tile(object, tile, half);
    object
}

/// Puts a created object there, scripted and with that area.
fn furnish_tile(object: u64, tile: [f32; 2], half: f32) {
    use crate::{footprints::FootprintState, saved_native_reader::footprints::ObjectFootprint};
    use oh_formats::footprint::{Area, Footprint, AREA_ENABLED};
    // A placement area and a routing area of the same outline.
    let area = |name, kind| Area {
        name,
        priority: 0,
        flags: kind | AREA_ENABLED,
        intersection: 0,
        surface_type: 1,
        extra_mask: None,
        surface_attributes: 0,
        level_offset: 0,
        height: None,
        bounds: [-half, -half, half, half],
        points: vec![[-half, -half], [half, -half], [half, half], [-half, half]],
    };
    let resource = Footprint {
        version: 6,
        areas: vec![area(0xB1, 1), area(0xB2, 2)],
        slots: vec![],
    };
    let mut state = FootprintState::created([None; 2], [Some(&resource), None]).unwrap();
    state.registered = true;
    state.angle = Some(0.);
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let handle = reader.world.handle_for_guid(object).unwrap();
    let group = reader.world.get(handle).unwrap().group;
    let [x, z] = tile.map(|v| v + 0.5);
    // The component keeps the angle and waits for no new one.
    let location = oh_world::native_objects::NativeLocation {
        flags: 0x80,
        x,
        z,
        level: 0,
    };
    let placed = reader.world.set_placement(object, group, location);
    assert!(placed.is_some());
    reader.locations.insert(
        object,
        crate::saved_native_reader::SavedPlacedLocation {
            lot: LOT,
            level: 0,
            room: None,
        },
    );
    reader
        .footprints
        .insert(object, ObjectFootprint::Loaded(state));
    reader.components.entry(object).or_default().script_class = Some("Script".into());
}

#[test]
#[allow(unsafe_code)]
fn own_areas_ask_managed_code_about_a_scripted_overlap() {
    use crate::saved_native_reader::placement_pqi;
    use std::ptr::null;

    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    with_unknown_sim_nearby(|_| {
        let jig = jig_request();
        let other = scripted_neighbour(MOVABLE_MODEL, [1., 0.], 0.3);
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .components
            .entry(jig)
            .or_default()
            .script_class = Some("Script".into());
        let unsupported = || {
            READERS
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .unimplemented
                .get("World_TestObjectPlacementPQI")
                .copied()
        };
        let at = |answer| {
            *OVERLAP_ANSWER.lock().unwrap() = (answer, Vec::new());
            let point = [1.5_f32, 5., 0.5];
            let rotation = [0_f32, 0., 0., 1.];
            let result = unsafe {
                placement_pqi::test(
                    jig,
                    0x4_0180,
                    null(),
                    point.as_ptr().cast(),
                    rotation.as_ptr().cast(),
                )
            };
            let asked = std::mem::take(&mut OVERLAP_ANSWER.lock().unwrap().1);
            (result, asked, unsupported())
        };
        // A refusal by the script is an established overlap failure.
        let (result, asked, refused) = at(0);
        assert_eq!((result, refused), (0, None));
        assert_eq!(asked.len(), 1);
        let (first, second, matrix) = asked[0];
        assert_eq!((first, second), (jig, other));
        // The jig's own pose on the floor under its position. The angle
        // keeps the original's estimated inverse square root.
        let expected = [
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [1.5, 5., 0.5, 1.],
        ];
        let close = matrix
            .iter()
            .flatten()
            .zip(expected.iter().flatten())
            .all(|(a, b)| (a - b).abs() < 1e-3);
        assert!(close, "{matrix:?}");
        // An allowed overlap leaves the Sim of unknown shape unanswered.
        let (result, asked, refused) = at(1);
        assert_eq!((result, asked.len(), refused), (0, 1, Some(1)));
    });
}

#[test]
fn the_lot_search_asks_managed_code_and_tests_the_tile_again() {
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    with_lot(|package| {
        let jig = jig_request();
        // It reaches into tiles (1, 0) and (1, 2), whichever the spiral
        // tests first.
        let other = scripted_neighbour(MOVABLE_MODEL, [1., 1.], 0.7);
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .components
            .entry(jig)
            .or_default()
            .script_class = Some("Script".into());
        *OVERLAP_ANSWER.lock().unwrap() = (0, Vec::new());
        let mut query = request();
        query.object = jig;
        // Even facings only: a diagonal outline needs the model width.
        query.flags = 0x4_0188;
        query.lot.facings = 255;
        // The refused overlaps fail a tile in every facing; another tile
        // still needs the checks that are not analysed.
        assert_eq!(
            mounted::find(query, Some(package), |_, _| Ok(true)),
            Err(Unsupported)
        );
        let asked = std::mem::take(&mut OVERLAP_ANSWER.lock().unwrap().1);
        assert!(!asked.is_empty());
        assert!(asked.iter().all(|&(a, b, _)| (a, b) == (jig, other)));
    });
}

/// The ground of a tile is judged before the object is turned and before a
/// script hears about an overlap. No tile here has a carpet.
#[test]
fn a_tile_without_the_material_draws_no_turn_and_asks_no_script() {
    const ON_CARPET: u32 = 0x2_0000;
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    with_lot(|package| {
        let jig = jig_request();
        scripted_neighbour(MOVABLE_MODEL, [1., 1.], 0.7);
        {
            let mut readers = READERS.lock().unwrap();
            let components = &mut readers.active.as_mut().unwrap().components;
            components.entry(jig).or_default().script_class = Some("Script".into());
        }
        let search = |flags| {
            *OVERLAP_ANSWER.lock().unwrap() = (0, Vec::new());
            mounted::draw_again();
            let mut query = request();
            (query.object, query.flags, query.lot.facings) = (jig, flags, 255);
            let found = mounted::find(query, Some(package), |_, _| Ok(true));
            let asked = OVERLAP_ANSWER.lock().unwrap().1.len();
            let next = [(); 8].map(|()| mounted::draw_facing(true));
            (found, asked, next)
        };
        mounted::draw_again();
        let untouched = [(); 8].map(|()| mounted::draw_facing(true));
        let (_, asked, next) = search(0x4_0188);
        assert!(asked > 0 && next != untouched);
        assert_eq!(search(0x4_0188 | ON_CARPET), (Ok(None), 0, untouched));
    });
}

/// The PQI answer for the jig at `point` without exclusions, and the stage
/// of the refusal it left, if any.
#[allow(unsafe_code)]
fn jig_answer(jig: u64, point: [f32; 3]) -> (i8, Option<String>) {
    use crate::saved_native_reader::{placement::REFUSED, placement_pqi};
    REFUSED.with(|refused| refused.borrow_mut().take());
    let rotation = [0_f32, 0., 0., 1.];
    // StreetsAndSidewalks with AllowOffLot, not Routable.
    let answer = unsafe {
        placement_pqi::test(
            jig,
            0x4_0180,
            std::ptr::null(),
            point.as_ptr().cast(),
            rotation.as_ptr().cast(),
        )
    };
    (answer, REFUSED.with(|refused| refused.borrow_mut().take()))
}

/// Gives the jig the flat model box of the game's UFO jig, as wide as its
/// areas here.
fn flat_jig(jig: u64) {
    set_model_box(jig, [[-0.4, 0., -0.4], [0.4, 0., 0.4]]);
}

fn set_model_box(object: u64, corners: [[f32; 3]; 2]) {
    use oh_formats::lot::ModelBounds;
    use oh_world::native_objects::appearance::Appearance;
    let mut readers = READERS.lock().unwrap();
    readers.active.as_mut().unwrap().world.restore_appearance(
        object,
        Appearance {
            saved_model_bounds: Some(ModelBounds {
                proxy_state: 0,
                corners,
            }),
            ..Appearance::from_saved(Some(0), None)
        },
    );
}

/// The lot with a Sim of unknown shape in its middle.
fn with_unknown_sim_nearby(run: impl FnOnce(&Package)) {
    let scene = Scene {
        sim: [3., 5., 2.],
        ..Scene::default()
    };
    with_lot_scene([0., 5., 0., 0.], false, &scene, run);
}

/// Gives the fixture's two Sims (7 and the slot owner 9) a human body.
fn human_sims() {
    use crate::saved_native_reader::SavedSpatialShape;
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    for guid in [7, 9] {
        reader.spatial_shapes.insert(guid, SavedSpatialShape::Human);
    }
}

fn unsupported_pqi() -> Option<usize> {
    READERS
        .lock()
        .unwrap()
        .active
        .as_ref()
        .unwrap()
        .unimplemented
        .get("World_TestObjectPlacementPQI")
        .copied()
}

/// A free outdoor spot of the fixture for the jig: no wall, object, floor
/// or room under its areas.
const FREE_SPOT: [f32; 3] = [0.5, 5., 2.5];

#[test]
fn own_areas_answer_one_on_a_free_spot_without_sims_or_stairs() {
    with_lot(|_| {
        let jig = jig_request();
        flat_jig(jig);
        human_sims();
        // Every stage is answered: the flat model clears the height check,
        // the lot keeps no stairs and the only Sims stand far away.
        assert_eq!(jig_answer(jig, FREE_SPOT), (1, None));
        assert_eq!(unsupported_pqi(), None);
    });
}

#[test]
fn a_sim_beside_the_area_leaves_it_free() {
    // The query circle of the 0.8 m areas has a radius of 0.71 m, the
    // human body reaches 1.25 m further. Neither Sim stands on an area.
    for x in [1.5, 2.5] {
        let scene = Scene {
            sim: [x, 5., 4.],
            ..Scene::default()
        };
        with_lot_scene([0., 5., 0., 0.], false, &scene, |_| {
            let jig = jig_request();
            flat_jig(jig);
            human_sims();
            assert_eq!(jig_answer(jig, FREE_SPOT), (1, None));
        });
    }
}

#[test]
fn a_landing_of_a_stair_flight_stops_a_flat_subject() {
    let flight = |x: f32| {
        let mut bytes = words(&[6, 1, 42]);
        bytes.extend([7u16, 3, 5, 9].into_iter().flat_map(u16::to_le_bytes));
        bytes.extend(123u64.to_le_bytes());
        bytes.extend(words(&[4]));
        bytes.extend(words(&[
            x.to_bits(),
            0,
            0,
            (x + 1.).to_bits(),
            3f32.to_bits(),
            0,
        ]));
        bytes.extend(words(&[0, 0]));
        bytes
    };
    // The areas reach x 0.9. A landing reaches one metre before the flight,
    // whatever box the flat, empty or turned over model has.
    let flat = [[-0.4, 0., -0.4], [0.4, 0., 0.4]];
    let empty = [[f32::MAX; 3], [f32::MIN; 3]];
    let upended = [[-0.4, 0.5, -0.4], [0.4, -0.5, 0.4]];
    for (corners, x, answer) in [
        (flat, 1.85, (0, None)),
        (flat, 1.95, (1, None)),
        (empty, 1.85, (0, None)),
        (empty, 1.95, (1, None)),
        (upended, 1.85, (0, None)),
        (upended, 1.95, (1, None)),
    ] {
        let stairs = flight(x);
        let scene = Scene {
            stairs: Some(&stairs),
            ..Scene::default()
        };
        with_lot_scene([0., 5., 0., 0.], false, &scene, |_| {
            let jig = jig_request();
            set_model_box(jig, corners);
            human_sims();
            assert_eq!(
                jig_answer(jig, FREE_SPOT),
                answer,
                "flight at x {x}, box {corners:?}"
            );
        });
    }
}

/// Replaces the areas of the furniture (GUID 8) at world X 1.45. Each area
/// is given by its flags and its intersection bits.
fn furnish(areas: &[(u32, u32)]) {
    use crate::{footprints::FootprintState, saved_native_reader::footprints::ObjectFootprint};
    use oh_formats::footprint::{Area, Footprint, AREA_ENABLED};
    let resource = Footprint {
        version: 6,
        areas: areas
            .iter()
            .zip(1..)
            .map(|(&(flags, intersection), name)| Area {
                name,
                priority: 0,
                flags: flags | AREA_ENABLED,
                intersection,
                surface_type: 1,
                extra_mask: None,
                surface_attributes: 0,
                level_offset: 0,
                height: None,
                bounds: [0.45, 0.3, 0.55, 0.6],
                points: vec![[0.45, 0.3], [0.55, 0.3], [0.55, 0.6], [0.45, 0.6]],
            })
            .collect(),
        slots: vec![],
    };
    let state = FootprintState::created([None; 2], [Some(&resource), None]).unwrap();
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.footprints.insert(8, ObjectFootprint::Loaded(state));
}

/// Whether a model search offers the furnished tile (1, 0). A refusal of
/// the tile test itself is an error; what follows on other tiles and off
/// the lot does not matter.
fn offers_furnished_tile(package: &Package, flags: u32) -> Result<bool, Unsupported> {
    use crate::saved_native_reader::placement::Step;
    let mut query = model_request(MOVABLE_MODEL);
    query.flags = flags;
    refused_steps();
    let mut offered = false;
    let _ = mounted::find(query, Some(package), |point, _| {
        offered |= point == [1.5, 5., 0.5];
        Ok(offered)
    });
    if refused_steps().contains(&Step::LotTileBlocked) {
        return Err(Unsupported);
    }
    Ok(offered)
}

#[test]
fn a_placement_area_exempts_its_object_from_the_temporary_whole_tile_test() {
    const PLACED: u32 = 1;
    const ROUTED: u32 = 2;
    with_lot(|package| {
        // PreferEmptyTiles, alone and with TemporaryPlacement.
        let both = || [4, 0x44].map(|flags| offers_furnished_tile(package, flags));
        furnish(&[(PLACED | ROUTED, 0)]);
        assert_eq!(both(), [Ok(false); 2]);
        // One exempt placement area clears the whole object in both modes.
        furnish(&[(PLACED, 4), (ROUTED, 0)]);
        assert_eq!(both(), [Ok(true); 2]);
        // The bit on an area that is only routed exempts nothing.
        furnish(&[(PLACED, 0), (ROUTED, 4)]);
        assert_eq!(both(), [Ok(false); 2]);
    });
}

/// The Routable PQI answer at `point` and the stage of its refusal.
fn routable_answer(object: u64, point: [f32; 3]) -> (i8, Option<String>) {
    pose_answer(object, 0x10, point)
}

/// The same without any option.
fn plain_answer(object: u64, point: [f32; 3]) -> (i8, Option<String>) {
    pose_answer(object, 0, point)
}

#[test]
fn a_script_can_switch_an_area_of_a_created_object() {
    use crate::saved_native_reader::footprints;
    const SPOT: [f32; 3] = [1.5, 5., 0.5];
    const AREA: u32 = 0xB1;
    with_lot(|_| {
        let object = scripted_neighbour(MOVABLE_MODEL, [1., 0.], 0.3);
        assert_eq!(plain_answer(7, SPOT), (0, None));
        // 2 raises the managed event, 1 is an answer without a change.
        assert_eq!(footprints::enable(object, AREA, false), 2);
        assert_eq!(footprints::is_enabled(object, AREA), 0);
        assert_eq!(plain_answer(7, SPOT), (1, None));
        assert_eq!(footprints::enable(object, AREA, false), 1);
        assert_eq!(footprints::reset(object), 1);
        assert_eq!(footprints::is_enabled(object, AREA), 1);
        assert_eq!(plain_answer(7, SPOT), (0, None));
        // `BunkBedContainer.SetEnabledFootprints` switches every area.
        for name in [AREA, 0xB2] {
            assert_eq!(footprints::enable(object, name, false), 2);
            assert_eq!(footprints::is_enabled(object, name), 0);
        }
        assert_eq!(plain_answer(7, SPOT), (1, None));
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        assert!(reader.dynamic.contains_key(&object));
        assert!(reader.unimplemented.is_empty());
    });
}

#[allow(unsafe_code)]
fn pose_answer(object: u64, options: u32, point: [f32; 3]) -> (i8, Option<String>) {
    use crate::saved_native_reader::{placement::REFUSED, placement_pqi};
    REFUSED.with(|refused| refused.borrow_mut().take());
    let rotation = [0_f32, 0., 0., 1.];
    let answer = unsafe {
        placement_pqi::test(
            object,
            options,
            std::ptr::null(),
            point.as_ptr().cast(),
            rotation.as_ptr().cast(),
        )
    };
    (answer, REFUSED.with(|refused| refused.borrow_mut().take()))
}

#[test]
fn every_unread_source_of_the_lot_contour_has_its_own_name() {
    use crate::saved_native_reader::footprints::ObjectFootprint;
    let lost = |missing| Scene {
        missing: Some(missing),
        ..Scene::default()
    };
    let named = |scene: &Scene, jig: bool, unread: bool| {
        let mut stage = None;
        with_lot_scene([0., 5., 0., 0.], false, scene, |_| {
            let subject = if jig {
                let jig = jig_request();
                flat_jig(jig);
                jig
            } else {
                7
            };
            human_sims();
            if unread {
                let mut readers = READERS.lock().unwrap();
                let reader = readers.active.as_mut().unwrap();
                reader.footprints.insert(8, ObjectFootprint::Unavailable);
            }
            let answer = routable_answer(subject, FREE_SPOT);
            assert_eq!(answer.0, 0);
            stage = answer.1;
        });
        stage.unwrap_or_default()
    };
    let mask = lot::floors::floor_mask_key(LOT);
    let patterns = lot::floors::floor_pattern_key(LOT);
    let rooms = lot::rooms::definition_key(LOT, 0);
    let seen = [
        named(&lost(mask), false, false),
        named(&Scene::default(), false, true),
        named(&lost(patterns), true, false),
        named(&lost(rooms), true, false),
    ];
    assert_eq!(
        seen,
        [
            "subject_floor",
            "subject_overlap",
            "area_sector",
            "area_sector_room"
        ]
    );
}

#[test]
fn a_footprint_of_selector_18_blocks_the_outline_and_own_areas() {
    let scene = Scene {
        cover: Some(18),
        ..Scene::default()
    };
    with_lot_scene([0., 5., 0., 0.], false, &scene, |_| {
        human_sims();
        let jig = jig_request();
        flat_jig(jig);
        for object in [7, jig] {
            assert_eq!(routable_answer(object, FREE_SPOT), (0, None));
        }
    });
}

#[test]
fn the_hourly_trace_reads_the_place_and_the_route_of_a_sim() {
    use crate::saved_native_reader::routes::follow::oh_sim_hour_v2 as read;
    with_lot_scene([0., 5., 0., 0.], false, &Scene::default(), |_| {
        let mut out = [0.; 9];
        let mut carrier = 9;
        assert_eq!(read(7, None, None), -1);
        assert_eq!(read(7, Some(&mut out), Some(&mut carrier)), 0);
        assert!(out[..3].iter().all(|v| v.is_finite()) && out[3].is_nan() && out[4] == 0.);
        let mut lock = READERS.lock().unwrap();
        let reader = lock.active.as_mut().unwrap();
        reader.routes.add_test_follower(7);
        drop(lock);
        assert_eq!(read(7, Some(&mut out), Some(&mut carrier)), 1);
        assert!(out[..5].iter().all(|v| v.is_finite()));
        let mut shows = |target| {
            use oh_world::native_objects::appearance::{Appearance, Command};
            let mut lock = READERS.lock().unwrap();
            let world = &mut lock.active.as_mut().unwrap().world;
            world.restore_appearance(7, Appearance::from_catalog(true, true));
            let duration = 0.;
            world.update_appearance(7, Command::Opacity { target, duration });
            world.advance_material_blends(0.);
            drop(lock);
            assert_eq!(read(7, Some(&mut out), Some(&mut carrier)), 1);
            [out[5], out[6]]
        };
        assert_eq!([shows(1.), shows(0.)], [[1., 1.], [0., 0.]]);
        // Only this Sim's own plans without a route count, each of them once.
        for (follower, total) in [(7, 1.), (10, 1.), (7, 2.)] {
            let route = crate::saved_native_reader::create_routes::create(follower, 0x2110);
            let answer = crate::saved_native_reader::plan_route(route);
            assert_ne!(answer[..4], 1_u32.to_le_bytes());
            assert_eq!(read(7, Some(&mut out), Some(&mut carrier)), 1);
            assert_eq!(out[4], total);
        }
        let calls = READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .unimplemented
            .clone();
        // An unknown object has no place, and asking is no unsupported call.
        assert_eq!(read(0xdead, Some(&mut out), Some(&mut carrier)), 0);
        assert!(out[..4].iter().chain(&out[5..]).all(|v| v.is_nan()));
        let lock = READERS.lock().unwrap();
        assert_eq!(lock.active.as_ref().unwrap().unimplemented, calls);
        let child = lock.active.as_ref().unwrap().world.handle_for_guid(10);
        drop(lock);
        assert!(child.is_some());
        // Something carried: its carrier is named, then the carrier's route.
        assert_eq!(read(10, Some(&mut out), Some(&mut carrier)), 0);
        let owner = carrier;
        assert!(owner != 0 && out[3].is_nan());
        let mut lock = READERS.lock().unwrap();
        let reader = lock.active.as_mut().unwrap();
        reader.routes.add_test_follower(owner);
        drop(lock);
        assert_eq!(read(10, Some(&mut out), Some(&mut carrier)), 2);
        assert!(carrier == owner && out[3].is_finite());
    });
}

#[test]
fn a_boundless_box_off_the_world_plane_only_matters_to_a_moving_body() {
    const OFF: [f32; 3] = [f32::INFINITY, -100., f32::INFINITY];
    let scene = Scene {
        physics: true,
        ..Scene::default()
    };
    with_lot_scene([0., 5., 0., 0.], false, &scene, |_| {
        human_sims();
        let model = model_request(MOVABLE_MODEL).object;
        let bounds = |corners| set_model_box(model, corners);
        let follow = |guid| {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.routes.add_test_follower(guid);
        };
        bounds([[-f32::MAX; 3], [f32::MAX; 3]]);
        // No body moves, so nothing is tested against the box.
        assert_eq!(routable_answer(model, OFF), (1, None));
        // The subject's own route does not count.
        follow(model);
        assert_eq!(routable_answer(model, OFF), (1, None));
        // A moving Sim meets the boundless axis: that answer is not known.
        follow(7);
        let refused = (0, Some("pqi_nonfinite".to_owned()));
        assert_eq!(routable_answer(model, OFF), refused);
        bounds([[-0.5, 0., -0.5], [0.5, 1., 0.5]]);
        assert_eq!(routable_answer(model, OFF), (1, None));
        // The box of a model without geometry has a half extent of negative
        // infinity, which reaches no body at all.
        bounds([[f32::MAX; 3], [f32::MIN; 3]]);
        assert_eq!(routable_answer(model, OFF), (1, None));
        // An unread box may be boundless.
        bounds([[f32::NAN; 3]; 2]);
        assert_eq!(routable_answer(model, OFF), refused);
    });
    with_lot_scene([0., 5., 0., 0.], false, &scene, |_| {
        let model = model_request(MOVABLE_MODEL).object;
        set_model_box(model, [[f32::NAN; 3]; 2]);
        assert_eq!(routable_answer(model, OFF), (1, None));
    });
}

#[test]
fn an_outline_leaving_the_lot_names_what_it_could_not_read() {
    use crate::saved_native_reader::placement::REFUSED;
    with_lot(|package| {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let world = super::SavedSearchWorld::for_lot_queries(
            reader,
            package,
            &reader.routes.cache,
            &|_, _| None,
        )
        .unwrap();
        let subject = super::PlacementSubject::new(reader, 7, 0).unwrap();
        let leaves = |lot| {
            REFUSED.with(|refused| refused.borrow_mut().take());
            let answer = subject.leaves_lot(
                &world,
                super::PlacementTest {
                    lot,
                    local: [0.1, 0.5],
                    angle: 0.,
                    options: 0x4_0010,
                    height: 0.,
                    ignored: &[],
                },
            );
            (answer, REFUSED.with(|refused| refused.borrow_mut().take()))
        };
        assert_eq!(leaves(LOT), (Ok(true), None));
        let unread = (Err(Unsupported), Some("subject_lot".to_owned()));
        assert_eq!(leaves(LOT + 1), unread);
    });
}

#[test]
fn areas_the_game_generated_come_from_the_saved_routing_shapes() {
    use crate::route_search::{world::SavedSearchWorld, world_candidate::OtherAreas};
    use crate::{footprints::SavedFootprint, saved_native_reader::footprints::ObjectFootprint};
    let scene = Scene {
        generated: true,
        ..Scene::default()
    };
    with_lot_scene([0., 5., 0., 0.], false, &scene, |package| {
        // The answers without and with TemporaryPlacement. The resource
        // has one area, so other words describe generated areas.
        let tile = |words: &[u32]| {
            let saved = SavedFootprint {
                registered: true,
                angle: Some(0.),
                resources: [Some(FOOTPRINT), None],
                states: [words.to_vec(), vec![]],
            };
            {
                let mut readers = READERS.lock().unwrap();
                let reader = readers.active.as_mut().unwrap();
                reader.footprints.insert(8, ObjectFootprint::Saved(saved));
            }
            [4, 0x44].map(|flags| offers_furnished_tile(package, flags))
        };
        // A routing area, a step and an inactive area.
        assert_eq!(tile(&[6, 0xE, 1]), [Ok(true), Ok(false)]);
        {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let world = SavedSearchWorld::for_lot_queries(
                reader,
                package,
                &reader.routes.cache,
                &|_, _| None,
            )
            .unwrap();
            // Both areas are obstacles: their mask exempts nothing.
            for x in [0., 1.] {
                let square = [[x, 0.], [x + 1., 0.], [x + 1., 1.], [x, 1.]];
                let hits = world.area_placement_hits(
                    LOT,
                    &square,
                    0,
                    OtherAreas::Routing,
                    Default::default(),
                    |_| false,
                );
                assert_eq!(hits, Ok(vec![8]));
            }
            let routing = reader.routing.as_ref().unwrap();
            let on_floor = |floor| {
                let areas = routing.generated_areas(LOT, 8, floor, &[6, 0xE, 1]);
                areas.map(|areas| areas.len())
            };
            assert_eq!([0, 1].map(on_floor), [Some(2), Some(0)]);
        }
        assert_eq!(tile(&[1, 1, 1]), [Ok(true); 2]);
        // The shapes describe neither two routing areas nor a missing step.
        assert_eq!(tile(&[6, 6, 1]), [Ok(true), Err(Unsupported)]);
        assert_eq!(tile(&[6, 1, 1]), [Ok(true), Err(Unsupported)]);
        // No saved shape shows a placement area.
        assert_eq!(tile(&[6, 0xE, 5]), [Err(Unsupported); 2]);
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.routing.as_mut().unwrap().mark_shapes_stale(8);
        }
        assert_eq!(tile(&[6, 0xE, 1]), [Ok(true), Err(Unsupported)]);
    });
}

/// A move leaves the group of an object in the frame of the world. Its areas
/// still turn with the lot that it stands on.
#[test]
fn the_areas_of_a_moved_object_keep_their_turn_on_a_turned_lot() {
    use crate::route_search::{world::SavedSearchWorld, world_candidate::OtherAreas};
    let turn = std::f32::consts::FRAC_PI_2;
    with_lot_frame([0., 5., 0., turn], |package| {
        furnish(&[(5, 0)]);
        crate::saved_native_reader::set_object_rotation(8, turn);
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let furniture = reader.world.handle_for_guid(8);
        let furniture = furniture.and_then(|handle| reader.world.get(handle));
        assert_eq!(
            furniture.unwrap().destination_frame,
            Some(NativeGroupFrame::default())
        );
        let world =
            SavedSearchWorld::for_lot_queries(reader, package, &reader.routes.cache, &|_, _| None)
                .unwrap();
        let square = [[1.4, 0.4], [1.6, 0.4], [1.6, 0.5], [1.4, 0.5]];
        let hits = world.area_placement_hits(
            LOT,
            &square,
            0,
            OtherAreas::Placement,
            Default::default(),
            |_| false,
        );
        assert_eq!(hits, Ok(vec![8]));
    });
}

/// Only the asked lot is read, yet each edit counts at once and a rebuild
/// that fails still refuses the question.
#[test]
fn a_portal_slot_follows_every_edit_as_the_refreshed_tables_do() {
    use crate::saved_native_reader::rooms::{portal_slot, slot_speed::refreshed_portal_slot};
    use oh_formats::lot_routing::{PortalCost, PortalEndpoint};
    with_lot(|package| {
        let edit = |change: &dyn Fn(&mut crate::saved_native_reader::Reader)| {
            change(READERS.lock().unwrap().active.as_mut().unwrap());
        };
        let end = |x, z| PortalEndpoint { x, z, level: 0 };
        let pair = |start, end| PortalCost {
            owner: 8,
            cost: 1.,
            start,
            end,
        };
        const ADULT: u32 = 0x120;
        let at = [1.5, 5., 1.5, 1.];
        // The entry and the exit, equal to those of the refreshed tables.
        let ask = || {
            [false, true].map(|exit| {
                let found = portal_slot(8, at, ADULT, exit);
                let expected = refreshed_portal_slot(8, at, ADULT, exit);
                assert_eq!(found.is_ok(), expected.is_ok(), "{found:?} {expected:?}");
                let found = found.ok();
                assert_eq!(found, expected.ok());
                found.map(|[x, _, z, _]| [x, z])
            })
        };
        let unmoved = [Some([1.5, 1.5]); 2];
        edit(&|reader| {
            reader.lot_ids.insert(LOT);
            let placed = crate::saved_native_reader::SavedPlacedLocation {
                lot: LOT,
                level: 0,
                room: None,
            };
            reader.locations.insert(8, placed);
        });
        assert_eq!(ask(), unmoved);
        let points = [
            end(1.25, 1.5),
            end(0.5, 0.5),
            end(0.5, 0.75),
            end(1.5, 1.25),
        ];
        edit(&|reader| {
            let edits = &mut reader.portal_edits;
            let handle = edits.add(LOT, pair(end(1.5, 1.5), end(0.5, 0.5)), 1, 0, 0);
            assert!(edits.add_variant(handle, points, u64::MAX));
        });
        let varied = [Some([1.25, 1.5]), Some([1.5, 1.25])];
        assert_eq!(ask(), varied);
        edit(&|reader| reader.portal_edits.set_cost(LOT, 8, 7.));
        assert_eq!(ask(), varied);
        // The next search sees an edit of a passage. The cached tables and
        // those of a search from before do not, although they share the rest.
        edit(&|reader| {
            let search_with =
                |reader: &super::Reader, cache: &crate::route_search::world::SearchCache| {
                    let world = super::SavedSearchWorld::from_routing(
                        reader,
                        package,
                        cache,
                        &|_, _| None,
                        Default::default(),
                        Default::default(),
                        None,
                    )
                    .unwrap();
                    let tables = world.lot_portals(LOT, None).unwrap().lot;
                    Arc::clone(&tables.connectivity)
                };
            let of_search = |reader: &super::Reader| search_with(reader, &reader.routes.cache);
            let of_cache = |reader: &super::Reader| {
                let routing = reader.routing.as_ref().unwrap();
                let tables = reader.routes.cache.edited_portals(routing).unwrap();
                let (_, tables) = tables.iter().find(|&&(lot, _)| lot == LOT).unwrap();
                Arc::clone(&tables.connectivity)
            };
            let (older, cached) = (of_search(reader), of_cache(reader));
            let before = [&older, &cached].map(|tables| (**tables).clone());
            // Without an edit in between, the searches share one table.
            assert!(Arc::ptr_eq(&of_search(reader), &older));
            reader.portal_edits.set_cost(LOT, 8, 9.);
            let newer = of_search(reader);
            assert_ne!(newer, older);
            assert_eq!(newer, search_with(reader, &Default::default()));
            // A shape is no part of it.
            let routing = reader.routing.as_mut().unwrap();
            routing.set_footprint_registration(8, false);
            assert!(Arc::ptr_eq(&of_search(reader), &newer));
            assert!(Arc::ptr_eq(&of_cache(reader), &cached));
            assert_eq!([&older, &cached].map(|tables| (**tables).clone()), before);
        });
        // A lock change and a shape edit leave the ends alone.
        edit(&|reader| {
            let routing = reader.routing.as_mut().unwrap();
            assert!(routing.set_portal_lock(LOT, true));
            routing.set_footprint_registration(8, false);
        });
        assert_eq!(ask(), varied);
        edit(&|reader| reader.portal_edits.set_permissions(LOT, 8, u32::MAX));
        assert_eq!(ask(), unmoved);
        edit(&|reader| reader.portal_edits.set_permissions(LOT, 8, 0));
        assert_eq!(ask(), varied);
        // Publish the rebuilt tables, then edit the published ones.
        edit(&|reader| {
            let world = super::SavedSearchWorld::from_routing(
                reader,
                package,
                &reader.routes.cache,
                &|_, _| None,
                Default::default(),
                Default::default(),
                None,
            )
            .unwrap();
            let tables = world.lot_portals(LOT, None).unwrap().lot;
            let rebuilt = (*tables.connectivity).clone();
            drop(world);
            reader.portal_edits.publish(LOT, rebuilt);
            assert_eq!(reader.portal_edits.pending().count(), 0);
        });
        assert_eq!(ask(), varied);
        edit(&|reader| reader.portal_edits.remove(LOT, 8));
        assert_eq!(ask(), unmoved);
        edit(&|reader| {
            let nowhere = pair(end(f32::NAN, 0.), end(0.5, 0.5));
            reader.portal_edits.add(LOT, nowhere, 1, 0, 0);
        });
        assert_eq!(ask(), [None; 2]);
        // The edits of a cleared lot go with it.
        edit(&|reader| reader.portal_edits.forget_lot(LOT));
        assert_eq!(ask(), unmoved);
        edit(&|reader| {
            reader.routing.as_mut().unwrap().portal_locks.clear();
        });
        assert_eq!(ask(), [None; 2]);
    });
}

/// The lot is one of the world, as for the tools and the seasons.
fn with_known_lot(run: impl FnOnce()) {
    with_lot(|_| {
        let mut readers = READERS.lock().unwrap();
        readers.active.as_mut().unwrap().lot_ids.insert(LOT);
        drop(readers);
        run();
    });
}

#[test]
fn a_season_layout_makes_the_lot_due_for_a_picture() {
    use crate::{
        save_resource_scope::lots_to_redraw, saved_native_reader::world_weather::regenerate,
    };
    with_known_lot(|| {
        regenerate(LOT + 1);
        assert!(lots_to_redraw().is_empty());
        regenerate(LOT);
        assert_eq!(lots_to_redraw(), [LOT].into());
    });
}

#[test]
fn the_object_tools_make_the_lot_due_for_a_picture() {
    use crate::{save_resource_scope::lots_to_redraw, saved_native_reader::tool_edit};
    with_known_lot(|| {
        assert!(lots_to_redraw().is_empty());
        assert!(tool_edit::remove(LOT, 8));
        assert_eq!(lots_to_redraw(), [LOT].into());
    });
}

/// Undo, attachment and destruction change where the owner stands, and with
/// it which portals the next question reads.
#[test]
fn a_portal_slot_follows_its_owner_through_undo_attachment_and_destruction() {
    use crate::saved_native_reader::{
        destroy_saved, detach_from_parent,
        rooms::{portal_slot, slot_speed::refreshed_portal_slot},
        set_object_position, tool_edit, SavedPlacedLocation,
    };
    use oh_formats::lot_routing::{PortalCost, PortalEndpoint};
    // The move back asks for the room at the new place.
    let mut rooms = words(&[1, 6, 4, 1]);
    rooms.extend([0; 6 * 4 * 8]);
    let mut water = words(&[1, 7, 5]);
    water.extend([0; 7 * 5 * 4]);
    let scene = Scene {
        replaced: vec![
            (lot::rooms::upper_scan_key(LOT), rooms),
            (lot::floors::terrain_grid_key(LOT), water),
        ],
        ..Scene::default()
    };
    with_lot_scene([0., 5., 0., 0.], false, &scene, |_| {
        let edit = |change: &dyn Fn(&mut crate::saved_native_reader::Reader)| {
            change(READERS.lock().unwrap().active.as_mut().unwrap());
        };
        let end = |x, z| PortalEndpoint { x, z, level: 0 };
        const ADULT: u32 = 0x120;
        let at = [1.5, 5., 1.5, 1.];
        let snapped = [1.25, 5., 1.5, 1.];
        let ask = || portal_slot(8, at, ADULT, false).unwrap();
        let refreshed = || refreshed_portal_slot(8, at, ADULT, false).unwrap();
        edit(&|reader| {
            reader.pending_adds_started = true;
            reader.lot_ids.insert(LOT);
            for (guid, lot) in [(8, LOT), (9, 0)] {
                let placed = SavedPlacedLocation {
                    lot,
                    level: 0,
                    room: None,
                };
                reader.locations.insert(guid, placed);
            }
            let portal = PortalCost {
                owner: 8,
                cost: 1.,
                start: end(1.5, 1.5),
                end: end(0.5, 0.5),
            };
            let handle = reader.portal_edits.add(LOT, portal, 1, 0, 0);
            let beside = [end(1.25, 1.5), end(0.5, 0.5), end(0.5, 0.5), end(1.5, 1.5)];
            assert!(reader.portal_edits.add_variant(handle, beside, u64::MAX));
        });
        assert_eq!([ask(), refreshed()], [snapped; 2]);
        let suspended = tool_edit::suspend(8);
        assert_eq!([ask(), refreshed()], [snapped; 2]);
        tool_edit::restore_suspended(suspended);
        assert_eq!([ask(), refreshed()], [snapped; 2]);
        // In the slot of an object outside every lot it has no portal there.
        // Let go, it stays where the slot held it until it is moved back.
        assert_eq!(crate::slots::attach_to_slot(8, 9, 45, 0, 0), 0);
        assert_eq!([ask(), refreshed()], [at; 2]);
        assert_eq!(detach_from_parent(8), 1);
        assert_eq!([ask(), refreshed()], [at; 2]);
        set_object_position(8, [1.5, 5., 1.5]);
        assert_eq!([ask(), refreshed()], [snapped; 2]);
        assert!(destroy_saved(8).unwrap().is_some());
        assert_eq!(ask(), at);
    });
}

/// The lot that [`with_second_lot`] adds.
const OTHER: u64 = LOT + 1;

/// The package with a second lot of the resources of the first, in this
/// frame: its origin and heading.
fn with_second_lot(package: &Package, frame: [f32; 4]) -> Package {
    use crate::saved_world_objects::edit_lot_manager;
    let mut writer = PackageWriter::new();
    for entry in package.entries() {
        let bytes = package.read(entry).unwrap();
        writer.add(entry.tgi, &bytes, false).unwrap();
        if entry.tgi.instance == LOT {
            let key = Tgi {
                instance: OTHER,
                ..entry.tgi
            };
            let mut bytes = bytes.into_owned();
            if key.type_id == types::LOT_LOCATION {
                bytes[20..28].copy_from_slice(&OTHER.to_le_bytes());
            }
            if key.type_id == types::LDES {
                bytes[38..54].copy_from_slice(&words(&frame.map(f32::to_bits)));
            }
            writer.add(key, &bytes, false).unwrap();
        }
    }
    let roots = Tgi {
        type_id: 0x9062_0000,
        group: 1,
        instance: 1,
    };
    writer.add(roots, &[2, 0, 0, 0, 0, 0, 0, 0], false).unwrap();
    let mut both = Package::from_bytes(writer.finish().unwrap()).unwrap();
    for lot in [LOT, OTHER] {
        let (key, list) = edit_lot_manager(&both, lot, true).unwrap();
        both = both.with_overlay(vec![(key, Some(list))]).unwrap();
    }
    both
}

/// Lets the reader know the second lot of this package.
fn add_second_lot(reader: &mut crate::saved_native_reader::Reader, both: &Package) {
    use crate::route_search::world::SearchCache;
    reader.routes.cache = SearchCache::of_lots(both, [LOT, OTHER]);
    let entries = both.entries().iter();
    let mut locations = entries.filter(|e| e.tgi.type_id == types::LOT_LOCATION);
    let other = locations.find(|e| e.tgi.instance == OTHER).unwrap();
    let routing = reader.routing.as_mut().unwrap();
    routing.add_lot(&both.read(other).unwrap()).unwrap();
}

/// The rebuild of a lot answers for the objects on that lot only.
#[test]
fn only_a_failed_rebuild_of_the_own_lot_refuses_a_portal_slot() {
    use crate::saved_native_reader::{
        rooms::{built_slots, portal_slot},
        SavedPlacedLocation,
    };
    use oh_formats::lot::{ModularStairPlacement, ModularStairPoint};
    use oh_formats::lot_routing::{PortalCost, PortalEndpoint};
    with_lot(|package| {
        let both = with_second_lot(package, [0., 5., 0., 0.]);
        let end = |x, z| PortalEndpoint { x, z, level: 0 };
        let nowhere = |owner| PortalCost {
            owner,
            cost: 1.,
            start: end(f32::NAN, 0.),
            end: end(0.5, 0.5),
        };
        let edit = |change: &dyn Fn(&mut crate::saved_native_reader::Reader)| {
            change(READERS.lock().unwrap().active.as_mut().unwrap());
        };
        edit(&|reader| {
            add_second_lot(reader, &both);
            let routing = reader.routing.as_mut().unwrap();
            // A flight of two lanes, which names its slots without a table.
            let flight = ModularStairPlacement {
                id: 1,
                owner: 8,
                orientation: 0,
                from: ModularStairPoint {
                    x: 0.5,
                    z: 2.,
                    level: 0,
                },
                to: ModularStairPoint {
                    x: 1.25,
                    z: 0.,
                    level: 0,
                },
                state: None,
            };
            routing.edit_stair(LOT, flight, true);
            reader.lot_ids.insert(LOT);
            let placed = SavedPlacedLocation {
                lot: LOT,
                level: 0,
                room: None,
            };
            reader.locations.insert(8, placed);
            // Its portal leads from the slot to a variant beside it.
            let portal = PortalCost {
                owner: 8,
                start: end(1.5, 1.5),
                ..nowhere(8)
            };
            let handle = reader.portal_edits.add(LOT, portal, 1, 0, 0);
            let beside = [end(1.25, 1.5), end(0.5, 0.5), end(0.5, 0.5), end(1.5, 1.5)];
            assert!(reader.portal_edits.add_variant(handle, beside, u64::MAX));
        });
        let ask = || {
            let built = built_slots(8).ok().map(|slots| slots.len());
            let point = portal_slot(8, [1.5, 5., 1.5, 1.], 0x120, false).ok();
            (point, built)
        };
        let answered = (Some([1.25, 5., 1.5, 1.]), Some(4));
        assert_eq!(ask(), answered);
        edit(&|reader| {
            reader.portal_edits.add(OTHER, nowhere(9), 1, 0, 0);
        });
        assert_eq!(ask(), answered);
        edit(&|reader| {
            reader.routing.as_mut().unwrap().portal_locks.remove(&OTHER);
        });
        assert_eq!(ask(), answered);
        edit(&|reader| {
            reader.portal_edits.add(LOT, nowhere(9), 1, 0, 0);
        });
        assert_eq!(ask(), (None, None));
    });
}

/// A street of Lunar Lakes runs through a lot. There the lot decides about an
/// object, and a refusal of the lot leaves the search without a place.
#[test]
fn a_street_through_a_lot_offers_only_the_places_the_lot_allows() {
    use crate::road_network::Roads;
    use crate::saved_native_reader::offscreen_road::object_place;
    use oh_formats::world_roads::{Link, Spline, WorldRoads};

    // The rim of a houseboat allows no Sim.
    with_lot_kind([0., 5., 0., 0.], true, |_| {
        let search = |x: f32| {
            let street = Spline {
                points: [-7.5, -2.5, 2.5, 7.5].map(|step| [x + step, -4.]),
                texture_set: 0,
                flag: false,
                flag_b: false,
                flag_c: false,
                links: vec![Link {
                    slot: 1,
                    object: 1,
                    other_slot: 0,
                }],
            };
            let mut readers = READERS.lock().unwrap();
            let routing = readers.active.as_mut().unwrap().routing.as_mut();
            routing.unwrap().roads = Some(Roads::new(WorldRoads {
                roads: vec![street],
                ..Default::default()
            }));
            drop(readers);
            // The pavement lies 5.5 m beside the middle of the street.
            let place = object_place(7, [x, 5., 5.], 4, 5.5).expect("a refused search");
            place.map(|place| place.position[0])
        };
        assert_eq!(search(2.5), Some(2.5));
        assert_eq!(search(0.5), None);
        let readers = READERS.lock().unwrap();
        assert!(readers.active.as_ref().unwrap().unimplemented.is_empty());
    });
}
