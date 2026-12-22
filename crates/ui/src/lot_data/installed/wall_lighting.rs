//! Wall graph input of the lot room lighting: the catalog wall each graph
//! edge names, the edges that reach the lighting queue and the order in
//! which they write the solver cells.
//!
//! See `docs/scriptcore/World.md`, «Сборка расчёта комнат в OpenHood».

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use oh_dbpf::{Package, Tgi};
use oh_formats::{catalog_wall, lot, objd::build, types};
use oh_vfs::Vfs;
use oh_world::lot::LotSpec;
use oh_world::lot_lighting::{
    attic_outside, write_wall_edge, CatalogWall, LightingRoof, LitWallEdge,
};
use oh_world::lot_lighting_job::LevelInput;

use super::resource;
use crate::lot_data::structures::WallClass;

/// Resource type of fence presets. An edge of a preset that names a wall is
/// lit as that wall.
pub(super) const FENCE_PRESET: u32 = build::FENCE;
/// Group of the main wall graph.
const MAIN_GRAPH: u32 = 0x002e_7b1e;
/// Group of the platform wall graph.
const PLATFORM_GRAPH: u32 = 0x002e_7b01;
/// Group of the edge attribute table of the main graph.
const ATTRIBUTES: u32 = 0x002f_dacf;

pub(super) fn catalog_key(instance: u64) -> Tgi {
    Tgi {
        type_id: catalog_wall::TYPE,
        group: 0,
        instance,
    }
}

/// The outcome of looking a catalog wall up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Lookup {
    Found(catalog_wall::CatalogWall),
    /// A fence preset without a low wall of its own.
    NoWall,
    Missing,
    Unreadable,
}

/// Why an edge does not reach the lighting queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Skip {
    /// The key names no catalog wall; the game leaves the edge unlit too.
    NotWall,
    /// The catalog wall is not a plain wall or lacks the queue flag.
    Filtered,
    /// The catalog wall resource is missing.
    Missing,
    /// The catalog wall resource does not parse.
    Unreadable,
}

/// Resolves an edge's wall key to the catalog wall that lights it and
/// applies the queue filters.
pub(super) fn resolve(
    key: Tgi,
    lookup: &mut impl FnMut(Tgi) -> Lookup,
) -> std::result::Result<CatalogWall, Skip> {
    if key.type_id != catalog_wall::TYPE && key.type_id != FENCE_PRESET {
        return Err(Skip::NotWall);
    }
    // When the key is missing the game falls back to some loaded catalog
    // wall; which one is not established, so the edge is skipped instead.
    let wall = match lookup(key) {
        Lookup::Found(wall) => wall,
        Lookup::NoWall => return Err(Skip::NotWall),
        Lookup::Missing => return Err(Skip::Missing),
        Lookup::Unreadable => return Err(Skip::Unreadable),
    };
    if wall.field_8c != 0 {
        return Err(Skip::Filtered);
    }
    let wall = catalog(key, &wall);
    if !wall.queued() {
        return Err(Skip::Filtered);
    }
    Ok(wall)
}

/// A graph edge before its catalog wall is looked up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct GraphEdge {
    pub ends: [[i32; 2]; 2],
    pub levels: [i32; 2],
    pub key: Tgi,
}

/// Counts of what happened to the lot's wall graph edges.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::lot_data) struct WallLightingReport {
    /// Edges that wrote their cell sides.
    pub lit: usize,
    /// Main graph edges without an attribute record.
    pub no_attributes: usize,
    /// Edges whose key ordinal is not in the lot key table.
    pub no_key: usize,
    /// Edges with corners off the integer grid.
    pub off_grid: usize,
    /// Edges whose key names no catalog wall.
    pub not_wall: usize,
    /// Edges dropped by the catalog wall queue filters.
    pub filtered: usize,
    /// Edges whose catalog wall is missing.
    pub missing: usize,
    /// Edges whose catalog wall does not parse.
    pub unreadable: usize,
    /// Queued edges whose wall has no layer flag and touches no cell.
    pub no_layers: usize,
    /// Queued edges on a level without a lighting solver.
    pub no_solver: usize,
    /// `Attic` walls lit as covered because a roof of their level, or the
    /// lot's roof data, could not be tested.
    pub attic_unknown: usize,
}

impl WallLightingReport {
    /// Viewer issues for the counts that make the wall input inexact.
    pub(in crate::lot_data) fn issues(&self) -> Vec<String> {
        let mut issues = Vec::new();
        let mut push = |count: usize, what: &str| {
            if count > 0 {
                issues.push(format!("Room lighting: {count} wall edges {what}"));
            }
        };
        push(self.missing, "name catalog walls that are not installed");
        push(self.unreadable, "name unreadable catalog walls");
        push(self.off_grid, "have corners off the cell grid");
        push(self.no_solver, "lie on levels without a lighting solver");
        push(
            self.attic_unknown,
            "are Attic walls under roofs whose cover test is not known; lit as covered",
        );
        issues
    }
}

/// The lot's wall graph edges in queue order with the catalog walls the
/// lot package itself stores.
pub(in crate::lot_data) struct WallLighting {
    edges: Vec<GraphEdge>,
    saved: BTreeMap<Tgi, Lookup>,
    report: WallLightingReport,
}

/// Reads the main and platform wall graphs of a lot and the wall keys of
/// the main graph's edges.
pub(super) fn read(package: &Package, key: Tgi) -> Result<WallLighting> {
    let companion = |type_id, group| Tgi {
        type_id,
        group,
        instance: key.instance,
    };
    let graph = lot::parse_walls(&resource(package, companion(types::LOT_WALL, MAIN_GRAPH))?)?;
    let attributes = lot::parse_wall_edge_attributes(&resource(
        package,
        companion(types::LOT_WALL_ATTRIBUTES, ATTRIBUTES),
    )?)?;
    let keys = lot::parse_key_table(&resource(
        package,
        lot::companion_key(key, types::LOT_KEYS),
    )?)?
    .keys;
    let platform_key = companion(types::LOT_WALL, PLATFORM_GRAPH);
    let platform = if package.entries().iter().any(|e| e.tgi == platform_key) {
        Some(lot::parse_walls(&resource(package, platform_key)?)?)
    } else {
        None
    };
    let mut report = WallLightingReport::default();
    let main = graph_edges(&graph, &mut report, |edge, report| {
        let Some(row) = attributes.get(&edge.id) else {
            report.no_attributes += 1;
            return None;
        };
        // The attribute's ordinal indexes the lot key table.
        let key = keys.get(&row.metadata).copied();
        if key.is_none() {
            report.no_key += 1;
        }
        key
    });
    let platform = platform.map_or_else(Vec::new, |graph| {
        graph_edges(&graph, &mut report, |_, _| {
            Some(catalog_key(catalog_wall::PLATFORM))
        })
    });
    let edges: Vec<_> = main.into_iter().chain(platform).collect();
    // Saved worlds may carry catalog walls of their own; they take
    // precedence over the installed catalog.
    let wanted: BTreeSet<_> = edges
        .iter()
        .map(|edge| edge.key)
        .filter(|key| key.type_id == catalog_wall::TYPE)
        .collect();
    let saved = package
        .entries()
        .iter()
        .filter(|entry| wanted.contains(&entry.tgi))
        .map(|entry| {
            let wall = package
                .read(entry)
                .ok()
                .and_then(|bytes| catalog_wall::parse(&bytes).ok());
            (entry.tgi, wall.map_or(Lookup::Unreadable, Lookup::Found))
        })
        .collect();
    Ok(WallLighting {
        edges,
        saved,
        report,
    })
}

/// The edges of a graph in its stored order with integer corners and a key.
fn graph_edges(
    graph: &lot::Walls,
    report: &mut WallLightingReport,
    mut key: impl FnMut(&lot::WallEdge, &mut WallLightingReport) -> Option<Tgi>,
) -> Vec<GraphEdge> {
    let mut out = Vec::with_capacity(graph.edges.len());
    for edge in &graph.edges {
        let Some(key) = key(edge, report) else {
            continue;
        };
        let [Some(a), Some(b)] = edge.vertices.map(|id| graph.vertices.get(&id)) else {
            continue;
        };
        let corner = |p: [f32; 2]| {
            p.iter()
                .all(|c| c.fract() == 0.0 && (-128.0..128.0).contains(c))
                .then(|| p.map(|c| c as i32))
        };
        let (Some(ca), Some(cb)) = (corner(a.position), corner(b.position)) else {
            report.off_grid += 1;
            continue;
        };
        out.push(GraphEdge {
            ends: [ca, cb],
            levels: [a.floor, b.floor],
            key,
        });
    }
    out
}

/// Reads a catalog wall from the installed catalog.
pub(in crate::lot_data) fn installed_wall(vfs: &Vfs, key: Tgi) -> Lookup {
    let Some(entry) = vfs.find(&key) else {
        return Lookup::Missing;
    };
    vfs.read(&entry)
        .ok()
        .and_then(|bytes| catalog_wall::parse(&bytes).ok())
        .map_or(Lookup::Unreadable, Lookup::Found)
}

/// Reads the wall that lights an edge: the edge's own, or the low wall of its
/// fence preset.
pub(super) fn installed_lit_wall(vfs: &Vfs, key: Tgi) -> Lookup {
    if key.type_id != FENCE_PRESET {
        return installed_wall(vfs, key);
    }
    let Some(entry) = vfs.get(&key) else {
        return Lookup::Missing;
    };
    let preset = vfs.read(&entry).ok();
    match preset.and_then(|data| build::fence_models(&data).ok()) {
        Some((models, _)) => (models.wall).map_or(Lookup::NoWall, |wall| installed_wall(vfs, wall)),
        None => Lookup::Unreadable,
    }
}

/// How the walls that name these products are lowered. Products that are missing or do
/// not parse count as ordinary walls; the room lighting reports them.
pub(in crate::lot_data) fn classes(
    vfs: &Vfs,
    lot: &LotSpec,
    lowest_level: i32,
    products: &BTreeMap<u32, Tgi>,
) -> BTreeMap<u32, WallClass> {
    let mut walls = BTreeMap::new();
    let mut class = |key: Tgi, basement: bool| {
        if key.type_id == FENCE_PRESET {
            return Some(WallClass::LOW);
        }
        let lookup = walls.entry(key).or_insert_with(|| installed_wall(vfs, key));
        match lookup {
            Lookup::Found(wall) => Some(cut_class(key, wall, basement)),
            _ => None,
        }
    };
    let levels = lot.walls.iter().map(|wall| (wall.id, wall.level));
    levels
        .filter_map(|(id, level)| {
            let class = if id & super::PLATFORM_WALL_ID != 0 {
                WallClass::PLATFORM
            } else {
                class(*products.get(&id)?, level as i32 + lowest_level < 0)?
            };
            Some((id, class))
        })
        .collect()
}

/// The cutaway takes a wall by one flag above the ground and by another in basements.
fn cut_class(key: Tgi, wall: &catalog_wall::CatalogWall, basement: bool) -> WallClass {
    WallClass {
        category: catalog(key, wall).category(),
        cuts: wall.flags & if basement { 0x1_0000 } else { 0x4 } != 0,
    }
}

fn catalog(key: Tgi, wall: &catalog_wall::CatalogWall) -> CatalogWall {
    CatalogWall {
        kind: wall.kind,
        flags: wall.flags,
        shape: wall.shape,
        platform: key == catalog_key(catalog_wall::PLATFORM),
        pool_or_fountain: key == catalog_key(catalog_wall::POOL)
            || key == catalog_key(catalog_wall::FOUNTAIN),
    }
}

impl WallLighting {
    /// Writes every queued edge into the solver of its first vertex's
    /// level. Edges write in queue order (main graph, then platforms), so
    /// on a cell side two walls share the later one wins; levels have
    /// separate cells, so walking them in any order gives the same grid.
    /// `roofs` is `None` when the lot's roofs could not be read.
    pub(in crate::lot_data) fn apply(
        &self,
        levels: &mut [LevelInput],
        roofs: Option<&[LightingRoof]>,
        mut installed: impl FnMut(Tgi) -> Lookup,
    ) -> WallLightingReport {
        let mut report = self.report.clone();
        let mut cache = self.saved.clone();
        let mut lookup = |key: Tgi| cache.entry(key).or_insert_with(|| installed(key)).clone();
        for edge in &self.edges {
            let wall = match resolve(edge.key, &mut lookup) {
                Ok(wall) => wall,
                Err(skip) => {
                    *match skip {
                        Skip::NotWall => &mut report.not_wall,
                        Skip::Filtered => &mut report.filtered,
                        Skip::Missing => &mut report.missing,
                        Skip::Unreadable => &mut report.unreadable,
                    } += 1;
                    continue;
                }
            };
            let lit = LitWallEdge {
                ends: edge.ends,
                levels: edge.levels,
                wall,
            };
            let Some(level) = levels.iter_mut().find(|l| l.level == edge.levels[0]) else {
                report.no_solver += 1;
                continue;
            };
            let outside = if wall.category() == 2 {
                match roofs.and_then(|roofs| attic_outside(roofs, &lit)) {
                    Some(outside) => outside,
                    None => {
                        report.attic_unknown += 1;
                        false
                    }
                }
            } else {
                false
            };
            if write_wall_edge(&mut level.cells, level.size, &lit, outside) {
                report.lit += 1;
            } else {
                report.no_layers += 1;
            }
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_world::lot_lighting::LightingCell;

    fn catalog(kind: u32, field_8c: u32, flags: u32) -> catalog_wall::CatalogWall {
        catalog_wall::CatalogWall {
            version: 2,
            name: String::new(),
            kind,
            field_8c,
            flags,
            shape: 1,
            tail: [0; 4],
        }
    }

    fn wall(instance: u64) -> Tgi {
        catalog_key(instance)
    }

    fn table(walls: &[(Tgi, Lookup)]) -> impl FnMut(Tgi) -> Lookup + '_ {
        |key| {
            walls
                .iter()
                .find(|(k, _)| *k == key)
                .map_or(Lookup::Missing, |(_, w)| w.clone())
        }
    }

    #[test]
    fn the_cutaway_reads_another_flag_in_basements() {
        let cuts = |flags| {
            [false, true].map(|basement| cut_class(wall(1), &catalog(1, 0, flags), basement).cuts)
        };
        assert_eq!(cuts(0x4), [true, false]);
        assert_eq!(cuts(0x1_0000), [false, true]);
        assert_eq!(cuts(0x1_0004), [true, true]);
        assert_eq!(cuts(0xfffb), [false, false]);
    }

    #[test]
    fn keys_resolve_to_catalog_walls_and_special_instances() {
        let walls = [
            (wall(1), Lookup::Found(catalog(1, 0, 0x1_FFDF))),
            (
                wall(catalog_wall::POOL),
                Lookup::Found(catalog(7, 0, 0xE800)),
            ),
            (
                wall(catalog_wall::PLATFORM),
                Lookup::Found(catalog(9, 0, 0xE849)),
            ),
            (wall(2), Lookup::Unreadable),
        ];
        let mut lookup = table(&walls);
        let normal = resolve(wall(1), &mut lookup).unwrap();
        assert!(!normal.platform && !normal.pool_or_fountain);
        assert_eq!(normal.category(), 0);
        let pool = resolve(wall(catalog_wall::POOL), &mut lookup).unwrap();
        assert!(pool.pool_or_fountain && pool.layers(false)[6]);
        assert_eq!(pool.category(), 6);
        assert!(!pool.layers(false)[4]);
        let platform = resolve(wall(catalog_wall::PLATFORM), &mut lookup).unwrap();
        assert_eq!(platform.category(), 4);
        assert_eq!(
            platform.layers(false),
            [false, true, true, true, false, false, false]
        );
        assert_eq!(resolve(wall(2), &mut lookup), Err(Skip::Unreadable));
        assert_eq!(resolve(wall(3), &mut lookup), Err(Skip::Missing));
        // A preset is lit as the low wall it names.
        let fence = Tgi {
            type_id: FENCE_PRESET,
            ..wall(1)
        };
        assert_eq!(resolve(fence, &mut lookup), Err(Skip::Missing));
        let mut lookup = |_| Lookup::NoWall;
        assert_eq!(resolve(fence, &mut lookup), Err(Skip::NotWall));
        let mut lookup = |_| Lookup::Found(catalog(11, 0, 0xFDCB));
        let low = resolve(fence, &mut lookup).unwrap();
        assert_eq!(low.category(), 5);
        assert!(low.layers(false)[..4].iter().all(|&layer| layer));
        let mut lookup = table(&walls);
        let zero = Tgi {
            type_id: 0,
            group: 0,
            instance: 0,
        };
        assert_eq!(resolve(zero, &mut lookup), Err(Skip::NotWall));
    }

    #[test]
    fn queue_filters_need_a_plain_wall_with_the_queue_flag() {
        let walls = [
            (wall(1), Lookup::Found(catalog(1, 0, 0x400))),
            (wall(2), Lookup::Found(catalog(1, 3, 0xE800))),
            (wall(3), Lookup::Found(catalog(1, 0, 0x800))),
        ];
        let mut lookup = table(&walls);
        assert_eq!(resolve(wall(1), &mut lookup), Err(Skip::Filtered));
        assert_eq!(resolve(wall(2), &mut lookup), Err(Skip::Filtered));
        let bare = resolve(wall(3), &mut lookup).unwrap();
        assert!(!bare.writes_cells());
    }

    #[test]
    fn edges_write_in_queue_order_and_report_what_they_skip() {
        let cell = LightingCell {
            rooms: [0; 4],
            masks: [0; 7],
            height: 0.0,
        };
        let mut levels = vec![LevelInput {
            level: 1,
            size: [4, 4],
            cells: vec![Some(cell); 16],
            matrix: [[0.0; 3]; 4],
            origin_y: 0.0,
            lights: BTreeMap::new(),
            occluders: Vec::new(),
            clusters: BTreeMap::new(),
        }];
        let edge = |key, level| GraphEdge {
            ends: [[1, 1], [2, 1]],
            levels: [level, level],
            key,
        };
        let attic = Tgi {
            instance: 9,
            ..wall(0)
        };
        let lighting = WallLighting {
            edges: vec![
                edge(wall(1), 1),
                edge(wall(5), 1),
                edge(wall(1), 2),
                edge(attic, 1),
                edge(wall(catalog_wall::PLATFORM), 1),
            ],
            saved: BTreeMap::from([(attic, Lookup::Found(catalog(2, 0, 0xEC00)))]),
            report: WallLightingReport::default(),
        };
        let walls = [
            (wall(1), Lookup::Found(catalog(1, 0, 0x1_FFDF))),
            (
                wall(catalog_wall::PLATFORM),
                Lookup::Found(catalog(9, 0, 0xE849)),
            ),
        ];
        let report = lighting.apply(&mut levels, None, table(&walls));
        assert_eq!(report.lit, 3);
        assert_eq!(report.missing, 1);
        assert_eq!(report.no_solver, 1);
        assert_eq!(report.attic_unknown, 1);
        // The platform edge came last and owns layer 0 of the side.
        assert_eq!(levels[0].cells[5].unwrap().masks[0] & 1, 0);
        assert_eq!(levels[0].cells[5].unwrap().masks[1] & 1, 1);
        assert_eq!(report.issues().len(), 3);
    }
}
