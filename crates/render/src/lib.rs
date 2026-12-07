//! wgpu renderer: forward+/deferred, instancing, GPU skinning, shadows, LOD, cutaway walls.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

/// GPU composition for independently authored character material layers.
pub mod character_material;
/// Preparation and drawing for the model preview.
pub mod preview;

mod gpu_texture;
