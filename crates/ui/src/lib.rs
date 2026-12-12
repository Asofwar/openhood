//! Developer tools (egui) and the in-game interface.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

/// Controls and diagnostics for a character preview.
pub mod character;
/// Authored character geometry, materials and skin setup.
pub mod character_demo;
pub mod character_material;
/// Prepares authored lots and their playable household sessions.
pub mod lot_data;
/// Native window and render-target support for the game and tools.
pub mod native;
/// Background loading and persistence for authored neighborhood cells.
pub mod neighborhood;
/// Controls and typography for the model viewer.
pub mod viewer;
/// Resolves catalog entries and prepares model previews.
pub mod viewer_data;
