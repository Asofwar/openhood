//! Insertion links existing paths. Substitution installs independent ones.
use super::SavedRoute;
use crate::{
    route_plan::{PathProgress, PlanState, RouteEnd, Unsupported},
    route_search::planner::path::{route_length, RoutingPath},
};
use std::sync::Arc;

mod geometry;
mod intersections;

enum EndPolicy {
    FromRoute(Option<RouteEnd>),
    Geometry { cyclic: bool, update: bool },
}

pub(crate) struct Incoming {
    paths: Arc<[RoutingPath]>,
    progress: Vec<PathProgress>,
    shares: Vec<Option<Arc<()>>>,
    end: EndPolicy,
}

impl SavedRoute {
    pub(crate) fn incoming(&mut self) -> Incoming {
        let plan = &mut self.plan;
        let count = plan.subpaths.len();
        plan.shared_paths.resize(count, None);
        for id in &mut plan.shared_paths {
            id.get_or_insert_with(|| Arc::new(()));
        }
        let mut progress = plan.progress.clone();
        progress.resize(count, PathProgress::default());
        Incoming {
            paths: Arc::clone(&plan.subpaths),
            shares: plan.shared_paths.clone(),
            progress,
            end: EndPolicy::FromRoute(plan.end),
        }
    }

    /// A past-end insertion appends, including the source's terminal pose.
    /// List-relative positions are shifted, but the body stays on its leg.
    pub(crate) fn insert_paths(
        &mut self,
        index: usize,
        incoming: Incoming,
        position: Option<[f32; 3]>,
    ) -> Result<(), Unsupported> {
        let mut plan = self.plan.clone();
        let count = incoming.paths.len();
        let before = plan.subpaths.len();
        let at = index.min(before);
        let mut paths = Vec::with_capacity(before + count);
        paths.extend_from_slice(&plan.subpaths[..at]);
        paths.extend_from_slice(&incoming.paths);
        paths.extend_from_slice(&plan.subpaths[at..]);
        plan.subpaths = paths.into();
        plan.shared_paths.resize(before, None);
        plan.shared_paths.splice(at..at, incoming.shares);
        plan.progress.resize(before, PathProgress::default());
        plan.progress.splice(at..at, incoming.progress);
        for cursor in [&mut plan.following, &mut plan.loop_start]
            .into_iter()
            .flatten()
        {
            if *cursor >= at {
                *cursor += count;
            }
        }
        match incoming.end {
            EndPolicy::FromRoute(end) => {
                if at == before {
                    plan.end = end;
                }
            }
            EndPolicy::Geometry { cyclic, update } => {
                plan.following = Some(0);
                if cyclic {
                    plan.loop_start = Some(at);
                }
                if update {
                    if let Some(position) = plan.subpaths.last().and_then(RoutingPath::end_point) {
                        let forward = plan.end.and_then(|end| end.forward).map(|_| [0., 0., 1.]);
                        plan.end = Some(RouteEnd { position, forward });
                    }
                }
            }
        }
        let total = route_length(&plan.subpaths);
        let remaining = match position {
            Some(p) => {
                let distance = plan
                    .current_index()
                    .and_then(|i| plan.subpaths.get(i))
                    .filter(|path| !path.nodes.is_empty())
                    .map(|path| path.event_distance(p))
                    .transpose()?
                    .unwrap_or(0.);
                (total - distance).to_bits()
            }
            None => self.route.routing_words[2],
        };
        self.route.routing_words[1] = total.to_bits();
        self.route.routing_words[2] = remaining;
        self.plan = plan;
        Ok(())
    }

    pub(crate) fn replace_paths(&mut self, source: &PlanState) {
        self.plan.subpaths = Arc::from(source.subpaths.as_ref());
        self.plan.end = source.end;
        self.plan.loop_start = source.loop_start.filter(|&i| i < self.plan.subpaths.len());
        self.plan.shared_paths.clear();
        self.plan.progress.clear();
        self.reset_current_path();
    }

    pub(crate) fn can_substitute(&self) -> bool {
        !self.group.route_members && self.group.members.is_empty()
    }

    pub(crate) fn reattach(
        &mut self,
        position: [f32; 3],
    ) -> Result<Option<(usize, PathProgress)>, Unsupported> {
        let Some(index) = self.plan.current_index() else {
            self.plan.active = false;
            return Ok(None);
        };
        let path = &self.plan.subpaths[index];
        if path.nodes.is_empty() {
            self.plan.active = false;
            return Ok(None);
        }
        let mut progress = PathProgress::default();
        progress.distance = progress.cursor.distance_at(path, position)?;
        self.plan
            .progress
            .resize(index + 1, PathProgress::default());
        self.plan.progress[index] = progress;
        self.plan.following = Some(index);
        Ok(Some((index, progress)))
    }

    pub(crate) fn deactivate(&mut self) {
        self.plan.active = false;
    }

    /// Copy only the legs with matching identity. A full clone, a fresh
    /// replan or a popped prefix cannot receive later edits by index.
    pub(crate) fn apply_shared_edits(
        &mut self,
        changed: &PlanState,
        previous: &[RoutingPath],
    ) -> bool {
        if self.plan.shared_paths.is_empty() {
            return false;
        }
        let mut updated = false;
        for (i, old) in previous.iter().enumerate() {
            let Some(id) = changed.shared_paths.get(i).and_then(Option::as_ref) else {
                continue;
            };
            let Some(new) = changed.subpaths.get(i).filter(|path| *path != old) else {
                continue;
            };
            for (j, other) in self.plan.shared_paths.iter().enumerate() {
                if other
                    .as_ref()
                    .is_some_and(|candidate| Arc::ptr_eq(id, candidate))
                {
                    Arc::make_mut(&mut self.plan.subpaths)[j].clone_from(new);
                    updated = true;
                }
            }
        }
        updated
    }
}

#[cfg(test)]
mod tests;
