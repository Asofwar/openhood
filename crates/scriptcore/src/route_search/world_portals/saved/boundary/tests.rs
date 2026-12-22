use super::*;

#[test]
fn road_probes_follow_the_rotated_lot_axes_and_exclude_the_one_metre_limit() {
    use crate::route_search::world_lot::tests::lot_package;
    let package = lot_package(0., [0, 0]);
    let mut view = LotView::read(&package, 0x77).unwrap();
    view.origin = [10., 5., 20.];
    view.sin = 1.;
    view.cos = 0.;
    view.depth = 4;
    assert_eq!(roadside(&view, [9.5, 20.5]), [7.5, 22.5]);
    assert_eq!(roadside(&view, [14.5, 17.5]), [16.5, 15.5]);
    assert_eq!(roadside(&view, [11., 19.]), [11., 19.]);
    assert_eq!(roadside(&view, [13., 19.]), [13., 19.]);
}

fn pattern(mask: u8, sectors: [u16; 4]) -> Paving {
    let header = [1u32, 1, 1, 1].into_iter().flat_map(u32::to_le_bytes);
    let patterns = header
        .clone()
        .chain(sectors.into_iter().flat_map(u16::to_le_bytes))
        .collect();
    Paving {
        patterns: Some(patterns),
        mask: Some(header.chain([mask]).collect()),
        floors: [(8, [1, 2, 3, 4])].into(),
        paint: vec![],
    }
}

fn coverage(nonzero: usize) -> Vec<u8> {
    [1u32, 4, 4, 16]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .chain([0, 0, 0])
        .chain((0..16).map(|i| u8::from(i < nonzero)))
        .collect()
}

#[test]
fn a_paved_strip_needs_a_uniform_pattern_and_all_floor_sectors() {
    let floor = Surface::Floor([1, 2, 3, 4]);
    let at = |p: Paving| p.sample([0, 0], 0, None).unwrap();
    assert_eq!(at(pattern(15, [8; 4])), Some(floor));
    assert_eq!(at(pattern(7, [8; 4])), None);
    assert_eq!(at(pattern(15, [8, 8, 8, 0])), None);
    assert_eq!(at(pattern(15, [8, 9, 8, 8])), None);
    assert_eq!(at(pattern(15, [0; 4])), None);
}

#[test]
fn terrain_uses_half_coverage_and_preserves_the_selected_layer() {
    let mut p = pattern(15, [8; 4]);
    p.paint = vec![coverage(7), coverage(8), coverage(9)];
    let sample = |p: &Paving, previous| p.sample([0, 0], 0, previous).unwrap();
    assert_eq!(sample(&p, None), Some(Surface::Floor([1, 2, 3, 4])));
    assert_eq!(sample(&p, Some(Surface::Paint(0))), None);
    assert_eq!(sample(&p, Some(Surface::Paint(2))), Some(Surface::Paint(2)));
    assert_eq!(sample(&p, Some(Surface::Floor([9, 2, 3, 4]))), None);
    p.mask = None;
    assert_eq!(sample(&p, None), Some(Surface::Paint(1)));
}

#[test]
fn malformed_mask_does_not_silently_turn_into_an_open_edge() {
    let mut p = pattern(0, [0; 4]);
    p.paint.push(vec![0; 8]);
    assert_eq!(p.sample([0, 0], 0, None), Err(Unsupported));
}

#[test]
fn local_floor_indices_resolve_to_resource_keys_and_paint_follows_the_approach_order() {
    let id = 0x77;
    let key = |type_id, group| Tgi {
        type_id,
        group,
        instance: id,
    };
    let mut keys = vec![3, 0, 0, 3, 0, 0, 0];
    for (index, instance) in [(1u16, APPROACHES[3]), (2, APPROACHES[0]), (3, 99)] {
        keys.extend(types::DDS.to_le_bytes());
        keys.extend(0_u32.to_le_bytes());
        keys.extend(instance.to_le_bytes());
        keys.extend(index.to_le_bytes());
    }
    let mut palette = vec![0; 24];
    palette[0] = 4;
    palette[20] = 1;
    palette.extend([3_u16, 0, 0, 0].into_iter().flat_map(u16::to_le_bytes));
    palette.extend(8_u32.to_le_bytes());
    palette.extend(1_u32.to_le_bytes());
    let mut layers = [12_u32, 2]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    for i in 1u16..=2 {
        layers.extend(i.to_le_bytes());
        layers.extend(12_u32.to_le_bytes());
    }
    layers.extend([0; 8]);
    let data = pattern(15, [8; 4]);
    let mut writer = oh_dbpf::PackageWriter::new();
    for (tgi, bytes) in [
        (key(types::LOT_KEYS, 0), keys),
        (key(0x0553_ead4, 0x0093_d9d1), palette),
        (key(types::LOT_TERRAIN_LAYERS, 0), layers),
        (key(types::LOT_TERRAIN_PAINT, 0x00d4_daa4), coverage(10)),
        (key(types::LOT_TERRAIN_PAINT, 0x00d4_daa5), coverage(6)),
        (lot::floors::floor_mask_key(id), data.mask.unwrap()),
        (lot::floors::floor_pattern_key(id), data.patterns.unwrap()),
    ] {
        writer.add(tgi, &bytes, false).unwrap();
    }
    let package = Package::from_bytes(writer.finish().unwrap()).unwrap();
    let mut paving = Paving::read(&package, id).unwrap();
    assert_eq!(
        paving.sample([0, 0], 0, None),
        Ok(Some(Surface::Floor([99, 0, types::DDS, 0])))
    );
    paving.patterns = None;
    assert_eq!(paving.sample([0, 0], 0, None), Ok(Some(Surface::Paint(1))));
}

#[test]
fn boundary_checks_observe_replaced_geometry_and_conditional_obstacles() {
    use crate::route_search::{
        geometry::tests::Fixture, planner::tunnels::TunnelFootprint, world::SavedSearchWorld,
        world_lot::tests::lot_package,
    };
    use oh_world::native_objects::NativeObjects;
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    for (kind, class, expected) in [
        (1, 0, true),
        (2, 0, false),
        (2, 8, true),
        (10, 8, false),
        (19, 0, true),
        (24, 0, true),
    ] {
        let mut fixture = Fixture::default();
        let shape = fixture.shape(3, kind, class, 1.0, 0);
        fixture.leaf(0, &[(shape, u64::MAX)]);
        let mut table = fixture.lot();
        table.connectivity_mut().lot_id = 0x77;
        world.portals = Arc::from([(0x77, table)]);
        let map = world.lot_portals(0x77, None).unwrap();
        let mut cache = PortalCheckCache::default();
        let test = |cache: &PortalCheckCache| {
            let boundary = Boundary {
                map: &map,
                level: map.geometry().unwrap().active_level(-1, cache).unwrap(),
                cache: cache.clone(),
                paving: OnceCell::new(),
            };
            boundary
                .occupied(&map.lot.connectivity, [[0., 0.], [0.5, 0.5]])
                .unwrap()
        };
        assert_eq!(test(&cache), expected);
        if matches!(kind, 19 | 24) {
            cache.removed_footprints.push(101);
            assert!(!test(&cache));
            cache.footprints.push(TunnelFootprint {
                lot_id: 73,
                id: 101,
                kind: kind as u8,
                level: -1,
                polygon: [[0., 0.], [0., 0.5], [0.5, 0.5], [0.5, 0.]],
                cost: 1.,
                class: 0,
            });
            assert!(test(&cache));
        }
    }
}
