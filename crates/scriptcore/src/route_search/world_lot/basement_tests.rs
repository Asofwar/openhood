use super::*;

fn lot_with_basement() -> LotView {
    let mut lot = LotView::read(&tests::lot_package(0.0, [0; 2]), 0x77).unwrap();
    lot.lowest = -3;
    lot
}

fn point(x: f32, z: f32) -> LotPoint {
    LotPoint { x, y: 0., z }
}

#[test]
fn basement_layers_descend_and_any_sector_marks_the_entire_tile() {
    let mut lot = lot_with_basement();
    let mut bytes: Vec<_> = [1_u32, 2, 2, 2]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    bytes.extend([0, 0xf0, 8, 0, 0, 1, 0, 0]);
    lot.basement = Ok(Some(bytes));
    for p in [point(1., 0.), point(1.9, 0.1), point(1.5, 0.9)] {
        assert_eq!(lot.basement_tile(p, -1), Ok(true));
        assert_eq!(lot.basement_tile(p, -2), Ok(false));
    }
    let other = point(0.5, 1.5);
    assert_eq!(lot.basement_tile(other, -1), Ok(false));
    assert_eq!(lot.basement_tile(other, -2), Ok(true));
    assert_eq!(lot.basement_tile(other, -3), Ok(false));
    assert_eq!(lot.basement_tile(point(257.25, 256.5), 255), Ok(true));
    assert_eq!(lot.basement_tile(point(1., f32::MAX), -1), Ok(true));
    assert_eq!(lot.basement_tile(point(1., f32::MIN), -1), Ok(false));
    lot.width = 3;
    assert_eq!(lot.basement_tile(other, -2), Err(Unsupported));
}

#[test]
fn basement_lookup_checks_bounds_before_consulting_the_grid() {
    let mut lot = lot_with_basement();
    let here = point(0., 0.);
    assert_eq!(lot.basement_tile(here, -1), Ok(false));
    lot.basement = Err(Unsupported);
    for p in [
        point(-0.1, 0.),
        point(0., -0.1),
        point(2., 0.),
        point(0., 2.),
    ] {
        assert_eq!(lot.basement_tile(p, -1), Ok(false));
    }
    for level in [-4, 0, 1] {
        assert_eq!(lot.basement_tile(here, level), Ok(false));
    }
    assert_eq!(lot.basement_tile(here, -1), Err(Unsupported));
    lot.basement = Ok(Some(Vec::new()));
    assert_eq!(lot.basement_tile(here, -1), Err(Unsupported));
}

#[test]
#[ignore = "requires OPENHOOD_SAVED_LOT_NHD pointing to the Aurora Skies P01 save"]
fn saved_basement_masks_match_aurora_skies() {
    let package = Package::open(std::env::var_os("OPENHOOD_SAVED_LOT_NHD").unwrap()).unwrap();
    let mut counts = Vec::new();
    let mut no_layers = 0;
    for entry in package
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LDES)
    {
        let lot = LotView::read(&package, entry.tgi.instance).unwrap();
        let bytes = lot.basement.as_ref().unwrap().as_deref().unwrap();
        let mask = lot::floors::FloorMask::parse_basement(bytes).unwrap();
        assert_eq!(
            mask.dimensions(),
            [lot.width, lot.depth, (-lot.lowest) as u32]
        );
        if lot.lowest == 0 {
            no_layers += 1;
            continue;
        }
        assert_eq!(lot.lowest, -1);
        let mut marked = 0;
        for x in 0..lot.width {
            for z in 0..lot.depth {
                let tile = point(x as f32 + 0.5, z as f32 + 0.5);
                marked += usize::from(lot.basement_tile(tile, -1).unwrap());
            }
        }
        counts.push(marked);
    }
    counts.sort_unstable();
    assert_eq!(no_layers, 73);
    assert_eq!(counts, [0, 0, 0, 0, 0, 0, 0, 0, 0, 61, 109]);
}
