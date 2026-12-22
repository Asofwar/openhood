use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

use oh_dbpf::{Package, Tgi};
use oh_formats::{
    speedtree::{bounds, grow, recipe, FrondShape, Leaf, Recipe, SPT},
    types::SPT2,
};

fn packages(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            packages(&path, found);
        } else if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("package"))
        {
            found.push(path);
        }
    }
}

/// Resources of one type in the packages of one installation, by key.
fn resources(kind: u32) -> BTreeMap<Tgi, Vec<(PathBuf, Vec<u8>)>> {
    let root = PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").expect("set OPENHOOD_GAME_DIR"));
    let mut paths = Vec::new();
    packages(&root, &mut paths);
    let mut found: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for path in paths {
        // Some files with this extension are not packages.
        let Ok(package) = Package::open(&path) else {
            continue;
        };
        for entry in package.entries() {
            if entry.tgi.type_id == kind {
                let bytes = package.read(entry).unwrap().into_owned();
                found
                    .entry(entry.tgi)
                    .or_default()
                    .push((path.clone(), bytes));
            }
        }
    }
    found
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR"]
fn reads_the_recipe_of_every_installed_plant() {
    let plants = resources(SPT);
    let (mut count, mut levels, mut leaves, mut fronds) = (0, 0, 0, 0);
    for (key, versions) in &plants {
        for (index, (_, bytes)) in versions.iter().enumerate() {
            let recipe = recipe(bytes).unwrap_or_else(|error| panic!("{key}: {error}"));
            count += 1;
            if index == 0 {
                levels += recipe.levels.len();
                leaves += recipe.leaves.len();
                fronds += recipe.fronds.len();
            }
        }
    }
    println!(
        "{} plants in {count} resources: {levels} levels, {leaves} leaf and {fronds} frond kinds",
        plants.len()
    );
    assert_eq!(plants.len(), 172);
    assert_eq!((levels, leaves, fronds), (577, 348, 187));
}

/// Radius that the exporter leaves around a leaf: from its origin to the farthest
/// corner, with the rough square root of the original.
fn leaf_radius(recipe: &Recipe, leaf: &Leaf) -> f32 {
    let side = |axis: usize| {
        let origin = leaf.origin[axis];
        origin.max(1. - origin) * leaf.size[axis] * recipe.size[0]
    };
    let square = side(0) * side(0) + side(1) * side(1);
    f32::from_bits((square.to_bits() >> 1) + 0x1fc0_0000) * 0.3048
}

/// Kinds without random fronds whose bounds differ from the recorded ones by more
/// than a millimetre. The reason is not known.
const DIFFERENT: [u64; 17] = [
    0x0fd3_249c_4d3b_60e7,
    0x731b_e25c_88ec_d96c,
    0x7c80_bba6_4bf1_53e4,
    0x832c_f431_80c8_7858,
    0x8eb5_e514_caed_034d,
    0xb7f5_0b04_53d4_4b58,
    0xd340_9020_f19e_c8a7,
    0xdbd5_b8bb_4feb_0d2b,
    0xf40b_de16_b2ac_4f4b,
    0x57d3_8e98_cd58_6d1f,
    0x7680_885c_3ef7_40ef,
    0x2079_bf29_9348_da08,
    0xb18b_4061_2a0f_693f,
    0xd32c_bd0c_8856_6d8b,
    0xd4ce_5853_04d7_76e9,
    0xc462_d5b7_90cf_fc0b,
    0x04fe_acd1_a05d_14af,
];

/// The original exporter stored the bounds of every plant. They hold the
/// branches, a sphere around every leaf and the ribbons of the fronds.
///
/// The fronds of ten kinds have a random profile whose numbers come from a
/// generator that all plants share, so their exact bounds cannot repeat. Two of
/// them fit because their fronds stay inside. One kind
/// is too sensitive to rounding to repeat its trunk exactly. Its branches fit, but
/// its leaves reach 12 cm beyond the bounds.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR"]
fn grows_every_installed_plant_inside_its_recorded_bounds() {
    const TOLERANCE: f32 = 0.001;
    let recorded = resources(SPT2);
    let (mut kinds, mut outside, mut exact, mut random) = (0, Vec::new(), 0, 0);
    let mut branches_outside = Vec::new();
    let mut different = Vec::new();
    for (key, versions) in resources(SPT) {
        let box_key = Tgi {
            type_id: SPT2,
            ..key
        };
        // Compare the versions that were made together.
        let (bytes, metadata) = versions
            .iter()
            .find_map(|(path, bytes)| {
                let (_, metadata) = recorded[&box_key].iter().find(|(other, _)| other == path)?;
                Some((bytes, metadata))
            })
            .unwrap();
        let start = Instant::now();
        let recipe = recipe(bytes).unwrap();
        let plant = grow(&recipe).unwrap_or_else(|error| panic!("{key}: {error}"));
        let time = start.elapsed().as_secs_f32() * 1000.;
        let [min, max] = bounds(metadata, box_key).unwrap();
        let start = Instant::now();
        let surface = plant.surface(&recipe);
        let surface = surface.unwrap_or_else(|error| panic!("{key}: {error}"));
        let surface_time = start.elapsed().as_secs_f32() * 1000.;
        let fronds = surface
            .fronds
            .first()
            .map_or(0..0, |fronds| fronds.start as usize..fronds.end as usize);
        let corner = |index: &u32| (surface.vertices[*index as usize].position, 0.);
        // The recorded bounds also hold branches that no level draws.
        let branches: Vec<_> = plant
            .branches
            .all
            .iter()
            .flat_map(|shoot| &shoot.rings)
            .flat_map(|ring| &ring.surface)
            .map(|point| (*point, 0.))
            .chain(surface.indices[fronds].iter().map(corner))
            .collect();
        let leaves = plant.leaves[0].leaves.iter();
        let leaves = leaves.map(|leaf| {
            let kind = &recipe.leaves[leaf.kind];
            (leaf.position, leaf_radius(&recipe, kind))
        });
        let beyond = |points: &[([f32; 3], f32)]| -> Vec<f32> {
            let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
            for (point, radius) in points {
                for axis in 0..3 {
                    low[axis] = low[axis].min(point[axis] - radius);
                    high[axis] = high[axis].max(point[axis] + radius);
                }
            }
            (0..3)
                .flat_map(|axis| [min[axis] - low[axis], high[axis] - max[axis]])
                .collect()
        };
        let uneven = matches!(
            &recipe.frond_shape,
            FrondShape::Profile { height, .. }
                if height.variance != 0. && !plant.fronds.all.is_empty()
        );
        random += usize::from(uneven);
        let most = |sides: &[f32]| sides.iter().copied().fold(f32::MIN, f32::max);
        let limit = TOLERANCE * (max[1] - min[1]);
        if !uneven && most(&beyond(&branches)) > limit {
            branches_outside.push(key.to_string());
        }
        let beyond = beyond(&branches.into_iter().chain(leaves).collect::<Vec<_>>());
        let excess = most(&beyond);
        if beyond.iter().all(|side| side.abs() < 0.001) {
            exact += 1;
        } else if !uneven {
            different.push(key.instance);
        }
        // The next detail level is empty when the plant has fewer of them.
        let details = [0, 1, 2, 3].map(|detail| {
            let branches = plant.branches.at_detail(detail).iter();
            let triangles: usize = branches
                .flat_map(|shoot| shoot.rings.windows(2))
                .map(|pair| pair[0].surface.len() + pair[1].surface.len())
                .sum();
            let leaves = plant
                .leaves
                .get(detail)
                .map_or(0, |level| level.leaves.len());
            (triangles, plant.fronds.at_detail(detail).len(), leaves)
        });
        println!(
            "{key}: {} branches, {} fronds, branch triangles, fronds and leaves per detail \
             {details:?}, {time:.2} + {surface_time:.2} ms, {:.4} beyond, sides {beyond:.4?}",
            plant.branches.all.len(),
            plant.fronds.all.len(),
            excess / (max[1] - min[1])
        );
        if !uneven && excess > limit {
            outside.push(key.to_string());
        }
        kinds += 1;
    }
    println!(
        "{exact} kinds with the recorded bounds, outside {outside:?}, different {different:016X?}"
    );
    assert!(branches_outside.is_empty(), "{branches_outside:?}");
    assert_eq!(outside, ["00B552EA:90000000:04FEACD1A05D14AF"]);
    assert_eq!(different, DIFFERENT);
    assert_eq!((kinds, exact, random), (172, 147, 10));
}
