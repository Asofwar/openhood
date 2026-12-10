//! Simulation core: game time, motives, interaction queue, autonomy, relationships, pathfinding.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

/// Work and school schedules, presence and completed attendance.
pub mod attendance;
/// Trip planning across the outdoor network and the two lot navmeshes.
pub mod city_route;
/// Game calendar and ordered schedule events.
pub mod clock;
/// A playable family and command routing for its selected member.
pub mod household;
/// Fixed-tick interactions, queues and reservations.
pub mod interactions;
/// Fixed-step route following and foot placement.
pub mod locomotion;
/// Route finding over authored lot geometry.
pub mod navigation;
/// Deterministic needs and scored action selection.
pub mod needs;
/// Social actions and symmetric relationship results.
pub mod social;
/// Fixed-step pedestrian and vehicle movement on the city street graph.
pub mod traffic;
