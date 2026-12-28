//! Lot-local roof geometry. Catalog and save I/O stay with each caller.

pub mod grid;
mod outline;
mod peaks;
mod profiles;
mod radial;
mod surface;
#[cfg(test)]
mod tests;

pub use grid::RoofShape;
pub use outline::{contains, shelters};
pub use peaks::{constructed_kind, height};
pub use profiles::Profiles;
pub use radial::RadialMesh;
pub use surface::Piece;

pub(crate) fn catalog_key(name: &str, type_id: u32) -> oh_dbpf::Tgi {
    let instance = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(byte.to_ascii_lowercase())
    });
    oh_dbpf::Tgi {
        type_id,
        group: 0,
        instance,
    }
}

/// Special floor product representing the roof tool's flat covering.
pub fn flat_finish_key() -> oh_dbpf::Tgi {
    catalog_key("FlatRoofFloor", oh_formats::catalog_wall::FINISH_TYPE)
}

/// The product of every roof piece whose own product is not installed.
pub fn missing_style_key() -> oh_dbpf::Tgi {
    catalog_key("Gable", oh_formats::types::ROOF_STYLE)
}

/// The product to look up for a stored key. Loading a lot replaces the
/// former tall gable, which no shipped package holds, by the present one.
pub fn current_style_key(stored: oh_dbpf::Tgi) -> oh_dbpf::Tgi {
    if stored == catalog_key("TallGableMountain", oh_formats::types::ROOF_STYLE) {
        catalog_key("TallGable", oh_formats::types::ROOF_STYLE)
    } else {
        stored
    }
}

/// Default automatic roof product.
pub fn default_style_key() -> oh_dbpf::Tgi {
    catalog_key("Hipped", oh_formats::types::ROOF_STYLE)
}
