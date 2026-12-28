use std::collections::BTreeMap;

use super::*;
use crate::lot_lighting::{write_wall_edge, CatalogWall, LightingCell, LitWallEdge};
use crate::lot_roof::RoofShape;

/// The numbers that the game installs.
fn installed() -> ShadingRules {
    ShadingRules {
        roof_distance: 2.,
        roof_occlusion: 192.,
        ground_distance: 2.,
        ground_occlusion: 192.,
        ..ShadingRules::default()
    }
}

#[test]
fn the_file_overrides_the_defaults_and_damage_does_not() {
    let ini = b"; NumHeightBands = 9\r\n[WallParams]\r\nMaxRoofDistance = 2.0 ; wider\r\n\
        MaxRoofOcclusion=192\r\nMaxGroundOcclusion = many\r\nMinimumBlurWidth = -3\r\n\
        NumHeightBands\r\n[RoofParams]\r\nMaxAO = 90\r\nSampleFilterSkip = 0\r\n\xFF\xFE = 1";
    let expected = ShadingRules {
        roof_distance: 2.,
        roof_occlusion: 192.,
        minimum_blur: 1,
        roof_most: 90.,
        roof_sample_step: 1,
        ..ShadingRules::default()
    };
    assert_eq!(ShadingRules::parse(ini), expected);
    assert_eq!(ShadingRules::parse(b""), ShadingRules::default());
}

#[test]
fn the_highest_detail_samples_every_texel() {
    assert_eq!(installed().wall_detail(), (1, 14, 7));
}

#[test]
fn a_roof_map_halves_while_the_lot_fits() {
    let side = |width, depth| roof_side([width, depth]);
    assert_eq!([side(64, 64), side(33, 20), side(32, 8)], [128, 128, 64]);
    assert_eq!([side(30, 30), side(10, 15)], [64, 32]);
}

/// The shade across a border between two flat roofs, far from other edges.
fn border(low: f32, high: f32) -> [u8; 4] {
    let heights: Vec<_> = (0..64 * 64)
        .map(|i| Some(if i % 64 < 32 { low } else { high }))
        .collect();
    let shade = shade_roofs(&installed(), Square(64, &heights));
    [16, 31, 32, 48].map(|x| shade[32 * 64 + x])
}

#[test]
fn a_low_roof_is_darker_and_darkest_in_the_crease_below_a_step() {
    let [low, crease, _, high] = border(9., 10.);
    assert_eq!((low, high), (155, 255));
    assert!(crease < 130, "{crease}");
}

#[test]
fn a_much_higher_roof_darkens_the_lower_one_and_keeps_its_own_light() {
    let [low, crease, edge, high] = border(7., 10.);
    assert_eq!((low, edge, high), (155, 255, 255));
    assert!(crease < 70, "{crease}");
}

#[test]
fn a_lot_without_a_roof_keeps_the_full_light() {
    let heights = vec![None; 16];
    let shade = shade_roofs(&installed(), Square(4, &heights));
    // The filter starts from a tiny share of white, which rounds down.
    assert_eq!(shade, [254; 16]);
}

#[test]
fn every_level_gets_a_map_of_its_own_roofs() {
    let piece = |level: i32, start: [f32; 2]| {
        let shape = RoofShape {
            kind: 1,
            start,
            end: start.map(|v| v + 6.),
            rise: 0.5,
            square_ridge_x: false,
        };
        Piece::new(shape, level, 3. * level as f32, [30., 30.])
    };
    let pieces = [piece(1, [2., 2.]), piece(2, [20., 20.])].map(Option::unwrap);
    let shades = roof_shades(&installed(), [30, 30], &pieces, None);
    assert_eq!(shades.iter().map(|s| s.level).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(shades[0].extent(), 32.);
    // The eaves are the lowest point of a roof and its ridge the highest.
    let at = |shade: &RoofShade, x: f32, z: f32| {
        shade.texels[(z * 2.) as usize * shade.side + (x * 2.) as usize]
    };
    let [eaves, ridge] = [2.25, 5.25].map(|x| at(&shades[0], 5.25, x).min(at(&shades[0], x, 5.25)));
    assert!(eaves < ridge, "{eaves} {ridge}");
    assert_eq!(at(&shades[0], 25.25, 25.25), 254);
}

/// Boxes of rooms on an outdoor lot of the given size.
fn level(size: [u32; 2], boxes: &[[i32; 4]], attic: bool) -> LevelInput {
    let [width, depth] = size.map(|v| v as i32);
    let inside = |x: i32, z: i32| {
        boxes
            .iter()
            .any(|&[x0, z0, x1, z1]| (x0..x1).contains(&x) && (z0..z1).contains(&z))
    };
    let mut cells: Vec<_> = (0..width * depth)
        .map(|i| {
            Some(LightingCell {
                rooms: [u32::from(inside(i % width, i / width)); 4],
                masks: [0; 7],
                height: 0.,
            })
        })
        .collect();
    let wall = CatalogWall {
        kind: if attic { 2 } else { 0 },
        flags: 0x400 | 0x2000 | 0x4000 | 0x8000,
        shape: 0,
        platform: false,
        pool_or_fountain: false,
    };
    for &[x0, z0, x1, z1] in boxes {
        let mut edge = |a, b| {
            let edge = LitWallEdge {
                ends: [a, b],
                levels: [0, 0],
                wall,
            };
            write_wall_edge(&mut cells, size, &edge, false);
        };
        for x in x0..x1 {
            edge([x, z0], [x + 1, z0]);
            edge([x, z1], [x + 1, z1]);
        }
        for z in z0..z1 {
            edge([x0, z], [x0, z + 1]);
            edge([x1, z], [x1, z + 1]);
        }
    }
    LevelInput {
        level: 0,
        size,
        cells,
        matrix: LOT_SPACE,
        origin_y: 0.,
        lights: BTreeMap::new(),
        occluders: Vec::new(),
        clusters: BTreeMap::new(),
    }
}

fn wall_shades(
    rules: &ShadingRules,
    levels: &[&LevelInput],
    pieces: &[Piece],
    profiles: Option<&Profiles>,
) -> Vec<WallShade> {
    OuterWalls::new(rules, levels).shades(pieces, profiles)
}

/// The middle column, from the top, of the wall that faces `normal`.
fn middle(shade: &WallShade, normal: [f32; 2]) -> Vec<u8> {
    let block = (shade.blocks.iter()).find(|block| block.normal == normal);
    let block = block.expect("no such wall");
    let x = block.origin[0] + block.size[0] / 2;
    (0..block.size[1])
        .map(|row| shade.texels[((block.origin[1] + row) * shade.size[0] + x) as usize])
        .collect()
}

#[test]
fn a_free_wall_is_dark_at_the_ground_only() {
    let lot = level([16, 16], &[[4, 4, 10, 10]], false);
    let shades = wall_shades(&installed(), &[&lot], &[], None);
    let [shade] = shades.as_slice() else {
        panic!("{} maps", shades.len());
    };
    assert_eq!(shade.size, [1024, 32]);
    assert_eq!(shade.blocks.len(), 4);
    assert!(shade.blocks.iter().all(|block| block.size == [25, 13]));
    let column = middle(shade, [0., -1.]);
    // The lowest row counts 3/13 m above the ground: (2 - 3/13) / 2 of 192.
    assert_eq!((column[0], column[4], column[12]), (255, 255, 85));
    assert!(column.windows(2).all(|pair| pair[0] >= pair[1]));
}

#[test]
fn an_upper_storey_does_not_feel_the_ground() {
    let mut upper = level([16, 16], &[[4, 4, 10, 10]], false);
    upper.level = 1;
    for cell in upper.cells.iter_mut().flatten() {
        cell.height = 3.;
    }
    let shades = wall_shades(&installed(), &[&upper], &[], None);
    assert_eq!(middle(&shades[0], [1., 0.]), [255; 13]);
    assert_eq!(
        (shades[0].blocks[0].bottom, shades[0].blocks[0].height),
        (3., 3.)
    );
}

#[test]
fn walls_that_face_each_other_hide_the_sky() {
    // A street of 4 m between two long houses.
    let boxes = [[1, 1, 99, 4], [1, 8, 99, 11]];
    let lot = level([100, 12], &boxes, false);
    let mut rules = installed();
    rules.ground_occlusion = 0.;
    let shades = wall_shades(&rules, &[&lot], &[], None);
    let street = shades[0]
        .blocks
        .iter()
        .find(|block| block.normal == [0., 1.] && block.start[1] < 6.)
        .expect("no wall on the street");
    let at = |row: u32| {
        let x = street.origin[0] + street.size[0] / 2;
        shades[0].texels[((street.origin[1] + row) * shades[0].size[0] + x) as usize]
    };
    // Worked out by hand: the wall is 3.95 m away for 24 of 25 directions, the
    // last one passes the end of the street.
    assert_eq!((at(0), at(12)), (255, 183));
}

/// A gable over the house of [`level`] whose eaves pass over the walls.
fn gable(base: f32) -> Piece {
    let shape = RoofShape {
        kind: 1,
        start: [4., 4.],
        end: [10., 10.],
        rise: 0.5,
        square_ridge_x: true,
    };
    Piece::new(shape, 1, base, [16., 16.]).expect("no roof")
}

#[test]
fn eaves_darken_the_top_of_a_wall() {
    let house = || level([16, 16], &[[4, 4, 10, 10]], false);
    let mut rules = installed();
    rules.ground_occlusion = 0.;
    let near = wall_shades(&rules, &[&house()], &[gable(3.)], None);
    let near = middle(&near[0], [0., -1.]);
    assert!(near[0] < 90, "{near:?}");
    assert_eq!(near[12], 255);
    // Four metres higher the same roof is out of reach.
    let far = wall_shades(&rules, &[&house()], &[gable(7.)], None);
    assert_eq!(middle(&far[0], [0., -1.]), [255; 13]);
}

#[test]
fn walls_that_stay_take_the_shade_of_other_roofs() {
    let house = level([16, 16], &[[4, 4, 10, 10]], false);
    let walls = OuterWalls::new(&installed(), &[&house]);
    let top = |pieces: &[Piece]| middle(&walls.shades(pieces, None)[0], [0., -1.])[0];
    let bare = top(&[]);
    assert_eq!(bare, 255);
    assert!(top(&[gable(3.)]) < 90);
    assert_eq!(top(&[]), bare);
}

#[test]
fn an_attic_wall_far_below_its_roof_loses_the_shade_of_the_eaves() {
    let shade = |attic| {
        let house = level([16, 16], &[[4, 4, 10, 10]], attic);
        let mut rules = installed();
        rules.ground_occlusion = 0.;
        // The roof lies 4.1 m above the floor: 1.1 m above a storey.
        rules.roof_distance = 6.;
        middle(
            &wall_shades(&rules, &[&house], &[gable(4.1)], None)[0],
            [0., -1.],
        )
    };
    let (plain, attic) = (shade(false), shade(true));
    assert!(attic[0] > plain[0] + 40, "{attic:?} {plain:?}");
    // The lowest row never opens.
    assert_eq!(attic[12], plain[12]);
}

#[test]
fn walls_that_do_not_fit_the_map_keep_the_full_light() {
    let (places, height) = place([1000, 24, 1, 2000].into_iter());
    assert_eq!(places, [Some([0, 0]), Some([1000, 0]), Some([0, 13]), None]);
    assert_eq!(height, 32);
    let (places, height) = place(std::iter::repeat_n(1024, 40));
    assert_eq!(places.iter().flatten().count(), 39);
    assert_eq!(height, 512);
}
