//! Copy borrowed surface changes before rebuilding a GPU mesh.

use std::ffi::c_void;

use anyhow::{ensure, Result};
use oh_scriptcore::lot_build::VisitBuildV1;
use oh_world::lot_build::{Opening, Snapshot};

pub(super) fn read(visit: VisitBuildV1, lot: u64, previous: u64) -> Result<Option<Snapshot>> {
    let mut snapshot = Snapshot::default();
    let revision = visit(
        lot,
        previous,
        Some(copy),
        std::ptr::addr_of_mut!(snapshot).cast(),
    );
    ensure!(revision != u64::MAX, "cannot read lot geometry revision");
    snapshot.revision = revision;
    Ok((revision != previous).then_some(snapshot))
}

extern "system" fn copy(
    ctx: *mut c_void,
    data: *const Opening,
    count: usize,
    cleared: u32,
    force: u32,
) {
    // SAFETY: read keeps its snapshot alive while the native visitor lends
    // this slice for the duration of this callback.
    let (snapshot, rows) = unsafe {
        (
            &mut *ctx.cast::<Snapshot>(),
            std::slice::from_raw_parts(data, count),
        )
    };
    snapshot.openings.extend_from_slice(rows);
    snapshot.cleared = cleared != 0;
    snapshot.force_door_check = force != 0;
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_scriptcore::lot_build::BuildSinkV1;

    #[test]
    fn one_copy_per_changed_revision() -> Result<()> {
        extern "system" fn visit(
            _lot: u64,
            prev: u64,
            sink: Option<BuildSinkV1>,
            ctx: *mut c_void,
        ) -> u64 {
            if prev != 3 {
                let wall = Opening {
                    owner: u64::MAX - 4,
                    kind: Opening::WALL,
                    level: -2,
                    ..Opening::default()
                };
                sink.unwrap()(ctx, &wall, 1, 0, 1);
            }
            3
        }
        let snapshot = read(visit, 44, 0)?.unwrap();
        assert!(snapshot.force_door_check && !snapshot.cleared);
        assert_eq!(snapshot.openings[0].level, -2);
        assert_eq!(snapshot.openings[0].owner, u64::MAX - 4);
        assert!(read(visit, 44, 3)?.is_none());
        Ok(())
    }
}
