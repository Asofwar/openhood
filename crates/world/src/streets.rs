use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
    fmt,
};

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

use crate::neighborhood::Neighborhood;

/// Supported path constraints on the outdoor network.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TravelMode {
    Foot,
    Vehicle,
}

/// The physical traversal type of a directed link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StreetKind {
    Road,
    Sidewalk,
    Crossing,
}

impl StreetKind {
    /// Returns the traversal mode allowed to use this physical link.
    pub fn mode(self) -> TravelMode {
        match self {
            Self::Road => TravelMode::Vehicle,
            Self::Sidewalk | Self::Crossing => TravelMode::Foot,
        }
    }
}

/// A persistent outdoor route node in world centimeters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StreetNode {
    pub id: u32,
    pub xz_cm: [i32; 2],
}

/// A directed street connection. Two-way travel uses two separate links.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StreetEdge {
    pub id: u32,
    pub from: u32,
    pub to: u32,
    pub kind: StreetKind,
}

/// Connects one lot-local waypoint to the sidewalk and optionally to a vehicle node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Entrance {
    pub lot: u32,
    pub walk_node: u32,
    pub drive_node: Option<u32>,
    pub level: u32,
    pub local_xz_cm: [u32; 2],
}

/// Versioned street data owned independently of the loaded terrain or meshes.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StreetSpec {
    pub version: u32,
    pub nodes: Vec<StreetNode>,
    pub edges: Vec<StreetEdge>,
    pub entrances: Vec<Entrance>,
}

/// Identifies one cached route by endpoint lot IDs and permitted traversal mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct StreetRouteRequest {
    pub origin: u32,
    pub destination: u32,
    pub mode: TravelMode,
}

/// The traversed node and directed edge sequences with their summed length in centimeters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreetRoute {
    pub nodes: Vec<u32>,
    pub edges: Vec<u32>,
    pub distance_cm: u64,
}

/// Runtime link availability stored alongside a session's active trips.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StreetClosures {
    revision: u64,
    closed: Vec<u32>,
}

/// Distinguishes unknown lots, blocked access, and directed connectivity failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreetRouteError {
    UnknownLot(u32),
    MissingEntrance(u32),
    ModeUnavailable {
        lot: u32,
        mode: TravelMode,
    },
    ClosedConnection {
        origin: u32,
        destination: u32,
        mode: TravelMode,
    },
    NoDirectedPath {
        origin: u32,
        destination: u32,
        mode: TravelMode,
    },
}

impl fmt::Display for StreetRouteError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::UnknownLot(lot) => write!(formatter, "unknown lot {lot}"),
            Self::MissingEntrance(lot) => write!(formatter, "lot {lot} has no street entrance"),
            Self::ModeUnavailable { lot, mode } => {
                write!(formatter, "lot {lot} has no {mode:?} access")
            }
            Self::ClosedConnection {
                origin,
                destination,
                mode,
            } => write!(
                formatter,
                "closed links block the {mode:?} route from lot {origin} to lot {destination}"
            ),
            Self::NoDirectedPath {
                origin,
                destination,
                mode,
            } => write!(
                formatter,
                "no directed {mode:?} route from lot {origin} to lot {destination}"
            ),
        }
    }
}

impl std::error::Error for StreetRouteError {}

struct Link {
    spec: StreetEdge,
    distance_cm: u64,
    open: bool,
}

#[derive(Default)]
struct Search {
    distances: BTreeMap<u32, u64>,
    previous: BTreeMap<u32, u32>,
}

/// A directed outdoor network with independently retained metadata and route cache.
pub struct StreetNetwork {
    lots: BTreeMap<u32, [f64; 2]>,
    nodes: BTreeMap<u32, StreetNode>,
    edges: BTreeMap<u32, Link>,
    entrances: BTreeMap<u32, Entrance>,
    outgoing: BTreeMap<u32, Vec<u32>>,
    incoming: BTreeMap<u32, Vec<u32>>,
    routes: BTreeMap<StreetRouteRequest, StreetRoute>,
    revision: u64,
}

impl StreetNetwork {
    /// Validates all node, edge, and lot references before making routes available.
    pub fn new(city: &Neighborhood, spec: StreetSpec) -> Result<Self> {
        ensure!(spec.version == 1, "unsupported street version");
        let lots = city
            .cells()
            .flat_map(|cell| {
                let origin = city.cell_origin(cell.coord);
                cell.lots.iter().map(move |lot| {
                    (
                        lot.id,
                        std::array::from_fn(|axis| origin[axis] + f64::from(lot.offset[axis])),
                    )
                })
            })
            .collect();
        let mut nodes = BTreeMap::new();
        for node in spec.nodes {
            ensure!(node.id != 0, "zero street node ID");
            let position = node.xz_cm.map(|axis| f64::from(axis) / 100.);
            ensure!(
                city.cell_at(position)
                    .and_then(|coord| city.cell(coord))
                    .is_some(),
                "street node {} lies outside the neighborhood",
                node.id
            );
            ensure!(
                nodes.insert(node.id, node).is_none(),
                "duplicate street node {}",
                node.id
            );
        }
        let mut edges = BTreeMap::new();
        let mut outgoing = BTreeMap::<u32, Vec<u32>>::new();
        let mut incoming = BTreeMap::<u32, Vec<u32>>::new();
        for edge in spec.edges {
            ensure!(edge.id != 0, "zero street edge ID");
            let from = nodes
                .get(&edge.from)
                .with_context(|| format!("unknown source of street edge {}", edge.id))?;
            let to = nodes
                .get(&edge.to)
                .with_context(|| format!("unknown destination of street edge {}", edge.id))?;
            let distance_cm = distance(from.xz_cm, to.xz_cm);
            ensure!(distance_cm > 0, "zero length street edge {}", edge.id);
            ensure!(
                edges
                    .insert(
                        edge.id,
                        Link {
                            spec: edge,
                            distance_cm,
                            open: true
                        }
                    )
                    .is_none(),
                "duplicate street edge {}",
                edge.id
            );
            outgoing.entry(edge.from).or_default().push(edge.id);
            incoming.entry(edge.to).or_default().push(edge.id);
        }
        for edges in outgoing.values_mut().chain(incoming.values_mut()) {
            edges.sort_unstable();
        }
        let mut entrances = BTreeMap::new();
        for entry in spec.entrances {
            ensure!(
                city.lot(entry.lot).is_some(),
                "street entrance refers to unknown lot {}",
                entry.lot
            );
            ensure!(
                entry.level != 0,
                "zero entrance level for lot {}",
                entry.lot
            );
            ensure!(
                nodes.contains_key(&entry.walk_node)
                    && entry.drive_node.map_or(true, |id| nodes.contains_key(&id)),
                "unknown street node at lot {}",
                entry.lot
            );
            ensure!(
                entrances.insert(entry.lot, entry).is_none(),
                "duplicate entrance for lot {}",
                entry.lot
            );
        }
        Ok(Self {
            lots,
            nodes,
            edges,
            entrances,
            outgoing,
            incoming,
            routes: BTreeMap::new(),
            revision: 0,
        })
    }

    /// Returns a node even if its cell's lot data is unloaded.
    pub fn node(&self, id: u32) -> Option<&StreetNode> {
        self.nodes.get(&id)
    }

    /// Returns a lot's outdoor links and lot-local navigation waypoint.
    pub fn entrance(&self, lot: u32) -> Option<&Entrance> {
        self.entrances.get(&lot)
    }

    /// Resolves a lot entrance in world meters without loading the lot.
    pub fn entrance_position(&self, lot: u32) -> Option<[f64; 2]> {
        let origin = self.lots.get(&lot)?;
        let entry = self.entrance(lot)?;
        Some(std::array::from_fn(|axis| {
            origin[axis] + f64::from(entry.local_xz_cm[axis]) / 100.
        }))
    }

    /// Iterates directed edges and their current availability in stable ID order.
    pub fn edges(&self) -> impl Iterator<Item = (&StreetEdge, bool)> + '_ {
        self.edges.values().map(|link| (&link.spec, link.open))
    }

    /// Looks up one directed physical link, its length in centimeters, and its availability.
    pub fn link(&self, id: u32) -> Option<(&StreetEdge, u64, bool)> {
        self.edges
            .get(&id)
            .map(|link| (&link.spec, link.distance_cm, link.open))
    }

    /// Makes accepted closure and reopening changes observable to trips already on the street.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Captures the accepted closure state and matching graph revision.
    pub fn closures(&self) -> StreetClosures {
        StreetClosures { revision: self.revision, closed: self.edges.iter().filter_map(|(&id, link)| (!link.open).then_some(id)).collect() }
    }

    /// Applies a saved closure state before restoring vehicles on the graph.
    pub fn restore_closures(&mut self, snapshot: StreetClosures) -> Result<()> {
        ensure!(snapshot.closed.windows(2).all(|pair| pair[0] < pair[1])
            && snapshot.closed.iter().all(|id| self.edges.contains_key(id)), "invalid saved street closures");
        for (&id, link) in &mut self.edges {
            link.open = snapshot.closed.binary_search(&id).is_err();
        }
        self.routes.clear();
        self.revision = snapshot.revision;
        Ok(())
    }

    /// Finds a fresh path between outdoor nodes, using only open links of the selected travel mode.
    pub fn route_nodes(&self, start: u32, end: u32, mode: TravelMode) -> Option<StreetRoute> {
        if !self.nodes.contains_key(&start) || !self.nodes.contains_key(&end) {
            return None;
        }
        let search = self.search(start, Some(end), mode, false, false);
        self.route_from_search(start, end, &search)
    }

    /// Finds the shortest legal route between lot entrances and retains successful routes.
    pub fn route(
        &mut self,
        origin: u32,
        destination: u32,
        mode: TravelMode,
    ) -> Result<StreetRoute, StreetRouteError> {
        let request = StreetRouteRequest {
            origin,
            destination,
            mode,
        };
        if let Some(route) = self.routes.get(&request) {
            return Ok(route.clone());
        }
        let start = self.access_node(origin, mode)?;
        let end = self.access_node(destination, mode)?;
        let Some(route) = self.route_nodes(start, end, mode) else {
            let with_closed = self.search(start, Some(end), mode, false, true);
            return Err(if with_closed.distances.contains_key(&end) {
                StreetRouteError::ClosedConnection {
                    origin,
                    destination,
                    mode,
                }
            } else {
                StreetRouteError::NoDirectedPath {
                    origin,
                    destination,
                    mode,
                }
            });
        };
        self.routes.insert(request, route.clone());
        Ok(route)
    }

    fn route_from_search(&self, start: u32, end: u32, search: &Search) -> Option<StreetRoute> {
        let distance_cm = *search.distances.get(&end)?;
        let mut route = StreetRoute {
            distance_cm,
            nodes: vec![end],
            edges: Vec::new(),
        };
        let mut node = end;
        while node != start {
            let edge = search.previous[&node];
            route.edges.push(edge);
            node = self.edges[&edge].spec.from;
            route.nodes.push(node);
        }
        route.nodes.reverse();
        route.edges.reverse();
        Some(route)
    }

    /// Changes one directed edge and returns the route keys that now require a new path.
    pub fn set_edge_open(&mut self, id: u32, open: bool) -> Result<Vec<StreetRouteRequest>> {
        let link = self
            .edges
            .get(&id)
            .with_context(|| format!("unknown street edge {id}"))?;
        if link.open == open {
            return Ok(Vec::new());
        }
        let affected = if open {
            self.routes_using_opening(link)
        } else {
            self.routes
                .iter()
                .filter_map(|(&key, route)| route.edges.contains(&id).then_some(key))
                .collect()
        };
        self.edges.get_mut(&id).unwrap().open = open;
        self.revision = self.revision.wrapping_add(1);
        for key in &affected {
            self.routes.remove(key);
        }
        Ok(affected)
    }

    fn routes_using_opening(&self, link: &Link) -> Vec<StreetRouteRequest> {
        let mode = link.spec.kind.mode();
        if !self.routes.keys().any(|key| key.mode == mode) {
            return Vec::new();
        }
        // The shortest candidate through the opened edge has independent prefix and suffix costs.
        let prefixes = self.search(link.spec.from, None, mode, true, false);
        let suffixes = self.search(link.spec.to, None, mode, false, false);
        self.routes
            .iter()
            .filter_map(|(&key, route)| {
                if key.mode != mode {
                    return None;
                }
                let start = route.nodes.first()?;
                let end = route.nodes.last()?;
                let through = prefixes
                    .distances
                    .get(start)?
                    .saturating_add(link.distance_cm)
                    .saturating_add(*suffixes.distances.get(end)?);
                (through <= route.distance_cm).then_some(key)
            })
            .collect()
    }

    /// Resolves the outdoor node used to enter or leave a lot in the requested mode.
    pub fn access_node(&self, lot: u32, mode: TravelMode) -> Result<u32, StreetRouteError> {
        if !self.lots.contains_key(&lot) {
            return Err(StreetRouteError::UnknownLot(lot));
        }
        let entrance = self
            .entrance(lot)
            .ok_or(StreetRouteError::MissingEntrance(lot))?;
        match mode {
            TravelMode::Foot => Ok(entrance.walk_node),
            TravelMode::Vehicle => entrance
                .drive_node
                .ok_or(StreetRouteError::ModeUnavailable { lot, mode }),
        }
    }

    fn search(
        &self,
        start: u32,
        goal: Option<u32>,
        mode: TravelMode,
        reverse: bool,
        include_closed: bool,
    ) -> Search {
        let mut paths = Search::default();
        paths.distances.insert(start, 0);
        let mut queue = BinaryHeap::from([Reverse((0, start))]);
        let adjacency = if reverse {
            &self.incoming
        } else {
            &self.outgoing
        };
        while let Some(Reverse((cost, node))) = queue.pop() {
            if Some(node) == goal {
                break;
            }
            if cost != paths.distances[&node] {
                continue;
            }
            for &id in adjacency.get(&node).into_iter().flatten() {
                let link = &self.edges[&id];
                if link.spec.kind.mode() != mode || (!link.open && !include_closed) {
                    continue;
                }
                let next = if reverse {
                    link.spec.from
                } else {
                    link.spec.to
                };
                let next_cost = cost.saturating_add(link.distance_cm);
                if paths
                    .distances
                    .get(&next)
                    .map_or(true, |&previous| next_cost < previous)
                {
                    paths.distances.insert(next, next_cost);
                    paths.previous.insert(next, id);
                    queue.push(Reverse((next_cost, next)));
                }
            }
        }
        paths
    }
}

fn distance(start: [i32; 2], end: [i32; 2]) -> u64 {
    let [dx, dz] = std::array::from_fn(|axis| u64::from(start[axis].abs_diff(end[axis])));
    let square = u128::from(dx).pow(2) + u128::from(dz).pow(2);
    let mut low = dx.max(dz);
    let mut high = dx + dz + 1;
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if u128::from(middle).pow(2) <= square {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}
