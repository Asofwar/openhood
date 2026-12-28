//! ECS world (bevy_ecs), world cells, lots, rooms, streaming of active cells.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

/// Data shared by the simulation and authored action scripts.
pub mod action;
pub mod change_log;
/// Authored lot documents and transactional ECS scene loading.
pub mod lot;
/// Lot-local geometry changes shared between the simulation and viewer.
pub mod lot_build;
/// Detailed lot requests and published frame readiness.
pub mod lot_detail;
/// Room lighting readiness of detailed lots.
pub mod lot_lighting;
pub mod lot_lighting_ambient;
pub mod lot_lighting_job;
pub mod lot_lighting_lights;
/// Roof footprints, surface heights and profiles shared by the host and viewer.
pub mod lot_roof;
/// Shading maps of roofs and outer walls.
pub mod lot_shading;
pub mod lot_weather;
/// Native entities restored from saved world object groups.
pub mod native_objects;
/// Authored neighborhood cells and stable lot placement.
pub mod neighborhood;
/// Runtime for particle effects loaded from installed game resources.
pub mod particles;
pub mod precipitation;
/// Stable city streets, lot entrances, and deterministic directed routes.
pub mod streets;
