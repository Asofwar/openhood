//! Copy the ScriptCore tile snapshot before preparing any GPU resources.
use std::ffi::c_void;

use anyhow::{ensure, Result};
use oh_scriptcore::floor_marks::{BurntTileV1, VisitFloorMarksV1};
use oh_ui::lot_data::viewer::FloorTile;

pub(super) fn read(visit: VisitFloorMarksV1, lot: u64) -> Result<Vec<FloorTile>> {
    let mut marks = Vec::<FloorTile>::new();
    let status = visit(lot, Some(collect), (&mut marks as *mut Vec<_>).cast());
    ensure!(status == 0, "cannot read the lot's floor marks");
    Ok(marks)
}

extern "system" fn collect(context: *mut c_void, tiles: *const BurntTileV1, count: usize) {
    // SAFETY: the synchronous visitor borrows the vector from read and an
    // initialized slice from the active DLL. Neither reference escapes.
    let (out, tiles) = unsafe {
        (
            &mut *context.cast::<Vec<FloorTile>>(),
            std::slice::from_raw_parts(tiles, count),
        )
    };
    out.extend(tiles.iter().map(|tile| FloorTile {
        cell: [tile.x, tile.z],
        level: i32::from(tile.level),
        strength: tile.strength,
        raised: tile.raised,
        diagonal_wall: tile.diagonal_wall != 0,
        heights: tile.heights,
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_scriptcore::floor_marks::FloorMarksSinkV1;

    #[test]
    fn floor_marks_own_the_copy_and_keep_signed_levels() -> Result<()> {
        extern "system" fn visit(
            lot: u64,
            sink: Option<FloorMarksSinkV1>,
            ctx: *mut c_void,
        ) -> i32 {
            if lot != 1 << 47 {
                return -1;
            }
            let tile = BurntTileV1 {
                x: 13,
                z: 7,
                level: -2,
                strength: 127,
                raised: 3,
                diagonal_wall: 0,
                reserved: [0; 2],
                heights: [0., 1., 2., 3.],
            };
            sink.unwrap()(ctx, &tile, 1);
            0
        }
        let marks = read(visit, 1 << 47)?;
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].level, -2);
        assert_eq!(marks[0].cell, [13, 7]);
        assert_eq!(marks[0].heights[3], 3.);
        assert_eq!(marks[0].strength, 127);
        assert!(read(visit, 0).is_err());
        Ok(())
    }
}
