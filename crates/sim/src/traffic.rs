use std::collections::{BTreeMap, VecDeque};

use anyhow::{ensure, Context, Result};
use oh_world::streets::{StreetEdge, StreetKind, StreetNetwork, TravelMode};
use serde::{Deserialize, Serialize};

const BOARDING_TICKS: u16 = 45;
const ALIGHTING_TICKS: u16 = 24;
const FOOT_CM_PER_TICK: u64 = 14;
const VEHICLE_CM_PER_TICK: u64 = 38;

/// The owner, lot endpoints, and chosen mode of one trip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TripRequest {
    pub owner: u32,
    pub origin: u32,
    pub destination: u32,
    pub mode: TravelMode,
}

/// Ordered trip transitions emitted by the fixed-step traffic update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrafficEventKind {
    Boarded,
    Alighted,
    Arrived,
    Cancelled,
    Rerouted,
    Blocked,
}

/// A change of state for one trip, retaining its owner and destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrafficEvent {
    pub trip: TripRequest,
    pub kind: TrafficEventKind,
}

/// Bounded active counts and the total completed and conflicting movements.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrafficCounters {
    pub pedestrians: usize,
    pub vehicles: usize,
    pub active_trips: usize,
    pub arrived: u64,
    pub conflicts: u64,
}

/// World coordinates in meters, heading in radians, and display form for a moving owner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrafficPose {
    pub owner: u32,
    pub xz: [f32; 2],
    pub heading: f32,
    pub vehicle: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
enum Phase {
    Boarding(u16),
    Moving,
    Alighting(u16),
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Trip {
    request: TripRequest,
    phase: Phase,
    node: u32,
    destination_node: u32,
    edges: VecDeque<u32>,
    progress_cm: u64,
    blocked: bool,
    known_revision: Option<u64>,
}

/// Persisted traffic owners, remaining directed paths, and fixed-step progress.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TrafficCheckpoint {
    active: BTreeMap<u32, Trip>,
    arrived: u64,
    conflicts: u64,
}

/// Advances trips in stable owner order without consulting the render or cell cache.
#[derive(Default)]
pub struct Traffic {
    state: TrafficCheckpoint,
}

impl Traffic {
    /// Enqueues a trip after validating both entrances and the route for its travel mode.
    pub fn start(&mut self, network: &mut StreetNetwork, request: TripRequest) -> Result<()> {
        ensure!(request.owner != 0, "zero traffic owner ID");
        ensure!(
            request.origin != request.destination,
            "trip destination is the departure lot"
        );
        ensure!(
            !self.state.active.contains_key(&request.owner),
            "owner already has a trip"
        );
        let route = network.route(request.origin, request.destination, request.mode)?;
        let phase = if request.mode == TravelMode::Vehicle {
            Phase::Boarding(BOARDING_TICKS)
        } else {
            Phase::Moving
        };
        self.state.active.insert(
            request.owner,
            Trip {
                request,
                phase,
                node: route.nodes[0],
                destination_node: *route.nodes.last().unwrap(),
                edges: route.edges.into(),
                progress_cm: 0,
                blocked: false,
                known_revision: Some(network.revision()),
            },
        );
        Ok(())
    }

    /// Cancels one owner's trip and releases its road occupancy immediately.
    pub fn cancel(&mut self, owner: u32) -> Option<TrafficEvent> {
        self.state
            .active
            .remove(&owner)
            .map(|trip| trip.event(TrafficEventKind::Cancelled))
    }

    /// Returns the currently planned movement, including boarding or waiting to cross.
    pub fn request(&self, owner: u32) -> Option<TripRequest> {
        self.state.active.get(&owner).map(|trip| trip.request)
    }

    /// Applies one fixed step. Occupied links remain reserved through the end of the step.
    pub fn tick(&mut self, network: &StreetNetwork) -> Result<Vec<TrafficEvent>> {
        let mut occupied = BTreeMap::new();
        for (&owner, trip) in &self.state.active {
            if trip.progress_cm > 0 {
                let edge = *trip.edges.front().context("active movement has no link")?;
                occupied.insert(owner, Occupancy::new(network, edge)?);
            }
        }
        let mut events = Vec::new();
        for trip in self.state.active.values_mut() {
            trip.tick(
                network,
                &mut occupied,
                &mut events,
                &mut self.state.conflicts,
            )?;
        }
        for event in &events {
            if event.kind == TrafficEventKind::Arrived {
                self.state.active.remove(&event.trip.owner);
                self.state.arrived = self.state.arrived.saturating_add(1);
            }
        }
        Ok(events)
    }

    /// Lists world-space render snapshots for all active trips.
    pub fn poses<'a>(
        &'a self,
        network: &'a StreetNetwork,
    ) -> impl Iterator<Item = TrafficPose> + 'a {
        self.state.active.values().filter_map(|trip| {
            let from = network.node(trip.node)?.xz_cm;
            let reference = trip.edges.front().and_then(|&id| network.link(id));
            let (to, length) = match reference {
                Some((edge, length, _)) => (network.node(edge.to)?.xz_cm, length),
                None => (from, 1),
            };
            let delta = std::array::from_fn::<_, 2, _>(|axis| {
                (i64::from(to[axis]) - i64::from(from[axis])) as f32
            });
            let ratio = trip.progress_cm as f32 / length as f32;
            let xz = std::array::from_fn(|axis| (from[axis] as f32 + delta[axis] * ratio) / 100.);
            Some(TrafficPose {
                owner: trip.request.owner,
                xz,
                heading: delta[0].atan2(delta[1]),
                vehicle: trip.is_vehicle(),
            })
        })
    }

    /// Counts active travel forms and historical arrival and conflict observations.
    pub fn counters(&self) -> TrafficCounters {
        let active_trips = self.state.active.len();
        let vehicles = self
            .state
            .active
            .values()
            .filter(|trip| trip.is_vehicle())
            .count();
        TrafficCounters {
            pedestrians: active_trips - vehicles,
            vehicles,
            active_trips,
            arrived: self.state.arrived,
            conflicts: self.state.conflicts,
        }
    }

    /// Snapshots ownership and progress while omitting output events.
    pub fn checkpoint(&self) -> TrafficCheckpoint {
        self.state.clone()
    }

    /// Restores a verified traffic state against the same authored street IDs.
    pub fn restore(network: &StreetNetwork, state: TrafficCheckpoint) -> Result<Self> {
        for (&owner, trip) in &state.active {
            let mode = trip.request.mode;
            ensure!(
                owner != 0
                    && owner == trip.request.owner
                    && trip.request.origin != trip.request.destination,
                "invalid traffic owner or endpoints"
            );
            let start = network.access_node(trip.request.origin, mode)?;
            let end = network.access_node(trip.request.destination, mode)?;
            ensure!(
                trip.destination_node == end && network.node(trip.node).is_some(),
                "invalid traffic node"
            );
            match trip.phase {
                Phase::Boarding(ticks) => ensure!(
                    mode == TravelMode::Vehicle
                        && trip.node == start
                        && (1..=BOARDING_TICKS).contains(&ticks)
                        && trip.progress_cm == 0,
                    "invalid boarding state"
                ),
                Phase::Alighting(ticks) => ensure!(
                    mode == TravelMode::Vehicle
                        && trip.node == end
                        && (1..=ALIGHTING_TICKS).contains(&ticks)
                        && trip.edges.is_empty()
                        && trip.progress_cm == 0,
                    "invalid alighting state"
                ),
                Phase::Moving => {}
            }
            let mut cursor = trip.node;
            for (index, &id) in trip.edges.iter().enumerate() {
                let (link, length, _) = network.link(id).context("unknown saved travel link")?;
                ensure!(
                    link.from == cursor && link.kind.mode() == mode,
                    "invalid directed traffic path"
                );
                ensure!(
                    index != 0 || trip.progress_cm < length,
                    "traffic progress exceeds its link"
                );
                cursor = link.to;
            }
            ensure!(
                cursor == end
                    && (!trip.edges.is_empty() || trip.progress_cm == 0)
                    && (!trip.blocked || trip.progress_cm == 0),
                "invalid traffic destination or progress"
            );
        }
        Ok(Self { state })
    }
}

impl Trip {
    fn is_vehicle(&self) -> bool {
        self.request.mode == TravelMode::Vehicle && !matches!(self.phase, Phase::Boarding(_))
    }

    fn event(&self, kind: TrafficEventKind) -> TrafficEvent {
        TrafficEvent {
            trip: self.request,
            kind,
        }
    }

    fn tick(
        &mut self,
        network: &StreetNetwork,
        occupied: &mut BTreeMap<u32, Occupancy>,
        events: &mut Vec<TrafficEvent>,
        conflicts: &mut u64,
    ) -> Result<()> {
        match &mut self.phase {
            Phase::Boarding(1) => {
                self.phase = Phase::Moving;
                events.push(self.event(TrafficEventKind::Boarded));
                return Ok(());
            }
            Phase::Alighting(1) => {
                events.extend([
                    self.event(TrafficEventKind::Alighted),
                    self.event(TrafficEventKind::Arrived),
                ]);
                return Ok(());
            }
            Phase::Boarding(ticks) | Phase::Alighting(ticks) => {
                *ticks -= 1;
                return Ok(());
            }
            Phase::Moving => {}
        }
        if self.progress_cm == 0 && self.known_revision != Some(network.revision()) {
            self.known_revision = Some(network.revision());
            if let Some(route) =
                network.route_nodes(self.node, self.destination_node, self.request.mode)
            {
                if !self.edges.iter().copied().eq(route.edges.iter().copied()) || self.blocked {
                    self.edges = route.edges.into();
                    self.blocked = false;
                    events.push(self.event(TrafficEventKind::Rerouted));
                }
            } else if !self.blocked {
                self.blocked = true;
                events.push(self.event(TrafficEventKind::Blocked));
            }
        }
        if self.blocked {
            return Ok(());
        }
        let Some(&id) = self.edges.front() else {
            if self.request.mode == TravelMode::Vehicle {
                self.phase = Phase::Alighting(ALIGHTING_TICKS);
            } else {
                events.push(self.event(TrafficEventKind::Arrived));
            }
            return Ok(());
        };
        let (link, length, _) = network.link(id).context("missing traffic link")?;
        if self.progress_cm == 0 {
            let reservation = Occupancy::new(network, id)?;
            if occupied
                .values()
                .any(|other| reservation.conflicts_with(*other))
            {
                *conflicts = conflicts.saturating_add(1);
                return Ok(());
            }
            occupied.insert(self.request.owner, reservation);
        }
        let step = if self.request.mode == TravelMode::Foot {
            FOOT_CM_PER_TICK
        } else {
            VEHICLE_CM_PER_TICK
        };
        self.progress_cm += step;
        if self.progress_cm >= length {
            self.progress_cm = 0;
            self.node = link.to;
            self.edges.pop_front();
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Occupancy {
    edge: StreetEdge,
    endpoints: [[i32; 2]; 2],
}

impl Occupancy {
    fn new(network: &StreetNetwork, id: u32) -> Result<Self> {
        let (edge, _, _) = network.link(id).context("missing occupancy link")?;
        let endpoints = [
            network
                .node(edge.from)
                .context("missing occupancy source")?
                .xz_cm,
            network
                .node(edge.to)
                .context("missing occupancy destination")?
                .xz_cm,
        ];
        Ok(Self {
            edge: *edge,
            endpoints,
        })
    }

    fn conflicts_with(self, other: Self) -> bool {
        let [a, b] = self.endpoints;
        let [c, d] = other.endpoints;
        if [a, b] == [c, d] || [a, b] == [d, c] {
            return true;
        }
        let crossing = matches!(
            (self.edge.kind, other.edge.kind),
            (StreetKind::Road, StreetKind::Crossing) | (StreetKind::Crossing, StreetKind::Road)
        );
        crossing && intersects(a, b, c, d)
    }
}

fn intersects(a: [i32; 2], b: [i32; 2], c: [i32; 2], d: [i32; 2]) -> bool {
    fn side(a: [i32; 2], b: [i32; 2], c: [i32; 2]) -> i128 {
        let delta = |p: [i32; 2], axis| i128::from(p[axis]) - i128::from(a[axis]);
        delta(b, 0) * delta(c, 1) - delta(b, 1) * delta(c, 0)
    }
    let spans_overlap =
        (0..2).all(|i| a[i].min(b[i]) <= c[i].max(d[i]) && c[i].min(d[i]) <= a[i].max(b[i]));
    spans_overlap
        && side(a, b, c).signum() * side(a, b, d).signum() <= 0
        && side(c, d, a).signum() * side(c, d, b).signum() <= 0
}
