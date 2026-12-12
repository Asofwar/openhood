//! Cell restrictions shared by water goal and street planning.

use crate::route_plan::Unsupported;
use crate::route_search::{candidate::is_water_path, world::SavedSearchWorld};

fn cell_open([region, flags]: [u8; 2], required: u8, path_type: u32) -> bool {
    if region == 127 || (required != 0 && region != required) {
        return false;
    }
    let blocked = match path_type {
        0x4100 => 4,
        0x4200 => 8,
        0x4300 => 16,
        _ if is_water_path(path_type) => 2,
        _ => 0,
    };
    flags & blocked == 0
}

impl SavedSearchWorld<'_> {
    pub(crate) fn water_cell_open(
        &self,
        region: u8,
        cell: u32,
        path_type: u32,
    ) -> Result<bool, Unsupported> {
        let grid = self.world_map()?.grid;
        let index = cell as usize;
        if cell > grid.width.checked_mul(grid.height).ok_or(Unsupported)? {
            return Ok(false);
        }
        // A native index equal to the count would read past the last cell.
        let entry = grid.cells.get(index).ok_or(Unsupported)?;
        Ok(cell_open(*entry, region, path_type))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_cells_check_region_and_the_path_specific_bit() {
        assert!(cell_open([0, 0], 0, 0x4100));
        assert!(cell_open([3, 255], 0, 0));
        assert!(!cell_open([0x7f, 0], 0, 0));
        assert!(!cell_open([0x82, 0], 2, 0));
        assert!(cell_open([0x82, 0], 0x82, 0));
        for (path, restriction) in [
            (0x4100, 4),
            (0x4200, 8),
            (0x4300, 16),
            (0xf00, 2),
            (0x4500, 2),
        ] {
            assert!(!cell_open([2, restriction], 2, path));
            assert!(cell_open([2, !restriction], 2, path));
        }
    }
}
