use std::{
    cmp::Ordering,
    collections::{BTreeMap, BinaryHeap},
};

use glam::Vec3;

use super::{Location, Navigation, Route, RouteError, Segment, Waypoint, CLEAR, NARROW};

#[derive(Clone, Copy)]
struct Pending {
    node: usize,
    cost: f32,
    estimate: f32,
}

impl PartialEq for Pending {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Pending {}

impl PartialOrd for Pending {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Pending {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .estimate
            .total_cmp(&self.estimate)
            .then(other.node.cmp(&self.node))
            .then_with(|| other.cost.total_cmp(&self.cost))
    }
}

#[derive(Clone, Copy)]
struct Arrival {
    previous: usize,
    link: Option<usize>,
}

impl Navigation {
    /// Finds the shortest graph route to a reachable approach point in stable order.
    pub fn route(&self, start: Location, targets: &[Location]) -> Result<Route, RouteError> {
        if targets.is_empty() {
            return Err(RouteError::InvalidEndpoint);
        }
        let start = self.endpoint(start)?.map(|(level, point, support)| {
            (
                level,
                Waypoint::new(self.levels[level].id, point, support.height),
                support,
            )
        });
        let targets = targets
            .iter()
            .map(|&target| self.endpoint(target))
            .collect::<Result<Vec<_>, _>>()?;
        let Some((level, start, start_support)) = start else {
            return Err(RouteError::Isolated);
        };
        let here = Segment(start.xz(), start.xz());
        if targets
            .iter()
            .flatten()
            .any(|&(layer, point, _)| level == layer && point == start.xz())
            && !self.wall_blocks(level, here, false)
            && !self.obstructed(start.level, here)
        {
            return Ok(Route(vec![start]));
        }
        let solve = |access| {
            let sources = self.anchors(level, start.xz(), start_support, access, true);
            let mut goals = BTreeMap::<usize, Vec<Waypoint>>::new();
            let mut heuristic_targets = Vec::new();
            for &(level, point, support) in targets.iter().flatten() {
                let end = Waypoint::new(self.levels[level].id, point, support.height);
                let anchors = self.anchors(level, point, support, access, true);
                if !anchors.is_empty() {
                    heuristic_targets.push(Vec3::from_array(end.position));
                }
                for anchor in anchors {
                    goals.entry(anchor).or_default().push(end);
                }
            }
            self.search(start, &sources, &goals, &heuristic_targets, access)
        };
        if let Some(route) = solve(CLEAR) {
            return Ok(route);
        }
        if (self
            .nodes
            .iter()
            .any(|node| node.outgoing.iter().any(|edge| edge.access == NARROW))
            || self.links.iter().any(|link| link.access == NARROW))
            && solve(NARROW).is_some()
        {
            return Err(RouteError::NarrowOpening);
        }
        Err(RouteError::Isolated)
    }

    fn search(
        &self,
        start: Waypoint,
        starts: &[usize],
        goals: &BTreeMap<usize, Vec<Waypoint>>,
        heuristic_targets: &[Vec3],
        access: u8,
    ) -> Option<Route> {
        if starts.is_empty() || goals.is_empty() {
            return None;
        }
        let heuristic = |node| {
            let position = Vec3::from_array(self.waypoint(node).position);
            heuristic_targets
                .iter()
                .map(|target| position.distance(*target))
                .fold(f32::INFINITY, f32::min)
        };
        let mut costs = vec![f32::INFINITY; self.nodes.len()];
        let mut parents = vec![None; self.nodes.len()];
        let mut queue = BinaryHeap::new();
        for &node in starts {
            let cost = start.distance(self.waypoint(node));
            costs[node] = cost;
            queue.push(Pending {
                node,
                cost,
                estimate: cost + heuristic(node),
            });
        }
        let mut best = None;
        let mut best_cost = f32::INFINITY;
        while let Some(Pending {
            node,
            cost,
            estimate,
        }) = queue.pop()
        {
            if estimate > best_cost {
                break;
            }
            if cost > costs[node] {
                continue;
            }
            let current = self.waypoint(node);
            if let Some(approaches) = goals.get(&node) {
                for &point in approaches {
                    let total = cost + current.distance(point);
                    if total < best_cost {
                        best_cost = total;
                        best = Some((node, point));
                    }
                }
            }
            let mut consider = |to, length, link| {
                let next = cost + length;
                if next < costs[to] {
                    costs[to] = next;
                    parents[to] = Some(Arrival {
                        previous: node,
                        link,
                    });
                    queue.push(Pending {
                        node: to,
                        cost: next,
                        estimate: next + heuristic(to),
                    });
                }
            };
            let [x, z] = self.coordinate(node);
            let [east, south] = self.positive_neighbours(node);
            let width = self.dimensions[0];
            for (other, edge) in [
                (east, self.nodes[node].outgoing[0]),
                (south, self.nodes[node].outgoing[1]),
                (
                    (x > 0).then(|| node - 1),
                    self.nodes[node.saturating_sub(1)].outgoing[0],
                ),
                (
                    (z > 0).then(|| node - width),
                    self.nodes[node.saturating_sub(width)].outgoing[1],
                ),
            ] {
                if let Some(to) = other.filter(|_| edge.access >= access && !edge.obstructed) {
                    consider(to, current.distance(self.waypoint(to)), None);
                }
            }
            for &index in self.departures.get(&node).into_iter().flatten() {
                let link = &self.links[index];
                if link.access >= access && !self.link_obstructed(link) {
                    let length = current.distance(link.from)
                        + link.from.distance(link.to)
                        + link.to.distance(self.waypoint(link.to_node));
                    consider(link.to_node, length, Some(index));
                }
            }
        }
        let (mut node, end) = best?;
        let mut points = vec![end, self.waypoint(node)];
        while let Some(parent) = parents[node] {
            if let Some(index) = parent.link {
                let link = &self.links[index];
                points.push(Waypoint {
                    transition: link.id,
                    ..link.to
                });
                points.push(link.from);
            }
            node = parent.previous;
            points.push(self.waypoint(node));
        }
        points.push(start);
        points.reverse();
        points.dedup();
        Some(Route(points))
    }
}
