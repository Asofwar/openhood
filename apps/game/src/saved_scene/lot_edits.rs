//! Copy the changed streams once per scene revision, never per draw.
use anyhow::{ensure, Result};
use oh_dbpf::Tgi;
use oh_scriptcore::lot_terrain::VisitLotEditsV1;
use oh_ui::lot_data::viewer::LotEdits;
use std::ffi::c_void;

struct Copy {
    lot: u64,
    edits: LotEdits,
}

unsafe extern "system" fn append(
    context: *mut c_void,
    type_id: u32,
    group: u32,
    ptr: *const u8,
    length: usize,
) -> i32 {
    if context.is_null() || length > isize::MAX as usize {
        return 0;
    }
    // SAFETY: the synchronous visitor receives our stack-local context.
    let out = unsafe { &mut *context.cast::<Copy>() };
    let bytes = if ptr.is_null() {
        if length != 0 {
            return 0;
        }
        None
    } else {
        let mut bytes = Vec::new();
        if bytes.try_reserve_exact(length).is_err() {
            return 0;
        }
        // SAFETY: the visitor lends length readable bytes until we return.
        bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr, length) });
        Some(bytes)
    };
    if out.edits.try_reserve(1).is_err() {
        return 0;
    }
    out.edits.push((
        Tgi {
            instance: out.lot,
            type_id,
            group,
        },
        bytes,
    ));
    1
}

pub(super) fn read(visit: VisitLotEditsV1, lot: u64) -> Result<LotEdits> {
    let mut state = Copy {
        lot,
        edits: Vec::new(),
    };
    // SAFETY: the export runs our callback synchronously with this live context.
    let complete = unsafe { visit(lot, std::ptr::from_mut(&mut state).cast(), Some(append)) };
    ensure!(complete == 1, "incomplete live lot resource snapshot");
    Ok(state.edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_scriptcore::lot_terrain::LotEditV1;

    unsafe extern "system" fn visit(_: u64, context: *mut c_void, f: Option<LotEditV1>) -> i32 {
        let Some(f) = f else {
            return 0;
        };
        let values = [5, 6];
        // SAFETY: same contract as the DLL, with borrowed test data.
        unsafe {
            f(context, 1, 5, std::ptr::null(), 0)
                & f(context, 2, 5, values.as_ptr(), 0)
                & f(context, 3, 5, values.as_ptr(), values.len())
        }
    }

    #[test]
    fn borrowed_empty_and_removed_streams_are_distinct() {
        let rows = read(visit, 41).unwrap();
        assert_eq!(rows[0].1, None);
        assert_eq!(rows[1].1, Some(Vec::new()));
        assert_eq!(rows[2].1, Some(vec![5, 6]));
        assert_eq!(
            rows[2].0,
            Tgi {
                instance: 41,
                type_id: 3,
                group: 5
            }
        );
    }
}
