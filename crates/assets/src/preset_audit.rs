use std::collections::{BTreeSet, HashMap, HashSet};

use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::{casp, geom, objd, sim_presets, types};
use oh_vfs::Vfs;

/// Why a dependency cannot be resolved in the indexed packages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Issue {
    /// The key is absent from all currently mounted sources.
    Missing,
    /// The package entry could not be read.
    Unreadable,
    /// The record uses an unsupported or malformed structure.
    Structure(String),
}

/// A non-resolvable key and its reason.
#[derive(Debug)]
pub struct Problem {
    pub key: Tgi,
    pub issue: Issue,
    /// Directly referencing records reachable from the audited root.
    pub referrers: Vec<Tgi>,
}

/// Compatibility report for one unique definition, outfit, or bin entry.
#[derive(Debug)]
pub struct Report {
    pub key: Tgi,
    pub version: Option<u32>,
    pub read: bool,
    pub dependencies: usize,
    /// Unavailable keys named directly by the root record.
    pub missing_direct: usize,
    pub problems: Vec<Problem>,
}

impl Report {
    /// Whether the root and every dependency in the audited graph resolved.
    pub fn is_complete(&self) -> bool {
        self.read && self.problems.is_empty()
    }
}

/// Audits each winning preset record once while sharing decoded dependencies.
pub fn presets(vfs: &Vfs) -> impl Iterator<Item = Report> + '_ {
    let mut cache = HashMap::new();
    [types::SIME, types::SIMO, types::SBNO]
        .into_iter()
        .flat_map(|kind| vfs.iter_type(kind))
        .map(move |entry| audit(vfs, &mut cache, entry.tgi()))
}

#[derive(Default)]
struct Node {
    version: Option<u32>,
    links: Vec<Tgi>,
    issue: Option<Issue>,
}

fn audit(vfs: &Vfs, cache: &mut HashMap<Tgi, Node>, key: Tgi) -> Report {
    let mut pending = vec![key];
    let mut visited = HashSet::new();
    let mut problems = Vec::new();
    while let Some(next) = pending.pop() {
        if !visited.insert(next) {
            continue;
        }
        let node = cache.entry(next).or_insert_with(|| read_node(vfs, next));
        pending.extend(node.links.iter().copied());
        if let Some(issue) = &node.issue {
            problems.push(Problem {
                key: next,
                issue: issue.clone(),
                referrers: Vec::new(),
            });
        }
    }
    problems.sort_unstable_by_key(|problem| problem.key);
    if !problems.is_empty() {
        for parent in &visited {
            for target in &cache[parent].links {
                if let Ok(index) = problems.binary_search_by_key(target, |problem| problem.key) {
                    problems[index].referrers.push(*parent);
                }
            }
        }
        for problem in &mut problems {
            problem.referrers.sort_unstable();
        }
    }
    let root = &cache[&key];
    let missing_direct = root
        .links
        .iter()
        .filter(|link| {
            matches!(
                cache.get(link).and_then(|node| node.issue.as_ref()),
                Some(Issue::Missing)
            )
        })
        .count();
    Report {
        key,
        version: root.version,
        read: root.issue.is_none(),
        dependencies: visited.len() - 1,
        missing_direct,
        problems,
    }
}

fn read_node(vfs: &Vfs, key: Tgi) -> Node {
    let Some(entry) = vfs.find(&key) else {
        return Node {
            issue: Some(Issue::Missing),
            ..Node::default()
        };
    };
    if !matches!(
        key.type_id,
        types::SIME | types::SIMO | types::CASP | types::VPXY | types::GEOM | types::SBNO
    ) {
        return Node::default();
    }
    if key.type_id == types::SBNO {
        return Node {
            issue: Some(Issue::Structure(
                "unsupported SBNO bin outfit layout".into(),
            )),
            ..Node::default()
        };
    }
    let Ok(bytes) = vfs.read(&entry) else {
        return Node {
            issue: Some(Issue::Unreadable),
            ..Node::default()
        };
    };
    let version = match key.type_id {
        types::SIME => bytes
            .first_chunk::<2>()
            .map(|b| u32::from(u16::from_le_bytes(*b))),
        types::SIMO => bytes.first_chunk::<4>().map(|b| u32::from_le_bytes(*b)),
        _ => None,
    };
    match decode(key.type_id, &bytes) {
        Ok(links) => Node {
            version,
            links,
            issue: None,
        },
        Err(error) => Node {
            version,
            links: Vec::new(),
            issue: Some(Issue::Structure(error.to_string())),
        },
    }
}

fn decode(kind: u32, bytes: &[u8]) -> Result<Vec<Tgi>> {
    let keys = match kind {
        types::SIME => {
            let definition = sim_presets::parse_sime(bytes)?;
            anyhow::ensure!(
                definition
                    .dependencies
                    .iter()
                    .any(|key| key.type_id == types::SIMO),
                "SIME has no outfit links"
            );
            definition.dependencies
        }
        types::SIMO => sim_presets::parse_simo(bytes)?.dependencies,
        types::CASP => casp::parse(bytes)?
            .links
            .into_iter()
            .filter_map(|link| link.target)
            .collect(),
        types::VPXY => objd::parse_vpxy_references(bytes)?
            .into_iter()
            .map(|link| link.key)
            .collect(),
        types::GEOM => {
            let mesh = geom::parse(bytes)?;
            mesh.skin_controller
                .into_iter()
                .chain(mesh.material.into_iter().flat_map(|material| {
                    material.textures.into_iter().map(|binding| binding.texture)
                }))
                .collect()
        }
        _ => Vec::new(),
    };
    Ok(keys
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}
