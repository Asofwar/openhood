//! Async asset loading, ref-counted caches, GPU-ready conversion and memory budgets.
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

/// Object catalog and references resolved against an installation.
pub mod catalog;

mod server;
pub use server::{AssetRef, AssetServer, AssetState, Handle, LoadedAsset, Metrics};
