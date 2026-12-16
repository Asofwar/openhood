use std::{collections::BTreeMap, ffi::c_void};

use anyhow::{ensure, Result};
use oh_scriptcore::clock_frame::{ClockTrackV1, VisitClockFrameV1};
use oh_scriptcore::clock_frame::{PositionV1, VisitPositionFrameV1};
use oh_ui::lot_data::viewer::ClockPose;

/// Copy the DLL-owned snapshot before any GPU work or subsequent world unload.
pub(super) fn read(visit: VisitClockFrameV1, lot: u64, seconds: f32) -> Result<Vec<ClockPose>> {
    let mut tracks = Vec::<ClockTrackV1>::new();
    let count = visit(
        lot,
        seconds,
        Some(collect),
        (&mut tracks as *mut Vec<_>).cast(),
    );
    ensure!(
        usize::try_from(count).ok() == Some(tracks.len()),
        "saved clock frame unavailable or incomplete"
    );
    let mut poses = BTreeMap::new();
    for track in tracks {
        let rig = oh_dbpf::Tgi {
            type_id: oh_formats::types::RIG,
            group: track.rig_group,
            instance: track.rig_instance,
        };
        let pose = poses.entry(track.guid).or_insert_with(|| ClockPose {
            guid: track.guid,
            rig,
            rotations: Vec::new(),
            translations: Vec::new(),
        });
        ensure!(pose.rig == rig, "clock object has multiple active rigs");
        pose.rotations.push((track.bone, track.rotation));
    }
    Ok(poses.into_values().collect())
}

pub(super) fn positions(
    visit: VisitPositionFrameV1,
    lot: u64,
    poses: &mut Vec<ClockPose>,
) -> Result<()> {
    extern "system" fn collect_position(context: *mut c_void, track: *const PositionV1) {
        // SAFETY: The synchronous visitor lends the record, and context
        // points to the result vector until the visitor returns.
        unsafe { (*context.cast::<Vec<PositionV1>>()).push(*track) };
    }
    let mut changes = Vec::<PositionV1>::new();
    let count = visit(
        lot,
        Some(collect_position),
        (&mut changes as *mut Vec<_>).cast(),
    );
    ensure!(
        usize::try_from(count).ok() == Some(changes.len()),
        "position frame incomplete"
    );
    for change in changes {
        let rig = oh_dbpf::Tgi {
            type_id: oh_formats::types::RIG,
            group: change.rig_group,
            instance: change.rig_instance,
        };
        let guid = change.guid;
        let index = match poses.binary_search_by_key(&guid, |p| p.guid) {
            Ok(index) => index,
            Err(index) => {
                poses.insert(
                    index,
                    ClockPose {
                        guid,
                        rig,
                        rotations: vec![],
                        translations: vec![],
                    },
                );
                index
            }
        };
        ensure!(
            poses[index].rig == rig,
            "object controllers disagree on the active rig"
        );
        poses[index]
            .translations
            .push((change.bone, change.translation));
    }
    Ok(())
}

extern "system" fn collect(context: *mut c_void, track: *const ClockTrackV1) {
    // SAFETY: read supplies this vector and the DLL borrows a valid track for
    // this synchronous callback. Neither pointer escapes the call.
    unsafe { (*context.cast::<Vec<ClockTrackV1>>()).push(*track) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_scriptcore::clock_frame::ClockSinkV1;

    #[test]
    fn snapshot_preserves_full_guids_and_independent_bone_channels() -> Result<()> {
        extern "system" fn visit(
            lot: u64,
            time: f32,
            sink: Option<ClockSinkV1>,
            ctx: *mut c_void,
        ) -> i32 {
            if lot != 9 || time != 900. {
                return -1;
            }
            let sink = sink.unwrap();
            for (guid, bone) in [
                (0x0000_0001_0000_0007, 12),
                (0x0000_0002_0000_0007, 5),
                (0x0000_0001_0000_0007, 21),
            ] {
                sink(
                    ctx,
                    &ClockTrackV1 {
                        guid,
                        rig_instance: 123,
                        rig_group: 5,
                        bone,
                        rotation: [0., 0., 0., 1.],
                    },
                );
            }
            3
        }
        let poses = read(visit, 9, 900.)?;
        assert_eq!(poses.len(), 2);
        assert_eq!(poses[0].guid, 0x0000_0001_0000_0007);
        assert_eq!(poses[0].rig.instance, 123);
        assert_eq!(
            poses[0].rotations.iter().map(|v| v.0).collect::<Vec<_>>(),
            [12, 21]
        );
        assert_eq!(poses[1].guid, 0x0000_0002_0000_0007);
        assert_eq!(poses[1].rotations[0].0, 5);
        assert!(read(visit, 9, 0.).is_err());
        Ok(())
    }
}
