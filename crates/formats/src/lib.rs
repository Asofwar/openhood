//! Pure parsers for individual resource types (GEOM, MLOD/MODL, RCOL, DDS, CASP, OBJD, STBL, tuning XML).
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

/// Version 2 localization string tables.
pub mod stbl;
/// Community labels for known resource type IDs.
pub mod types;
