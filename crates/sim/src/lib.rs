//! Simulation core: game time, motives, interaction queue, autonomy, relationships, pathfinding.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

/// Fixed-step route following and foot placement.
pub mod locomotion;
/// Route finding over authored lot geometry.
pub mod navigation;
