//! Pure parsers for individual resource types (GEOM, MLOD/MODL, RCOL, DDS, CASP, OBJD, STBL, tuning XML).
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

/// Scenegraph block directories, mesh layout and buffers.
pub mod rcol;

/// Version 2 localization string tables.
pub mod stbl;
/// DDS pixel formats, borrowed mip payloads, and RGBA previews.
pub mod texture;
/// Community labels for known resource type IDs.
pub mod types;
