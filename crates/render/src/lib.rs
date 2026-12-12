//! wgpu renderer: forward+/deferred, instancing, GPU skinning, shadows, LOD, cutaway walls.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

/// GPU composition for independently authored character material layers.
pub mod character_material;
/// Preparation and drawing for the model preview.
pub mod preview;
/// Controls the optional process-local Tracy client for render CPU profiling.
#[cfg(feature = "tracy")]
pub mod profiling;
/// Heightfield geometry and GPU terrain paint.
pub mod terrain;

mod gpu_texture;
