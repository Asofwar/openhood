//! Lot-local roof geometry. Catalog and save I/O stay with each caller.

pub mod grid;
mod outline;
mod peaks;
mod profiles;
mod surface;

pub use grid::RoofShape;
pub use outline::contains;
pub use peaks::{constructed_kind, height};
pub use profiles::Profiles;
pub use surface::Piece;
