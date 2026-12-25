//! Async asset loading, ref-counted caches, GPU-ready conversion and memory budgets.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

/// Exact-name lookup for installed animation resources.
pub mod animation;

/// Installed world camera projection and atmospheric settings.
pub mod camera_profile;
/// Character part catalog and visual references resolved against an installation.
pub mod cas_catalog;
/// Parts that the game prefers when a request names none.
pub mod cas_defaults;
/// Object catalog and references resolved against an installation.
pub mod catalog;
/// Versioned presets authored for the character viewer.
pub mod character;
/// Assembly and diagnostics for static, independently authored characters.
pub mod character_assembly;
/// CPU composition of authored and in-memory texture recipes.
pub mod compositor;
/// Loads a selected outfit from installed character presets.
pub mod game_character;
/// Resource resolution and neutral-mesh deformation for authored characters.
pub mod morphs;
/// The hash table whose iteration order the game's lists follow.
pub mod object_table;
/// Read-only checks of the resource graph behind packaged presets.
pub mod preset_audit;
/// Resolves authored Swarm particle graphs and their textures.
pub mod swarm;

/// Yields the processor of loading threads to the simulation and the frames.
#[allow(unsafe_code)]
pub mod background;
mod server;
pub use server::{AssetRef, AssetServer, AssetState, Handle, LoadedAsset, Metrics, SharedVfs};
