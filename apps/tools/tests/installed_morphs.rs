use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use oh_dbpf::Tgi;
use oh_formats::{casp, morphs, objd, types};
use oh_vfs::{GameInstall, Vfs};

#[derive(Debug, Default)]
struct Totals {
    indexed: usize,
    parsed: usize,
    with_geometry: usize,
    with_bone_deltas: usize,
    with_missing: usize,
    with_undecoded: usize,
    errors: BTreeMap<String, usize>,
    missing_types: BTreeMap<u32, usize>,
}

#[derive(Default)]
struct Node {
    links: Vec<Tgi>,
    geometry: bool,
    bone_deltas: bool,
    error: Option<String>,
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn measure_installed_morph_paths() -> anyhow::Result<()> {
    let root = std::env::var("OPENHOOD_GAME_DIR")?;
    let install = GameInstall::discover(Path::new(&root))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let mut graph = BTreeMap::new();
    for kind in [
        types::BGEO,
        types::BONE_DELTA,
        types::FACE,
        types::BLEND_INFO,
        types::PET_BLEND,
        types::BLEND_UNIT,
        types::CASP,
    ] {
        let mut stats = Totals::default();
        for resource in vfs.iter_type(kind) {
            let key = resource.tgi();
            stats.indexed += 1;
            let node = graph.entry(key).or_insert_with(|| load(&vfs, key));
            if let Some(error) = &node.error {
                *stats.errors.entry(error.clone()).or_default() += 1;
            } else {
                stats.parsed += 1;
            }
            let (mut geometry, mut missing, mut broken) = (false, false, false);
            let mut bone_deltas = false;
            let mut visiting = vec![key];
            let mut seen = BTreeSet::new();
            while let Some(key) = visiting.pop() {
                if !seen.insert(key) {
                    continue;
                }
                if vfs.get(&key).is_none() {
                    *stats.missing_types.entry(key.type_id).or_default() += 1;
                    missing = true;
                    continue;
                }
                let node = graph.entry(key).or_insert_with(|| load(&vfs, key));
                geometry |= node.geometry;
                bone_deltas |= node.bone_deltas;
                broken |= node.error.is_some();
                visiting.extend(&node.links);
            }
            stats.with_geometry += usize::from(geometry);
            stats.with_bone_deltas += usize::from(bone_deltas);
            stats.with_missing += usize::from(missing);
            stats.with_undecoded += usize::from(broken);
        }
        println!("{kind:08X} {stats:?}");
        assert_eq!(stats.indexed, vfs.iter_type(kind).count());
        if kind == types::BONE_DELTA {
            assert_eq!(stats.indexed, stats.parsed, "{stats:?}");
        }
        if stats.indexed > 0 {
            assert!(stats.parsed > 0, "kind {kind:08X} has no parsed records");
        }
    }
    Ok(())
}

fn load(vfs: &Vfs, key: Tgi) -> Node {
    read_node(vfs, key).unwrap_or_else(|error| Node {
        error: Some(error.to_string()),
        ..Node::default()
    })
}

fn read_node(vfs: &Vfs, key: Tgi) -> anyhow::Result<Node> {
    let resource = vfs
        .get(&key)
        .ok_or_else(|| anyhow::anyhow!("missing resource"))?;
    let bytes = vfs.read(&resource)?;
    let mut node = Node::default();
    match key.type_id {
        types::BGEO => {
            morphs::parse_geometry(&bytes)?;
            node.geometry = true;
        }
        types::BONE_DELTA => {
            node.bone_deltas = !morphs::parse_bone_deltas(&bytes)?.is_empty();
        }
        types::FACE | types::BLEND_INFO | types::PET_BLEND => {
            let blend = morphs::parse_blend(&bytes)?;
            node.links
                .extend(blend.geometry.filter(|key| key.instance != 0));
            node.links
                .extend(blend.regions.into_iter().flat_map(|region| {
                    region
                        .geometry
                        .into_iter()
                        .chain(region.bones)
                        .filter_map(|r| r.target)
                }));
        }
        types::BLEND_UNIT => node
            .links
            .extend(morphs::parse_unit(&bytes)?.into_iter().flatten()),
        types::CASP => {
            use casp::Role::*;
            node.links.extend(
                casp::parse(&bytes)?
                    .links
                    .into_iter()
                    .filter(|link| matches!(link.role, Fat | Fit | Thin | Special))
                    .filter_map(|link| link.target),
            );
        }
        types::VPXY => {
            node.links.extend(
                objd::parse_vpxy_references(&bytes)?
                    .into_iter()
                    .map(|link| link.key),
            );
        }
        _ => {}
    }
    Ok(node)
}
