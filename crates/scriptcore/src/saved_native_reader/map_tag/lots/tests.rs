use super::*;
use crate::route_search::world_lot::tests::lot_package;

fn peak(shape: RoofShape, base: f32, size: [f32; 2]) -> Option<f32> {
    peaks::height(shape, base, size, None)
}

#[test]
fn the_highest_roof_uses_its_style_and_floor_but_a_dive_site_uses_sea_level() -> Result<()> {
    let source = lot_package(-1., [0, 0]);
    let key = |type_id| Tgi {
        type_id,
        group: 0,
        instance: 0x77,
    };
    let package = |dive: bool, product: u64| -> Result<Package> {
        let mut writer = oh_dbpf::PackageWriter::new();
        for entry in source.entries() {
            let mut data = source.read(entry)?.into_owned();
            if dive && entry.tgi.type_id == types::LDES {
                let class = data.len() - lot::parse_description(&data)?.tail.len() - 20;
                data[class..class + 4].copy_from_slice(&1_u32.to_le_bytes());
                data[class + 4..class + 8].copy_from_slice(&0x50_u32.to_le_bytes());
            }
            writer.add(entry.tgi, &data, false)?;
        }
        let words = |values: &[u32]| {
            values
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>()
        };
        let mut keys = vec![3, 0, 0];
        keys.extend(words(&[1, types::ROOF_STYLE, 0, 0x77, 0]));
        keys.extend(5_u16.to_le_bytes());
        writer.add(key(types::LOT_KEYS), &keys, false)?;
        let style = words(&[2, 24, 0, 1, 0, 0, 0.5_f32.to_bits(), 0]);
        let style_key = Tgi {
            instance: product,
            ..key(types::ROOF_STYLE)
        };
        writer.add(style_key, &style, false)?;
        let mut roof = words(&[5, 0, 0.5_f32.to_bits(), 0, 0]);
        roof.push(1);
        roof.extend(2_u32.to_le_bytes());
        for level in [1, 0] {
            roof.extend(words(&[
                level + 1,
                0,
                0,
                level,
                2_f32.to_bits(),
                2_f32.to_bits(),
                level,
            ]));
            roof.extend(5_u16.to_le_bytes());
            roof.extend(0.5_f32.to_le_bytes());
        }
        writer.add(key(types::LOT_ROOF), &roof, false)?;
        Ok(Package::from_bytes(writer.finish()?)?)
    };
    let [min, max] = bounds(&package(false, 0x77)?, 0x77, Some(7.))?;
    assert_eq!(min, [0., 4., 0.]);
    assert!((max[1] - 8.58).abs() < 1e-5);
    // Without its product the roof is a gable, which this one is anyway.
    let missing = bounds(&package(false, 0xA4A4_0594_A5F2_C200)?, 0x77, Some(7.))?;
    assert_eq!(missing, [min, max]);
    let dive = package(true, 0x77)?;
    assert_eq!(
        bounds(&dive, 0x77, Some(7.))?,
        [[0., 7., 0.], [2., 7.75, 2.]]
    );
    assert_eq!(bounds(&dive, 0x77, None)?[0][1], 10.);
    Ok(())
}

#[test]
fn pagodas_select_each_profile_by_ordinal_and_interpolate_the_turned_ridge() {
    let profiles = peaks::Profiles::parse(
        "[PagodaGableCurves]\nfirst = (0,1) (1,1)\nsecond = (0,0) (1,2) ; rising\n\
        [PagodaHalfGableCurves]\nonly = (0,0) (1,1)\n\
        [PagodaHippedCenterCurves]\nonly = (0,0) (1,0.25)\n\
        [PagodaMansardCenterCurves]\nonly = (0,0) (1,0.5)\n\
        [PagodaMansardCornerCurves]\nonly = (0,0) (1,0.125)",
        1,
    );
    let at = |kind, end| {
        let shape = RoofShape {
            kind,
            start: [10., 10.],
            end,
            rise: 0.5,
            square_ridge_x: true,
        };
        peaks::height(shape, 3., [40.; 2], Some(&profiles)).unwrap()
    };
    // Rectangular pagodas project 1.5 metres past each side except the cut.
    for (kind, expected) in [
        (18, 3. + 7.5 - 0.42),
        (19, 3. + 13.5 * 13. / 14. - 0.42),
        (20, 3. + 11. * 0.5 - 0.42),
        (21, 3. + 7.5 * 0.25 * 0.5),
        (27, 3. + 7.5 * 0.25 * 0.5),
    ] {
        let actual = at(kind, [20., 14.]);
        assert!(
            (actual - expected).abs() < 1e-5,
            "{kind}: {actual} vs {expected}"
        );
    }
    assert!((at(27, [20., 18.]) - (3. + 7.4 * 0.25 - 0.42)).abs() < 1e-5);
    let factor = 0.5 * std::f32::consts::FRAC_1_SQRT_2;
    for (kind, steps, drop) in [
        (23, 25., 0.42),
        (24, 25. * 12. / 13., 0.42),
        (25, 24., 0.42),
        (26, 12.5 * 0.25, 0.),
        (28, (0.42 + 3.15) / 3. * 8.4 * 0.5, 0.42),
    ] {
        let actual = at(kind, [20., 10.]);
        let expected = 3. + steps * factor - drop;
        assert!(
            (actual - expected).abs() < 1e-5,
            "{kind}: {actual} vs {expected}"
        );
    }
}

#[test]
fn floor_extrema_exclude_unused_vertices_above_ground() -> Result<()> {
    let package = lot_package(-1., [0, 0]);
    let read = |type_id, group| {
        let data = package
            .entries()
            .iter()
            .find(|row| row.tgi.type_id == type_id && row.tgi.group == group)
            .unwrap();
        package.read(data).unwrap().into_owned()
    };
    let data = read(types::LDES, 0);
    let desc = lot::parse_description(&data)?;
    let key = floors::height_grid_key(0x77);
    let mut data = read(key.type_id, key.group);
    let key = floors::floor_pattern_key(0x77);
    let pattern = read(key.type_id, key.group);
    let patterns = PatternLayer::parse(&pattern)?;
    // Only tile (0, 0) has a covering on the upper level.
    let end = data.len();
    data[end - 4..].copy_from_slice(&100_f32.to_le_bytes());
    let grid = HeightGrid::parse(&data)?;
    assert_eq!(floor_range(&desc, &grid, Some(&patterns))?, [-1., 3.]);
    assert_eq!(floor_range(&desc, &grid, None)?, [-1., 100.]);
    Ok(())
}

#[test]
fn gables_hips_and_half_hips_report_the_native_peak() {
    let shape = |kind| RoofShape {
        kind,
        start: [10., 10.],
        end: [20., 14.],
        rise: 0.5,
        square_ridge_x: false,
    };
    for (kind, steps) in [(1, 5.), (2, 11.), (3, 9.), (5, 5.), (6, 9.)] {
        let actual = peak(shape(kind), 3., [32.; 2]).unwrap();
        let expected = 3. + steps * 0.5 - 0.42;
        assert!(
            (actual - expected).abs() < 1e-5,
            "{kind}: {actual} vs {expected}"
        );
    }
}

#[test]
fn a_rotated_lot_is_realigned_for_any_roof_and_keeps_the_highest_surface() {
    let at = |roof| {
        placed(
            [12., 3., -9.],
            std::f32::consts::FRAC_PI_4,
            [8., 4.],
            [-1., 4.],
            roof,
        )
    };
    let plain = at(None);
    let low = at(Some(2.));
    let high = at(Some(6.));
    assert_eq!([plain[0][1], plain[1][1]], [2., 7.]);
    assert_eq!(low[1][1], 7.);
    assert_eq!(high[1][1], 9.);
    let expected = 12. * std::f32::consts::FRAC_1_SQRT_2;
    for axis in [0, 2] {
        assert!((plain[1][axis] - plain[0][axis] - expected).abs() < 1e-5);
        assert!((low[1][axis] - low[0][axis] - 2. * expected).abs() < 1e-5);
        assert_eq!(high[0][axis], low[0][axis]);
    }
}

#[test]
fn round_and_octagonal_roofs_limit_the_radius_at_the_lot_edge() {
    let shape = |kind| RoofShape {
        kind,
        start: [0., 4.],
        end: [6., 12.],
        rise: 0.5,
        square_ridge_x: false,
    };
    for (kind, expected) in [
        (7, 4.5),
        (8, 6.),
        (9, 5.275),
        (22, 5.625),
        (29, 5.625),
        (30, 5.275),
    ] {
        let actual = peak(shape(kind), 3., [32.; 2]).unwrap();
        assert!(
            (actual - expected).abs() < 1e-5,
            "{kind}: {actual} vs {expected}"
        );
    }
    for kind in [29, 30] {
        let larger = RoofShape {
            end: [6., 14.],
            ..shape(kind)
        };
        assert_eq!(peak(larger, 3., [32.; 2]), Some(6.));
    }
}

#[test]
fn a_mansard_uses_a_fixed_slope_and_small_footprints_become_hips() {
    let shape = RoofShape {
        kind: 4,
        start: [2., 2.],
        end: [16., 16.],
        rise: 0.25,
        square_ridge_x: false,
    };
    let at = |shape| peak(shape, 3., [32.; 2]).unwrap();
    assert!((at(shape) - (3. + 7. * 0.5 - 0.42)).abs() < 1e-5);
    let small = RoofShape {
        end: [5., 7.],
        ..shape
    };
    assert_eq!(at(small), at(RoofShape { kind: 5, ..small }));
    let diamond = RoofShape {
        kind: 17,
        start: [8., 12.],
        end: [18., 12.],
        ..shape
    };
    let expected = 3. + 8. * 1.19 * 0.5 * std::f32::consts::FRAC_1_SQRT_2 - 0.42;
    assert!((at(diamond) - expected).abs() < 1e-5);
    let narrow = RoofShape {
        end: [16., 14.],
        ..diamond
    };
    assert_eq!(at(narrow), at(RoofShape { kind: 13, ..narrow }));
}
