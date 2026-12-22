use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

use oh_dbpf::{Package, Tgi};
use oh_formats::{
    speedtree::{bounds, grow, recipe, Ring, Shoot, SPT},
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

/// The original exporter stored the bounds of every plant. Leaves are not grown
/// here, so the branches only have to stay inside of them. This checks the set
/// and not a single kind: with the next seed 71 kinds are outside, but the other
/// 101 still pass.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR"]
fn grows_every_installed_plant_inside_its_recorded_bounds() {
    const TOLERANCE: f32 = 0.001;
    let recorded = resources(SPT2);
    let (mut kinds, mut outside) = (0, Vec::new());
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
        let plant = grow(&recipe(bytes).unwrap()).unwrap_or_else(|error| panic!("{key}: {error}"));
        let time = start.elapsed().as_secs_f32() * 1000.;
        let [min, max] = bounds(metadata, box_key).unwrap();
        let rings = |shoots: &[Shoot]| -> Vec<Ring> {
            shoots
                .iter()
                .flat_map(|shoot| shoot.rings.clone())
                .collect()
        };
        let surface = rings(&plant.branches.all);
        let axes = rings(plant.fronds.at_detail(0));
        let excess = surface
            .iter()
            .flat_map(|ring| &ring.surface)
            .chain(axes.iter().map(|ring| &ring.center))
            .flat_map(|point| {
                (0..3).map(|axis| (min[axis] - point[axis]).max(point[axis] - max[axis]))
            })
            .fold(f32::MIN, f32::max);
        // The next detail level is empty when the plant has fewer of them.
        let details = [0, 1, 2, 3].map(|detail| {
            let branches = plant.branches.at_detail(detail).iter();
            let triangles: usize = branches
                .flat_map(|shoot| shoot.rings.windows(2))
                .map(|pair| pair[0].surface.len() + pair[1].surface.len())
                .sum();
            (triangles, plant.fronds.at_detail(detail).len())
        });
        println!(
            "{key}: {} branches, {} fronds, branch triangles and fronds per detail {details:?}, \
             {time:.2} ms, {:.4} beyond",
            plant.branches.all.len(),
            plant.fronds.all.len(),
            excess / (max[1] - min[1])
        );
        if excess > TOLERANCE * (max[1] - min[1]) {
            outside.push(key);
        }
        kinds += 1;
    }
    assert_eq!((kinds, outside), (172, Vec::new()));
}
