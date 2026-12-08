//! Simulation core: game time, motives, interaction queue, autonomy, relationships, pathfinding.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

/// Game calendar and ordered schedule events.
pub mod clock;
/// Fixed-tick interactions, queues and reservations.
pub mod interactions;
/// Fixed-step route following and foot placement.
pub mod locomotion;
/// Route finding over authored lot geometry.
pub mod navigation;
/// Deterministic needs and scored action selection.
pub mod needs;
