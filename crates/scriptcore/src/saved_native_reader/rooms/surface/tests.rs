use super::super::features;
use super::*;
use crate::{
    route_search::{
        geometry::tests::Fixture, height::terrain::Terrain, world_lot::tests::lot_package,
    },
    save_resource_scope::mount_saved_world,
    saved_lot_groups::SavedLotBinding,
    saved_native_reader::{routes::direct_test::flat_ground, SavedNativeReader, TEST_WORLD},
    saved_world_routing::routing_fixture,
};
use oh_dbpf::PackageWriter;
use oh_formats::{catalog_wall, lot::floors, lot_routing};
use oh_world::native_objects::NativeObjects;

const ID: u64 = 0x8511_2233_4455_0077;

fn location(base: u32, mask: u64) -> Vec<u8> {
    let mut lot = Fixture::on_floor(0);
    let entry = lot.shape(9, 22, 0, 1., 0);
    // One subdivision makes each occupancy bit a half-metre square.
    lot.branch(0b1000);
    lot.leaf(0, &[(entry, mask)]);
    let mut bytes = lot.bytes();
    bytes[20..28].copy_from_slice(&ID.to_le_bytes());
    bytes[259..263].copy_from_slice(&base.to_le_bytes());
    bytes[263..267].copy_from_slice(&3u32.to_le_bytes());
    let material = bytes.len() - 9;
    bytes[material] = 3;
    bytes
}

#[test]
fn material_contours_apply_only_to_the_selected_part_before_the_lot_default() {
    let bytes = location(2, 1 << (3 + 8 * 2));
    let lot = crate::route_search::world_portals::LotPortals::read(&bytes, false).unwrap();
    let geometry = lot.geometry.unwrap();
    assert_eq!(material(&geometry, Part::at([0.5, 0.1], 0)), Ok(3));
    assert_eq!(material(&geometry, Part::at([0.5, 0.5], 0)), Ok(2));
    assert_eq!(material(&geometry, Part::at([0.5, 0.1], 1)), Ok(0));
}

fn package(location: &[u8], water: f32) -> Result<Package> {
    let key = |type_id, group| Tgi {
        type_id,
        group,
        instance: ID,
    };
    let mut writer = PackageWriter::new();
    let base = lot_package(0., [0, 1]);
    for entry in base.entries() {
        let tgi = Tgi {
            instance: ID,
            ..entry.tgi
        };
        let mut bytes = base.read(entry)?.into_owned();
        if tgi == floors::floor_pattern_key(ID) {
            // First two sectors of the upper tile are finished. The third
            // is a hole and the fourth has an empty product key.
            for (i, value) in [1u16, 2, 3, 4].into_iter().enumerate() {
                bytes[48 + 2 * i..50 + 2 * i].copy_from_slice(&value.to_le_bytes());
            }
        }
        writer.add(tgi, &bytes, false)?;
    }
    let mut heights = [1u32, 3, 3]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    heights.extend([water; 9].into_iter().flat_map(f32::to_le_bytes));
    writer.add(floors::terrain_grid_key(ID), &heights, false)?;
    writer.add(key(types::LOT_LOCATION, 0), location, false)?;
    let mut palette = [4u32, 0, 0, 0, 0, 4]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    let mut keys = vec![3, 0, 0, 4, 0, 0, 0];
    for (index, kind, instance) in [
        (1u16, catalog_wall::FINISH_TYPE, 1u64),
        (2, catalog_wall::FINISH_TYPE, 2),
        (3, 0xdead, 0xdead),
        (4, 0, 0),
    ] {
        let product = Tgi {
            type_id: kind,
            group: 0,
            instance,
        };
        keys.extend(kind.to_le_bytes());
        keys.extend(product.group.to_le_bytes());
        keys.extend(instance.to_le_bytes());
        keys.extend(index.to_le_bytes());
        palette.extend([index, 4, 4, 4].into_iter().flat_map(u16::to_le_bytes));
        palette.extend([u32::from(index), 1].into_iter().flat_map(u32::to_le_bytes));
        if kind == catalog_wall::FINISH_TYPE {
            let text = if index == 1 { "材質Т" } else { "" };
            writer.add(
                product,
                &super::super::tests::finish_with_material(6, text),
                false,
            )?;
        }
    }
    writer.add(key(types::LOT_KEYS, 0), &keys, false)?;
    writer.add(key(0x0553_ead4, 0x0093_d9d1), &palette, false)?;
    let mut mask = [1u32, 4, 4, 0, 0x8000_0000]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    mask.push(1);
    writer.add(
        Tgi {
            type_id: types::LOT_TERRAIN_PAINT,
            group: 0,
            instance: 1,
        },
        &mask,
        false,
    )?;
    let mut names = String::from("<Table>");
    for i in 0..=terrain_surface::PUDDLE {
        names.push_str(&format!("<TerrainType name=\"kind{i}\"/>"));
    }
    names.push_str("</Table>");
    writer.add(terrain_types_key(), names.as_bytes(), false)?;
    let pattern = Tgi {
        type_id: types::XML,
        group: 0,
        instance: 0x99,
    };
    writer.add(pattern, br#"<complate surfaceMaterial="Lino"/>"#, false)?;
    Ok(Package::from_bytes(writer.finish()?)?)
}

#[allow(unsafe_code)]
fn read(id: u64, point: [f32; 3]) -> Option<String> {
    extern "system" {
        fn CoTaskMemFree(block: *mut c_void);
    }
    let block = name(id, point);
    if block.is_null() {
        return None;
    }
    let mut units = Vec::new();
    // The native caller owns a terminated UTF-16 buffer allocated by task_string.
    unsafe {
        let text = block.cast::<u16>();
        while *text.add(units.len()) != 0 {
            units.push(*text.add(units.len()));
        }
        CoTaskMemFree(block);
    }
    Some(String::from_utf16(&units).unwrap())
}

/// The word of a step at a point.
pub(in crate::saved_native_reader::rooms) fn step(point: [f32; 3]) -> String {
    let package = crate::save_resource_scope::active_package()
        .unwrap()
        .unwrap();
    let mut readers = crate::saved_native_reader::READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let ground = crate::saved_native_reader::footsteps::under(reader, &package, point).unwrap();
    assert_eq!(ground.rugs, [0; 0]);
    ground.bare.unwrap()
}

#[test]
fn world_material_follows_finish_water_live_puddles_and_cached_ground() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for wet in [0., 0.01] {
        let location = location(0, 0);
        let package = package(&location, wet)?;
        let mut routing = routing_fixture(0, false);
        routing
            .lots
            .push(lot_routing::parse(&location)?.placement());
        let (ground, map) = flat_ground();
        routing.terrain = Terrain::read(&package, &ground, &map)?;
        routing.heightmap = map;
        routing.sea_level = Some(2.);
        let _resources = mount_saved_world(package.into(), None, None)?;
        let _reader = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![SavedLotBinding {
                id: ID,
                editable: 1,
                reserved: 0,
            }],
            Default::default(),
            Some(routing),
        )?;
        let noise = crate::rain_puddles::Noise::new(1, vec![255]).unwrap();
        let rain = |p| crate::saved_native_reader::puddles::rain_at(p, &noise, 1.);
        assert_eq!(rain([1.5, 5., 0.1]), Ok(wet == 0.));
        // Bare ground stays open under the floor above it.
        assert_eq!(rain([0.5, 5., 0.1]), Ok(wet == 0.));
        assert_eq!(rain([0.5, 8., 0.1]), Ok(false));
        assert_eq!(rain([0.9, 8., 0.5]), Ok(true));
        assert_eq!(rain([2.124, 5., 0.5]), Ok(false));
        assert_eq!(rain([2.125, 5., 0.5]), Ok(true));
        assert_eq!(rain([2.125, 2., 0.5]), Ok(true));
        assert_eq!(rain([2.125, 1.999, 0.5]), Ok(false));
        assert_eq!(read(0x77, [0.5, 8., 0.1]), None);
        assert_eq!(read(ID, [0.5, 8., 0.1]).as_deref(), Some("材質Т"));
        assert_eq!(terrain_surface::index(0.5, 0.1, 1), 6);
        assert_eq!(
            terrain_surface::index(0.5, 0.1, 0),
            if wet == 0. { 1 } else { 37 }
        );
        assert_eq!(step([0.5, 8., 0.1]), "材質Т");
        // A floor laid in this session: its pattern, else its product.
        let product = Tgi {
            type_id: catalog_wall::FINISH_TYPE,
            group: 0,
            instance: 1,
        };
        let lay = |floor| crate::design::swap::lay_floor(ID, 1, [0, 0], 0, floor);
        let design = |pattern: &str| {
            let xml = format!(
                r#"<preset><complate name="floor" reskey="key:0333406C:00000000:0000000000000001">{pattern}</complate></preset>"#
            );
            Some((product, Some(xml)))
        };
        lay(design(
            r#"<pattern name="weave" reskey="key:0333406C:00000000:0000000000000099" variable="Pattern A"/>"#,
        ));
        assert_eq!(step([0.5, 8., 0.1]), "lino");
        lay(design(""));
        assert_eq!(step([0.5, 8., 0.1]), "材質Т");
        lay(Some((product, None)));
        assert_eq!(step([0.5, 8., 0.1]), "材質Т");
        lay(None);
        // A product without a material, a product nobody knows, an empty key.
        assert_eq!(step([0.9, 8., 0.5]), "cpet");
        assert_eq!(step([0.5, 8., 0.5]), "cpet");
        assert_eq!(step([0.1, 8., 0.5]), "generic");
        // The material map of the world has concrete here, but a step on a
        // lot does not ask it.
        assert_eq!(
            step([0.5, 5., 0.1]),
            if wet == 0. { "generic" } else { "puddle" }
        );
        assert_eq!(read(ID, [0.9, 8., 0.5]).as_deref(), Some(""));
        assert_eq!(read(ID, [0.5, 8., 0.5]), None);
        assert_eq!(read(ID, [0.1, 8., 0.5]).as_deref(), Some("kind0"));
        assert_eq!(read(ID, [-0.001, 5., 0.1]), None);
        assert_eq!(read(ID, [2.001, 5., 0.1]), None);
        let ground = if wet == 0. { "kind1" } else { "kind37" };
        assert_eq!(read(ID, [2., 5., 0.1]).as_deref(), Some(ground));
        let sample = || read(ID, [0.5, 5., 0.1]);
        assert_eq!(sample().as_deref(), Some(ground));
        features::set(ID, [0; 12], 1, true, 0x8000);
        assert_eq!(step([0.5, 5., 0.1]), "puddle");
        assert_eq!(
            terrain_surface::index(0.5, 0.1, 0),
            if wet == 0. { 38 } else { 37 }
        );
        assert_eq!(
            sample().as_deref(),
            Some(if wet == 0. { "kind38" } else { "kind37" })
        );
        features::set(ID, [0; 12], 1, false, 0x8000);
        assert_eq!(
            terrain_surface::index(0.5, 0.1, 0),
            if wet == 0. { 1 } else { 37 }
        );
        assert_eq!(sample().as_deref(), Some(ground));
    }
    Ok(())
}

/// Sunset Valley saves half of its lots before anybody asked for their
/// ground, so their records have no contours and no commonest material.
#[test]
fn a_lot_saved_without_contours_answers_with_its_own_ground() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // The ground is cut out of the whole lot, or it is all there.
    for (ground, expected) in [(0u8, 35), (15, 1)] {
        let mut location = location(0, 0);
        // The levels that have their contours.
        location[263..267].fill(0);
        let mut writer = PackageWriter::new();
        let base = package(&location, 0.)?;
        for entry in base.entries() {
            let mut bytes = base.read(entry)?.into_owned();
            if entry.tgi == floors::floor_mask_key(ID) {
                bytes[16..20].fill(ground);
            }
            writer.add(entry.tgi, &bytes, false)?;
        }
        let package = Package::from_bytes(writer.finish()?)?;
        let mut routing = routing_fixture(0, false);
        routing
            .lots
            .push(lot_routing::parse(&location)?.placement());
        let (blank, map) = flat_ground();
        routing.terrain = Terrain::read(&package, &blank, &map)?;
        routing.heightmap = map;
        // The sea is all around the lot.
        routing.sea_level = Some(2.);
        routing.extents = Some([0., 0., 256., 256.]);
        let _resources = mount_saved_world(package.into(), None, None)?;
        let _reader = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![SavedLotBinding {
                id: ID,
                editable: 1,
                reserved: 0,
            }],
            Default::default(),
            Some(routing),
        )?;
        assert_eq!(terrain_surface::index(0.5, 0.1, 0), expected);
        // A floor answers by itself, and a hole in it has nothing to say.
        assert_eq!(terrain_surface::index(0.5, 0.1, 1), 6);
        assert_eq!(terrain_surface::index(0.5, 0.9, 1), 0);
        // Routes to the lot in focus go by the outlines of its materials.
        crate::saved_native_reader::lot_focus::set_focus_lot(ID);
        let readers = crate::saved_native_reader::READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let drawn = &reader.routing.as_ref().unwrap().grounds()[&ID];
        let patches: Vec<_> = drawn.patches.iter().collect();
        if ground == 0 {
            assert!(patches.is_empty(), "{patches:?}");
        } else {
            let [patch] = patches[..] else {
                panic!("{patches:?}");
            };
            assert_eq!((patch.material, patch.cost), (1, 1.));
            assert_eq!(patch.contour, [[0., 0.], [2., 0.], [2., 2.], [0., 2.]]);
        }
        drop(readers);
        assert!(crate::saved_native_reader::take_refusals().is_empty());
        // A house of the library brings a ground of its own.
        crate::saved_native_reader::inventory::finish_lot(ID, &[]);
        let readers = crate::saved_native_reader::READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        assert!(reader.routing.as_ref().unwrap().grounds().is_empty());
    }
    Ok(())
}

#[test]
fn names_keep_table_order_and_original_text() {
    let xml = "<Root><TerrainType name=\"X\"/><TerrainType name=\"Я &amp; Z\"><Texture/></TerrainType></Root>";
    assert_eq!(terrain_name(xml.as_bytes(), 0).unwrap(), "X");
    assert_eq!(terrain_name(xml.as_bytes(), 1).unwrap(), "Я & Z");
    assert_eq!(terrain_name(xml.as_bytes(), 2).unwrap(), "Unknown");
}

#[test]
fn ground_costs_are_named_in_tenths() {
    let xml = r#"<Table><TerrainType name="A" cost="10.0"><Texture name="T"/></TerrainType>
        <TerrainType name="B" cost="25.0"/><TerrainType name="C"/></Table>"#;
    assert_eq!(costs(xml.as_bytes()).unwrap(), [1., 2.5, 1.]);
}
