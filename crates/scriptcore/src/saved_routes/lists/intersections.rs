//! A crossing admits a cut at any existing vertex between its two edges.
use super::{Arc, PlanState, RoutingPath, SavedRoute};
use crate::route_search::planner::path::{segments, PathNode};

const WALK: u32 = 0xc660_0b67;

fn intersects(first: &[PathNode], second: &[PathNode]) -> bool {
    let [ax, _, az, _] = first[0].point;
    let [bx, _, bz, _] = first[1].point;
    let [cx, _, cz, _] = second[0].point;
    let [dx, _, dz, _] = second[1].point;
    let (ux, uz, vx, vz) = (bx - ax, bz - az, cx - dx, cz - dz);
    let det = vz * ux - uz * vx;
    if det.abs() < 0.01 {
        return false;
    }
    let inv = 1. / det;
    let (qx, qz) = (cx - ax, cz - az);
    let s = (vz * qx - qz * vx) * inv;
    let t = (qz * ux - uz * qx) * inv;
    (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&t)
}

fn crossings(path: &RoutingPath) -> impl Iterator<Item = (usize, usize)> + '_ {
    path.nodes.windows(2).enumerate().flat_map(|(i, a)| {
        path.nodes
            .windows(2)
            .enumerate()
            .skip(i + 2)
            .filter_map(move |(j, b)| intersects(a, b).then_some((i + 1, j)))
    })
}

fn cuts(path: &RoutingPath) -> Vec<usize> {
    // Lower bounds arrive in order. Once the next interval begins beyond
    // the common upper bound no later pair can use that cut.
    let mut result = Vec::new();
    let mut window: Option<(usize, usize)> = None;
    for (start, end) in crossings(path) {
        if let Some((lo, hi)) = window {
            if start <= hi {
                window = Some((start, hi.min(end)));
                continue;
            }
            result.push(lo + (hi - lo) / 2);
        }
        window = Some((start, end));
    }
    if let Some((lo, hi)) = window {
        result.push(lo + (hi - lo) / 2);
    }
    result
}

fn heading([x, y, z, _]: [f32; 4]) -> [f32; 4] {
    let ([rx, ry, rz, _], _) = segments::normalize([z, 0., -x, 0.]);
    let ([ux, uy, uz, _], _) = segments::normalize([-y * x, x * x + z * z, -y * z, 0.]);
    oh_world::native_objects::slot_rotation([rx, ry, rz], [ux, uy, uz], [x, y, z])
}

fn take_prefix(path: &mut RoutingPath, count: usize) -> RoutingPath {
    let at = path.nodes[count].point;
    let mut prefix = RoutingPath {
        nodes: path.nodes.drain(..count).collect(),
        hash: path.hash,
        fields: path.fields,
        vector: path.vector,
        ..Default::default()
    };
    let last = &mut prefix.nodes[count - 1];
    let equal = |a: [f32; 4]| (0..3).all(|i| (a[i] - at[i]).abs() <= 1. / 65536.);
    let end = std::array::from_fn(|i| last.point[i] + last.direction[i] * last.length);
    if !equal(end) && !equal(last.point) {
        (last.direction, last.length) =
            segments::normalize(std::array::from_fn(|i| at[i] - last.point[i]));
    }
    prefix.rotation = heading(last.direction);
    prefix.finalize();
    prefix.mark_end_groups();
    path.finalize();
    path.mark_end_groups();
    prefix
}

pub(crate) struct Subdivision {
    /// The original entries after cutting, still at their old indices.
    pub(crate) tails: PlanState,
    pub(crate) indices: Vec<usize>,
}

impl SavedRoute {
    pub(crate) fn self_intersects(&self) -> bool {
        self.plan
            .subpaths
            .iter()
            .any(|p| crossings(p).next().is_some())
    }

    pub(crate) fn subdivide_crossings(&mut self) -> Option<Subdivision> {
        let plan = &mut self.plan;
        let first = plan
            .subpaths
            .iter()
            .position(|p| p.hash == WALK && crossings(p).next().is_some())?;
        let mut pieces = Vec::with_capacity(plan.subpaths.len() + 1);
        let mut indices = Vec::with_capacity(plan.subpaths.len());
        let mut loop_start = plan.loop_start;
        let mut aliases = std::collections::HashMap::<*const (), usize>::new();
        for i in 0..plan.subpaths.len() {
            let id = plan
                .shared_paths
                .get(i)
                .and_then(Option::as_ref)
                .map(Arc::as_ptr);
            if let Some(&original) = id.as_ref().and_then(|id| aliases.get(id)) {
                let tail = plan.subpaths[original].clone();
                Arc::make_mut(&mut plan.subpaths)[i] = tail;
                if let Some(progress) = plan.progress.get_mut(i) {
                    *progress = Default::default();
                }
            } else if i >= first && plan.subpaths[i].hash == WALK {
                let mut consumed = 0;
                for cut in cuts(&plan.subpaths[i]) {
                    let path = &mut Arc::make_mut(&mut plan.subpaths)[i];
                    pieces.push((take_prefix(path, cut - consumed), None, Default::default()));
                    consumed = cut;
                    if let Some(start) = &mut loop_start {
                        if plan.loop_start.is_some_and(|at| i <= at) {
                            *start += 1;
                        }
                    }
                }
                if consumed > 0 {
                    if let Some(id) = id {
                        aliases.insert(id, i);
                    }
                    if let Some(progress) = plan.progress.get_mut(i) {
                        *progress = Default::default();
                    }
                }
            }
            indices.push(pieces.len());
            pieces.push((
                plan.subpaths[i].clone(),
                plan.shared_paths.get(i).cloned().flatten(),
                plan.progress.get(i).copied().unwrap_or_default(),
            ));
        }
        let tails = plan.clone();
        let mut paths = Vec::with_capacity(pieces.len());
        plan.progress.clear();
        plan.shared_paths.clear();
        for (path, id, progress) in pieces {
            paths.push(path);
            if !tails.shared_paths.is_empty() {
                plan.shared_paths.push(id);
            }
            plan.progress.push(progress);
        }
        plan.subpaths = paths.into();
        plan.loop_start = loop_start;
        self.reset_current_path();
        Some(Subdivision { tails, indices })
    }
}
