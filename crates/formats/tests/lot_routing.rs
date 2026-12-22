use oh_dbpf::{Package, Tgi};
use oh_formats::{lot_routing, types};
use proptest::prelude::*;
use std::{env, path::PathBuf};

fn put_floats(bytes: &mut [u8], offset: usize, values: impl IntoIterator<Item = f32>) {
    for (value, chunk) in values.into_iter().zip(bytes[offset..].chunks_exact_mut(4)) {
        chunk.copy_from_slice(&value.to_le_bytes());
    }
}

fn fixture() -> Vec<u8> {
    let mut bytes = [5u32, 2, 11, 223]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    let mut placement = vec![0; 223];
    placement[..4].copy_from_slice(&110u32.to_le_bytes());
    placement[4..12].copy_from_slice(&42u64.to_le_bytes());
    placement[24..28].copy_from_slice(&3i32.to_le_bytes());
    put_floats(
        &mut placement,
        43,
        [
            0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 20.0, -3.0, -10.0, 1.0,
        ],
    );
    put_floats(
        &mut placement,
        107,
        [
            0.0, 0.0, -1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 10.0, 3.0, 20.0, 1.0,
        ],
    );
    put_floats(&mut placement, 207, [-0.5, -0.5, 5.5, 7.5]);
    bytes.extend(placement);

    bytes.extend([10u32, 1].into_iter().flat_map(u32::to_le_bytes));
    let mut portal = vec![0; 102];
    portal[4..12].copy_from_slice(&0x031205u64.to_le_bytes());
    portal[48..52].copy_from_slice(&0xb828u32.to_le_bytes());
    portal[60..64].copy_from_slice(&0xb828u32.to_le_bytes());
    put_floats(&mut portal, 16, [0.0, 3.0]);
    put_floats(&mut portal, 86, [13.0, 20.3]);
    bytes.extend(portal);

    bytes.extend([0; 12]);
    bytes
}

#[test]
fn ground_material_precedes_the_optional_terrain_level_mask() {
    for version in [8u32, 9, 10, 11] {
        let mut bytes = fixture();
        let words = [93u32, 12, 4];
        let count = (version.min(10) - 7) as usize;
        bytes.splice(
            239..239,
            words[..count].iter().copied().flat_map(u32::to_le_bytes),
        );
        bytes[8..12].copy_from_slice(&version.to_le_bytes());
        bytes[12..16].copy_from_slice(&(223u32 + 4 * count as u32).to_le_bytes());
        let lot = lot_routing::parse(&bytes).unwrap().placement();
        assert_eq!(lot.ground_material(), if version < 9 { 0 } else { 12 });
        assert_eq!(lot.terrain_footprints_ready(2), version >= 10);
    }
}

#[test]
fn terrain_footprint_mask_counts_from_the_saved_basement() {
    let mut bytes = fixture();
    assert!(!lot_routing::parse(&bytes)
        .unwrap()
        .placement()
        .terrain_footprints_ready(0));
    bytes[16 + 36..16 + 40].copy_from_slice(&(-1i32).to_le_bytes());
    bytes.splice(
        16 + 223..16 + 223,
        [0u32, 0, 2].into_iter().flat_map(u32::to_le_bytes),
    );
    bytes[12..16].copy_from_slice(&235u32.to_le_bytes());
    for version in [9u32, 10, 11] {
        bytes[8..12].copy_from_slice(&version.to_le_bytes());
        let lot = lot_routing::parse(&bytes).unwrap().placement();
        assert!(!lot.terrain_footprints_ready(-1));
        assert_eq!(lot.terrain_footprints_ready(0), version >= 10);
        assert!(!lot.terrain_footprints_ready(1));
    }
}

#[test]
fn transforms_with_saved_row_vector_affines_and_reads_boundary_portal_pair() {
    let bytes = fixture();
    let lot = lot_routing::parse(&bytes).unwrap();
    let placement = lot.placement();
    assert_eq!(placement.id(), 42);
    // The main entrance is the portal owned by `3 << 16 | 0x1205`.
    assert_eq!(placement.main_entrance(), 3);
    assert_eq!(placement.local_bounds(), [-0.5, -0.5, 5.5, 7.5]);
    assert_eq!(placement.local_to_world([1.0, 0.0, 5.0]), [15.0, 3.0, 19.0]);
    assert_eq!(placement.world_to_local([15.0, 3.0, 19.0]), [1.0, 0.0, 5.0]);
    assert!(placement.contains_world_xz([15.0, 3.0, 19.0]));
    assert!(!placement.contains_world_xz([15.0, 3.0, 21.0]));

    let portals = lot.boundary_portals().unwrap();
    assert_eq!(portals.len(), 1);
    assert_eq!(portals[0].id, 0x031205);
    assert_eq!(portals[0].lot_xz, [0.0, 3.0]);
    assert_eq!(portals[0].world_xz, [13.0, 20.3]);
}

#[test]
fn placement_bounds_follow_all_references() {
    let mut bytes = fixture();
    bytes[12..16].copy_from_slice(&231u32.to_le_bytes());
    bytes[211..215].copy_from_slice(&2u32.to_le_bytes());
    bytes.splice(215..215, [11u32, 12].into_iter().flat_map(u32::to_le_bytes));
    let placement = lot_routing::parse(&bytes).unwrap().placement();
    assert_eq!(placement.local_bounds(), [-0.5, -0.5, 5.5, 7.5]);
    bytes[211..215].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        lot_routing::parse(&bytes),
        Err(lot_routing::Error::Placement)
    ));
}

#[test]
fn reads_costs_across_variable_length_records() {
    let mut bytes = fixture();
    let first = 16 + 223 + 8;
    let second = bytes[first..first + 102].to_vec();
    bytes[first + 98..first + 102].copy_from_slice(&2u32.to_le_bytes());
    bytes.splice(
        first + 102..first + 102,
        [0x55; 112].into_iter().chain(second),
    );
    bytes[16..20].copy_from_slice(&324u32.to_le_bytes());
    bytes[first - 4..first].copy_from_slice(&2u32.to_le_bytes());
    let next = first + 102 + 112;
    bytes[next + 4..next + 12].copy_from_slice(&901u64.to_le_bytes());
    put_floats(&mut bytes, next + 40, [3.5]);
    let costs = lot_routing::parse(&bytes).unwrap().portal_costs().unwrap();
    assert_eq!(costs.len(), 2);
    assert_eq!((costs[1].owner, costs[1].cost), (901, 3.5));
    bytes[next + 98..next + 102].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        lot_routing::parse(&bytes).unwrap().portal_costs(),
        Err(lot_routing::Error::PortalSection)
    );
}

#[test]
fn older_portal_records_end_before_the_door_and_the_variants() {
    // The fields that a version adds: the wider permissions and the variants
    // in 6, the door in 10.
    for (version, size) in [(5u32, 90), (6, 98), (9, 98)] {
        let mut bytes = fixture();
        let first = 16 + 223 + 8;
        bytes.splice(first + size..first + 102, []);
        put_floats(&mut bytes, first + 40, [2.5]);
        bytes[first + 36..first + 40].copy_from_slice(&(-1i32).to_le_bytes());
        if version >= 6 {
            bytes[first + 94..first + 98].copy_from_slice(&0u32.to_le_bytes());
        }
        let record = bytes[first..first + size].to_vec();
        bytes.splice(first..first, record);
        bytes[first - 8..first - 4].copy_from_slice(&version.to_le_bytes());
        bytes[first - 4..first].copy_from_slice(&2u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&(8 + 2 * size as u32).to_le_bytes());
        let costs = lot_routing::parse(&bytes).unwrap().portal_costs().unwrap();
        assert_eq!(costs.len(), 2, "version {version}");
        assert_eq!(costs[0], costs[1]);
        assert_eq!((costs[1].owner, costs[1].cost), (0x031205, 2.5));
        assert_eq!(costs[1].end.level, -1);
        bytes[first - 8..first - 4].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(
            lot_routing::parse(&bytes).unwrap().portal_costs(),
            Err(lot_routing::Error::PortalSection)
        );
    }
}

#[test]
fn rejects_short_sections_and_does_not_read_unverified_portal_layouts() {
    let mut bytes = fixture();
    for length in 0..bytes.len() {
        assert!(lot_routing::parse(&bytes[..length]).is_err());
    }
    bytes[16 + 223 + 8 + 60] = 0;
    assert_eq!(
        lot_routing::parse(&bytes).unwrap().boundary_portals(),
        Err(lot_routing::Error::PortalSection)
    );
}

proptest! {
    #[test]
    fn malformed_lot_locations_do_not_panic(
        raw in prop::collection::vec(any::<u8>(), 0..512),
        mutations in prop::collection::vec((any::<usize>(), any::<u8>()), 0..16),
    ) {
        let mut sample = fixture();
        for (offset, value) in mutations {
            let index = offset % sample.len();
            sample[index] ^= value;
        }
        for input in [&raw, &sample] {
            if let Ok(lot) = lot_routing::parse(input) {
                let _ = lot.boundary_portals();
                let _ = lot.portal_costs();
                if let Ok(geometry) = lot.geometry() {
                    let _ = lot.levels(&geometry);
                }
            }
        }
    }
}

#[test]
#[ignore = "requires an installed world in OPENHOOD_TEST_INSTALLED_WORLD"]
fn restores_installed_lot_geometry_and_its_level_references() {
    let file =
        env::var_os("OPENHOOD_TEST_INSTALLED_WORLD").expect("set OPENHOOD_TEST_INSTALLED_WORLD");
    let package = Package::open(PathBuf::from(file)).unwrap();
    let mut lots = 0;
    let mut levels = 0;
    for entry in package
        .entries()
        .iter()
        .filter(|e| e.tgi.type_id == types::LOT_LOCATION)
    {
        let bytes = package.read(entry).unwrap();
        let routing = lot_routing::parse(&bytes).unwrap();
        let geometry = routing
            .geometry()
            .unwrap_or_else(|e| panic!("{:016x}: {e}", entry.tgi.instance));
        levels += routing
            .levels(&geometry)
            .unwrap_or_else(|e| panic!("{:016x}: {e}", entry.tgi.instance))
            .len();
        lots += 1;
    }
    eprintln!("{lots} lot registers, {levels} routing levels");
    assert!(lots > 0 && levels > 0);
}

#[test]
#[ignore = "requires the Aurora Skies P01 saved world"]
fn restores_geometry_indices_and_the_saved_door_shape() {
    let file = env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("set OPENHOOD_TEST_SAVE_WORLD");
    let package = Package::open(PathBuf::from(file)).unwrap();
    let mut lots = 0;
    let mut tested = 0;
    for entry in package
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LOT_LOCATION)
    {
        let bytes = package.read(entry).unwrap();
        let geometry = lot_routing::parse(&bytes).unwrap().geometry().unwrap();
        lots += 1;
        for shape in geometry
            .object_shapes()
            .filter(|s| s.owner == 0x880f_00e0_9464_10b0)
        {
            assert_eq!(shape.lot, entry.tgi.instance);
            assert_eq!(shape.index, 955);
            assert_eq!(geometry.record(shape.index).unwrap().kind, 4);
            assert_eq!(geometry.owner(shape.index), Some(shape.owner));
            assert_eq!((shape.flags, shape.selector()), (0x0e01_0900, 9));
            assert_eq!(shape.groups.len(), 3);
            assert_eq!(shape.groups[0].contours.len(), 1);
            assert_eq!(shape.groups[0].contours[0].len(), 4);
            assert!(
                shape.groups[0].cached,
                "door contour cache is not initialized"
            );
            assert!(shape.clearance.is_finite());
            for [x, z] in &shape.groups[0].contours[0] {
                let [min_x, min_z, max_x, max_z] = shape.groups[0].bounds;
                assert!((min_x..=max_x).contains(x));
                assert!((min_z..=max_z).contains(z));
            }
            assert!(shape.groups[1..]
                .iter()
                .all(|group| group.contours.is_empty()));
            tested += 1;
        }
    }
    assert_eq!((lots, tested), (84, 1));
}

#[test]
#[ignore = "requires the Aurora Skies P01 saved world"]
fn restores_the_saved_door_portal_cost() {
    let file = env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("set OPENHOOD_TEST_SAVE_WORLD");
    let package = Package::open(PathBuf::from(file)).unwrap();
    let mut matching = Vec::new();
    for entry in package
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LOT_LOCATION)
    {
        let bytes = package.read(entry).unwrap();
        let lot = lot_routing::parse(&bytes).unwrap();
        for portal in lot.portal_costs().unwrap() {
            if portal.owner == 0x880f_00e0_9464_10b0 {
                matching.push((lot.placement().id(), portal.cost));
            }
        }
    }
    assert_eq!(matching, [(0xae66_0050_4969_0af0, 1.0)]);
}

#[test]
#[ignore = "requires the locally installed game and its Aurora Skies P01 save"]
fn identifies_saved_portals_at_the_ground_lot_boundary() {
    assert!(
        PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").expect("set OPENHOOD_GAME_DIR")).is_dir()
    );
    let key = Tgi {
        type_id: types::LOT_LOCATION,
        group: 0,
        instance: 0xae66_0050_4969_0b80,
    };
    for variable in ["OPENHOOD_TEST_SAVE_WORLD", "OPENHOOD_TEST_INSTALLED_WORLD"] {
        let package = Package::open(PathBuf::from(env::var_os(variable).expect(variable))).unwrap();
        for entry in package
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == key.type_id)
        {
            let bytes = package.read(entry).unwrap();
            let placement = lot_routing::parse(&bytes)
                .unwrap_or_else(|error| panic!("lot {:016X}: {error}", entry.tgi.instance))
                .placement();
            assert_eq!(placement.id(), entry.tgi.instance);
            assert!(
                !placement.contains_world_xz([761.2871, 16.76712, 1222.3741]),
                "route 117 actor is inside lot {:016X}",
                placement.id()
            );
        }
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .unwrap();
        let bytes = package.read(entry).unwrap();
        let lot = lot_routing::parse(&bytes).unwrap();
        let placement = lot.placement();
        assert_eq!(placement.id(), key.instance);
        let portals = lot.boundary_portals().unwrap();
        assert_eq!(portals.len(), 46);
        for portal in portals {
            let [world_x, world_z] = portal.world_xz;
            let world_local = placement.world_to_local([world_x, 0.0, world_z]);
            let lot_world = placement.local_to_world([portal.lot_xz[0], 0.0, portal.lot_xz[1]]);
            let round_trip = placement.world_to_local(lot_world);
            assert!((round_trip[0] - portal.lot_xz[0]).abs() < 0.01);
            assert!((round_trip[2] - portal.lot_xz[1]).abs() < 0.01);
            let displacement =
                (world_local[0] - portal.lot_xz[0]).hypot(world_local[2] - portal.lot_xz[1]);
            assert!((0.25..0.45).contains(&displacement));
        }
    }
}
