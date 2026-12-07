//! Async asset loading, ref-counted caches, GPU-ready conversion and memory budgets.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

/// Character part catalog and visual references resolved against an installation.
pub mod cas_catalog;
/// Object catalog and references resolved against an installation.
pub mod catalog;

mod server;
pub use server::{AssetRef, AssetServer, AssetState, Handle, LoadedAsset, Metrics};
