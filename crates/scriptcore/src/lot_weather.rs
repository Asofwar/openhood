//! A transient weather snapshot visits the scene after releasing the save
//! lock. No Rust-owned allocation crosses the shared-library boundary.
use oh_world::lot_weather::{AreaFog, Cover, Environment, GridCell, Model, Room};
use std::ffi::c_void;

/// Pointers are valid for exactly one synchronous sink invocation.
#[repr(C)]
pub struct WeatherFrameV1 {
    pub environment: Environment,
    pub rooms: *const Room,
    pub room_count: usize,
    pub grid: *const GridCell,
    pub grid_count: usize,
    pub areas: *const AreaFog,
    pub area_count: usize,
    pub cover: *const Cover,
    pub cover_count: usize,
    pub models: *const Model,
    pub model_count: usize,
}

/// Receive one complete copy, including empty collections after a clear.
pub type WeatherSinkV1 = extern "system" fn(*mut c_void, *const WeatherFrameV1);
/// Return zero on success. Unknown lots have the neutral environment.
pub type VisitLotWeatherV1 = extern "system" fn(u64, Option<WeatherSinkV1>, *mut c_void) -> i32;
pub const VISIT_LOT_WEATHER_V1: &[u8] = b"oh_saved_visit_lot_weather_v1\0";

/// Copies data before calling the application's sink, which may reenter.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_lot_weather_v1(
    lot: u64,
    sink: Option<WeatherSinkV1>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    let Ok(snapshot) = crate::saved_native_reader::world_weather::snapshot(lot) else {
        return -1;
    };
    let frame = WeatherFrameV1 {
        environment: snapshot.environment,
        rooms: snapshot.rooms.as_ptr(),
        room_count: snapshot.rooms.len(),
        grid: snapshot.grid.as_ptr(),
        grid_count: snapshot.grid.len(),
        areas: snapshot.areas.as_ptr(),
        area_count: snapshot.areas.len(),
        cover: snapshot.cover.as_ptr(),
        cover_count: snapshot.cover.len(),
        models: snapshot.models.as_ptr(),
        model_count: snapshot.models.len(),
    };
    sink(context, &frame);
    0
}
