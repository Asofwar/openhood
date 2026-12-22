use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use oh_dbpf::Package;
use oh_formats::speedtree::{recipe, SPT};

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

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR"]
fn reads_the_recipe_of_every_installed_plant() {
    let root = PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").expect("set OPENHOOD_GAME_DIR"));
    let mut paths = Vec::new();
    packages(&root, &mut paths);
    let mut plants = HashSet::new();
    let (mut resources, mut levels, mut leaves, mut fronds) = (0, 0, 0, 0);
    for path in &paths {
        // Some files with this extension are not packages.
        let Ok(package) = Package::open(path) else {
            continue;
        };
        for entry in package
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == SPT)
        {
            let recipe = recipe(&package.read(entry).unwrap())
                .unwrap_or_else(|error| panic!("{}: {error}", entry.tgi));
            resources += 1;
            if plants.insert(entry.tgi) {
                levels += recipe.levels.len();
                leaves += recipe.leaves.len();
                fronds += recipe.fronds.len();
            }
        }
    }
    println!(
        "{} plants in {resources} resources: {levels} levels, {leaves} leaf and {fronds} frond kinds",
        plants.len()
    );
    assert_eq!(plants.len(), 172);
    assert_eq!((levels, leaves, fronds), (577, 348, 187));
}
