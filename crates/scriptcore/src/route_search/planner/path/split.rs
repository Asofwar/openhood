//! Partition a finished plan at transitions between movement types.
//! The last plan point serves as a marker, except for an unsplit route.

use super::super::{
    job::{PlanParams, SubPathRecord},
    RoutingJob,
};
use super::{PathPlan, PathWorld, PlanNode, RoutingPath, Unsupported};
use crate::route_search::options::RouteOptions;

const WALK: u32 = 0xC660_0B67;
const ROAD: u32 = 0xF00E_2192;
const ALT_ROAD: u32 = 0x8A86_3E32;
const SAIL: u32 = 0x8D43_950A;
const APPROACH: u32 = 0x5066_0D52;
const TRANSITION: u32 = 0x443F_45CE;
const SPECIAL: u32 = 0xE15C_AFC5;
const SWIM: u32 = 0x9A00_B7CC;
const SURFACE: u32 = 0xE99B_65D5;
const EXTRA_WATER: u32 = 0x89A9_F6D7;

impl RoutingPath {
    /// Whether the controller can continue without breaking this movement
    /// chain. The relation between movement types is directional.
    pub(crate) fn continues_to(&self, next: &Self) -> bool {
        match (self.hash, next.hash) {
            (SAIL, target) => target == SAIL,
            (_, SAIL | ROAD | ALT_ROAD)
            | (APPROACH | SURFACE, WALK | APPROACH)
            | (WALK, SPECIAL | SURFACE | EXTRA_WATER)
            | (SPECIAL, WALK | SPECIAL | APPROACH)
            | (SWIM, APPROACH)
            | (EXTRA_WATER, WALK) => false,
            _ => true,
        }
    }
}

fn record(hash: u32, end: usize, keep_value: bool) -> SubPathRecord {
    SubPathRecord {
        hash,
        end,
        keep_value,
        ..SubPathRecord::default()
    }
}

fn road(n: &PlanNode) -> bool {
    n.kind == 1 && matches!(n.tag, 0x3B83 | 0x347C)
}

fn sail(n: &PlanNode) -> bool {
    n.flags & 0x800 != 0 && n.tag == 0xA582
}

fn run_end(nodes: &[PlanNode], start: usize, matches: impl Fn(&PlanNode) -> bool) -> usize {
    start
        + nodes[start..]
            .iter()
            .take_while(|node| matches(node))
            .count()
}

fn add_gap(records: &mut Vec<SubPathRecord>, end: usize, hash: u32) {
    if end != 0 && records.last().map(|r| r.end) != Some(end) {
        records.push(record(hash, end, false));
    }
}

fn distance(a: &PlanNode, b: &PlanNode) -> f32 {
    let [x, y, z] = std::array::from_fn(|i| a.position[i] - b.position[i]);
    (z * z + y * y + x * x).sqrt()
}

fn approach(
    nodes: &[PlanNode],
    records: &mut Vec<SubPathRecord>,
    index: usize,
    limit: f32,
    mode: SubPathRecord,
) {
    let previous = records.last().map_or(0, |r| r.end);
    let mut j = index;
    let mut total = 0.0;
    while j > previous {
        j -= 1;
        if j == previous {
            break;
        }
        total += distance(&nodes[j], &nodes[j + 1]);
        if total >= limit {
            break;
        }
    }
    if j > 0 && j + 1 < index {
        records.push(SubPathRecord {
            end: j + 1,
            keep_value: mode.hash != SPECIAL,
            ..mode
        });
    }
}

fn water_run(n: &PlanNode, swim: bool, sail_allowed: bool, extra: bool) -> Option<(u16, u32)> {
    match n.kind {
        0 | 6 if swim && n.flags & 0x100 != 0 => Some((0x100, SWIM)),
        0 | 6 | 13 if (swim || sail_allowed) && n.flags & 0x80 != 0 => Some((0x80, SURFACE)),
        0 | 6 if extra && n.flags & 0x200 != 0 => Some((0x200, EXTRA_WATER)),
        _ => None,
    }
}

/// Select movement intervals and trim unusable leading or interior points.
pub(crate) fn split_subpaths<W: PathWorld>(
    world: &W,
    job: &RoutingJob<'_>,
    _: &PlanParams,
    plan: &mut PathPlan,
) -> Result<Vec<SubPathRecord>, Unsupported> {
    runs(plan, job.options, |id| world.portal_object(id))
}

pub(super) fn runs(
    plan: &mut PathPlan,
    options: [u64; 2],
    mut object: impl FnMut(u64) -> Result<Option<(u32, bool)>, Unsupported>,
) -> Result<Vec<SubPathRecord>, Unsupported> {
    let nodes = &mut plan.nodes;
    if nodes.is_empty() {
        return Ok(Vec::new());
    }
    let opts = RouteOptions {
        primary: options[0],
        secondary: options[1],
    };
    let p = |bit| opts.primary(bit);
    let s = |bit| opts.secondary(bit);
    let mut records = Vec::new();
    let mut mode = record(WALK, 0, false);
    let mut cursor = 0;
    let mut no_walk = p(0x20);
    let force_road = no_walk && !p(1 << 46) && !s(0x20);
    let mut roads = p(0x10) || force_road;
    let mut sailing = s(2);
    // Starting in a vehicle discards the lead-in; the first point after
    // the run is reserved for the change of movement type.
    for (enabled, hash, starts) in [
        (p(0x40) || force_road, ROAD, road as fn(&PlanNode) -> bool),
        (s(8), SAIL, sail),
    ] {
        if !enabled {
            continue;
        }
        let Some(begin) = nodes[cursor..].iter().position(starts).map(|i| i + cursor) else {
            cursor = 0;
            if hash == ROAD {
                roads = false;
                no_walk = false;
            } else {
                sailing = false;
            }
            continue;
        };
        nodes.drain(..begin);
        let end = run_end(nodes, 0, starts);
        records.push(record(hash, end, false));
        cursor = (end + 1).min(nodes.len());
        if no_walk {
            nodes.truncate(cursor);
            return Ok(records);
        }
        if hash == SAIL && cursor == nodes.len() {
            return Ok(records);
        }
    }

    while cursor < nodes.len() && (!no_walk || s(8)) {
        let n = nodes[cursor];
        let index = cursor;
        if roads && !s(4) && road(&n) {
            add_gap(&mut records, index, WALK);
            cursor = run_end(nodes, index, road);
            records.push(record(
                if p(1 << 59) { ALT_ROAD } else { ROAD },
                cursor,
                false,
            ));
            continue;
        }
        if p(1 << 46) && !s(4) && n.kind == 11 {
            records.push(record(WALK, index, true));
            cursor = run_end(nodes, index, |v| v.kind == 11);
            records.push(record(0x5E69_F74B, cursor, true));
            if cursor == nodes.len() {
                break;
            }
        }
        if sailing && sail(&n) {
            add_gap(&mut records, cursor, WALK);
            let end = run_end(nodes, cursor, sail);
            records.push(record(SAIL, end.min(nodes.len() - 1), false));
            cursor = end;
            continue;
        }

        if let Some((flag, hash)) = water_run(&n, p(1 << 60), sailing, !s(4) && p(1 << 61)) {
            let joined = flag != 0x200
                && records.last().is_some_and(|r| {
                    r.hash == APPROACH && nodes.get(r.end).is_some_and(|n| n.flags & 0x1180 != 0)
                });
            if !joined {
                add_gap(&mut records, cursor, mode.hash);
            }
            let end = run_end(nodes, cursor, |v| {
                (matches!(v.kind, 0 | 6) || flag == 0x80 && v.kind == 13) && v.flags & flag != 0
            });
            if end == nodes.len() {
                break;
            }
            records.push(record(hash, end, false));
            cursor = end + usize::from(nodes[end].kind == 7);
            continue;
        }

        let special = |v: &PlanNode| {
            (matches!(v.kind, 0 | 10) || p(1 << 41) && v.kind == 6) && v.flags & 0x40 == 0
        };
        if p(1 << 39) && !s(4) && special(&n) {
            let follows_exit = records
                .last()
                .is_some_and(|r| r.end != cursor && nodes.get(r.end).is_some_and(|v| v.kind == 3));
            add_gap(
                &mut records,
                cursor.saturating_sub(usize::from(follows_exit)),
                mode.hash,
            );
            let end = run_end(nodes, cursor, special);
            if end == nodes.len() {
                break;
            }
            if nodes[end].kind == 2 {
                mode = record(SPECIAL, 0, false);
            } else {
                records.push(record(SPECIAL, end, false));
            }
            cursor = end + usize::from(p(1 << 42) && nodes[end].kind == 7);
            continue;
        }

        if matches!(n.tag, 0xB828 | 0xB0C2) {
            match n.kind {
                2 => {
                    let info = if n.object == 0 {
                        None
                    } else {
                        object(n.object)?
                    };
                    let limit = match info {
                        Some((flags, _)) if flags & 0x1_0000 != 0 => 3.0,
                        Some((_, true)) => 0.25,
                        _ => 2.0,
                    };
                    if let Some(last) = records.last().filter(|r| {
                        r.hash == APPROACH
                            && nodes.get(r.end).is_some_and(|v| distance(v, &n) < 0.5)
                    }) {
                        if last.end + 1 < cursor {
                            nodes.drain(last.end + 1..cursor);
                            cursor = last.end + 1;
                        }
                    } else {
                        approach(nodes, &mut records, cursor, limit, mode);
                    }
                    mode = SubPathRecord {
                        hash: TRANSITION,
                        fields: [n.object as u32, (n.object >> 32) as u32],
                        vector: n.vector(),
                        ..SubPathRecord::default()
                    };
                    records.push(SubPathRecord {
                        end: cursor,
                        hash: APPROACH,
                        keep_value: n.tag == 0xB828,
                        ..mode
                    });
                }
                3 => {
                    if let Some(last) = records.last_mut() {
                        if n.tag == 0xB828 {
                            records.push(SubPathRecord {
                                end: cursor,
                                keep_value: true,
                                ..mode
                            });
                        } else {
                            let first = last.end + 1;
                            if first > cursor {
                                return Err(Unsupported);
                            }
                            nodes.drain(first..cursor);
                            cursor = first;
                            last.end = cursor;
                        }
                    }
                    mode = record(WALK, 0, false);
                }
                _ => (),
            }
        }
        cursor += 1;
    }
    let end = nodes.len() - 1;
    if records.last().map(|r| r.end) != Some(end) {
        records.push(SubPathRecord { end, ..mode });
    }
    Ok(records)
}
