//! Transfer a complete frame into renderer-owned memory before releasing
//! the host callback. Empty vectors replace any previous effects.
use std::ffi::c_void;

use anyhow::{ensure, Result};
use oh_scriptcore::lot_weather::{VisitLotWeatherV1, WeatherFrameV1};
use oh_world::lot_weather::Snapshot;

pub(super) fn read(visit: VisitLotWeatherV1, lot: u64) -> Result<Snapshot> {
    let mut frame = Snapshot::default();
    let status = visit(lot, Some(collect), (&mut frame as *mut Snapshot).cast());
    ensure!(status == 0, "cannot read weather for lot {lot:#x}");
    Ok(frame)
}

extern "system" fn collect(context: *mut c_void, input: *const WeatherFrameV1) {
    // SAFETY: the synchronous host supplies slice pointers from live vectors
    // (including empty ones). The context borrows the output from read.
    unsafe {
        let out = &mut *context.cast::<Snapshot>();
        let frame = &*input;
        out.environment = frame.environment;
        out.rooms = std::slice::from_raw_parts(frame.rooms, frame.room_count).to_vec();
        out.grid = std::slice::from_raw_parts(frame.grid, frame.grid_count).to_vec();
        out.areas = std::slice::from_raw_parts(frame.areas, frame.area_count).to_vec();
        out.cover = std::slice::from_raw_parts(frame.cover, frame.cover_count).to_vec();
        out.models = std::slice::from_raw_parts(frame.models, frame.model_count).to_vec();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_scriptcore::lot_weather::WeatherSinkV1;
    use oh_world::lot_weather::{Cover, GridCell, Model};

    #[test]
    fn takes_ownership_of_sparse_live_data() -> Result<()> {
        extern "system" fn visit(lot: u64, sink: Option<WeatherSinkV1>, ctx: *mut c_void) -> i32 {
            if lot != 1 << 52 {
                return -1;
            }
            let covered = Cover {
                cell: [63, 0],
                leaves: 131,
                ..Default::default()
            };
            let model = Model {
                guid: lot,
                highlight: 1,
                exclude_snow: 0,
            };
            let grid = GridCell {
                cell: [1, 2],
                sectors: 5,
                ..Default::default()
            };
            let frame = WeatherFrameV1 {
                environment: Default::default(),
                rooms: [].as_ptr(),
                room_count: 0,
                grid: &grid,
                grid_count: 1,
                areas: [].as_ptr(),
                area_count: 0,
                cover: &covered,
                cover_count: 1,
                models: &model,
                model_count: 1,
            };
            sink.unwrap()(ctx, &frame);
            0
        }
        let frame = read(visit, 1 << 52)?;
        assert_eq!(frame.models[0].guid, 1 << 52);
        assert_eq!(frame.cover[0].leaves, 131);
        assert_eq!(frame.grid[0].sectors, 5);
        assert!(frame.areas.is_empty());
        assert!(read(visit, 0).is_err());
        Ok(())
    }
}
