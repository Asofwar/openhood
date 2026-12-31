//! Native script call tracing.

use std::io::{self, Write};
use std::path::{Component, Path};
use std::sync::{LazyLock, Mutex};
use std::thread;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::Value;

// Before every other module: they all print through its macro.
#[cfg(any(test, native_stubs))]
#[macro_use]
mod log_line;

pub mod clock_frame;
pub mod codegen;
pub mod debug_frame;
pub mod floor_marks;
pub mod lot_build;
pub mod lot_focus;
pub mod lot_terrain;
pub mod lot_thumbnail_frame;
pub mod lot_weather;
pub mod model_frame;
pub mod parallel;
pub mod particle_frame;
pub mod photo_frame;
pub mod recording_frame;
pub mod saved_camera;
pub mod scene_pick;
pub mod sim_frame;
pub mod thumbnail_frame;
pub mod ui_frame;
pub mod ui_image_frame;

#[cfg(any(native_stubs, test))]
mod random;

#[cfg(any(native_stubs, test))]
#[cfg_attr(not(native_stubs), allow(dead_code))]
mod recording;

#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod photo_capture;

#[cfg(native_stubs)]
mod scene_picture;
#[cfg(native_stubs)]
mod sculpture;

#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod profile;

// The exports are `no_mangle`; the stubs time every call through it.
#[cfg(any(native_stubs, test))]
#[allow(unsafe_code)]
mod native_profile;

/// Checks the syntax of a world selection before passing it to a resource resolver.
pub fn validate_world_selection(path: &Path) -> anyhow::Result<()> {
    let mut components = path.components();
    let basename = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    );
    anyhow::ensure!(
        (basename || path.is_absolute())
            && path.file_name().is_some()
            && !path.components().any(|part| part == Component::ParentDir)
            && path
                .as_os_str()
                .to_str()
                .is_some_and(|text| !text.contains('\0'))
            && path
                .extension()
                .map_or(true, |extension| extension.eq_ignore_ascii_case("world")),
        "expected a .world selection, got {}",
        path.display()
    );
    Ok(())
}

#[cfg(any(native_stubs, test))]
mod ambient_probes;
#[cfg(any(native_stubs, test))]
mod ambient_world;
#[cfg(any(native_stubs, test))]
mod automation;
#[cfg(native_stubs)]
mod blend_unit;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod boot_events;
#[cfg(native_stubs)]
mod cas_text_search;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod catalog_products;
#[cfg(native_stubs)]
use catalog_products::design_presets;
#[cfg(any(native_stubs, test))]
mod callback;
mod clip_ids;
#[cfg(any(native_stubs, test))]
mod clouds;
#[cfg(native_stubs)]
mod compound_blend;
#[cfg(any(native_stubs, test))]
mod crc64;
#[cfg(native_stubs)]
mod csv_reader;
#[cfg(native_stubs)]
mod design;
#[cfg(any(native_stubs, test))]
mod device_config;
#[cfg(any(native_stubs, test))]
mod display_levels;
#[cfg(any(native_stubs, test))]
mod download_content;
#[cfg(any(native_stubs, test))]
mod ea_text;
#[cfg(any(native_stubs, test))]
mod estimates;
#[cfg(native_stubs)]
mod facial_blend;
#[cfg(any(native_stubs, test))]
mod footprints;
#[cfg(native_stubs)]
mod game_locale;
#[cfg(native_stubs)]
mod game_settings;
#[cfg(native_stubs)]
mod game_strings;
#[cfg(any(native_stubs, test))]
#[allow(unsafe_code)]
mod game_time;
mod graphics_rules;
#[cfg(any(native_stubs, test))]
mod hair_color;
#[cfg(native_stubs)]
mod host_handles;
#[cfg(native_stubs)]
mod household_thumbnails;
#[cfg(native_stubs)]
mod key_search;
#[cfg(any(native_stubs, test))]
#[allow(unsafe_code)]
mod live_refusals;
#[cfg(any(native_stubs, test))]
mod lunar_cycle;
#[cfg(any(native_stubs, test))]
mod manager_key;
#[cfg(any(native_stubs, test))]
mod mood;
#[cfg(any(native_stubs, test))]
mod name_guid_lookup;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod native;
#[cfg(any(native_stubs, test))]
#[cfg_attr(not(native_stubs), allow(dead_code))]
mod object_audio;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod object_factory;
#[cfg(native_stubs)]
mod outfit_cache;
#[cfg(native_stubs)]
mod photo_resource;
#[cfg(any(native_stubs, test))]
mod pond_water;
#[cfg(any(native_stubs, test))]
mod rain_puddles;
#[cfg(any(native_stubs, test))]
mod resource_handle;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod resources;
#[cfg(any(native_stubs, test))]
mod road_network;
#[cfg(any(native_stubs, test))]
mod roof_volumes;
#[cfg(any(native_stubs, test))]
mod room_markers;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod route_event_bridge;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod route_lock_bridge;
#[cfg(any(native_stubs, test))]
mod routing_obstacles;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod runtime_stats;
#[cfg(native_stubs)]
mod save_changes;
#[cfg(native_stubs)]
mod save_handles;
#[cfg(native_stubs)]
mod save_metadata_update;
#[cfg(any(native_stubs, test))]
mod save_resource_scope;
mod save_slot;
#[cfg(native_stubs)]
mod tattoo;
#[cfg(any(native_stubs, test))]
mod weather;
pub use save_slot::{
    InstalledWorldPathV1, RequestedWorldV1, SavedLotSelection, INSTALLED_WORLD_PATH_V1,
    REQUESTED_WORLD_V1,
};
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod commands;
#[cfg(native_stubs)]
mod data_factory;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod database_cache;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod enum_values;
mod installed_image;
#[cfg(any(native_stubs, test))]
mod lot_walls;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod online;
#[cfg(any(native_stubs, test))]
mod roof_surface;
#[cfg(any(native_stubs, test))]
mod route_plan;
#[cfg(any(native_stubs, test))]
mod route_search;
#[cfg(any(native_stubs, test))]
mod save_stream;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod save_stream_bridge;
#[cfg(any(native_stubs, test))]
#[allow(unsafe_code)]
mod saved_event_queues;
#[cfg(any(native_stubs, test))]
#[allow(unsafe_code)]
mod saved_frames;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod saved_lot_detail;
#[cfg(any(native_stubs, test))]
mod saved_lot_groups;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod saved_menu_metadata;
#[cfg(native_stubs)]
mod saved_native_payloads;
#[cfg(any(native_stubs, test))]
mod saved_native_reader;
#[cfg(native_stubs)]
pub(crate) use saved_native_reader::writer as native_writer;
#[cfg(any(native_stubs, test))]
mod saved_routes;
#[cfg(any(native_stubs, test))]
mod saved_sacs;
#[cfg(any(native_stubs, test))]
mod saved_world_objects;
#[cfg(native_stubs)]
mod saved_world_routing;
#[cfg(any(native_stubs, test))]
mod scene_ray;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod script_events;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod script_files;
#[cfg(any(native_stubs, test))]
#[allow(unsafe_code)]
mod serializer;
#[cfg(native_stubs)]
mod sim_builder;
#[cfg(any(native_stubs, test))]
mod sim_models;
#[cfg(native_stubs)]
mod simulator_table;
#[cfg(any(native_stubs, test))]
mod sky_time;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod slots;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod social;
#[cfg(any(native_stubs, test))]
mod sound_arrays;
#[cfg(any(native_stubs, test))]
mod sound_callbacks;
#[cfg(any(native_stubs, test))]
mod sound_modifiers;
#[cfg(any(native_stubs, test))]
mod special_lot_placement;
#[cfg(native_stubs)]
mod stopwatch;
#[cfg(any(native_stubs, test))]
mod storefront;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod tasks;
#[cfg(native_stubs)]
pub use tasks::yielding as task_yields;
#[cfg(any(native_stubs, test))]
mod thumbnail_manager;
#[cfg(native_stubs)]
mod time_controller;
#[cfg(any(native_stubs, test))]
mod tracked;
mod travel_settings;
#[cfg(native_stubs)]
mod user_tools;
#[cfg(native_stubs)]
mod windows;
#[cfg(native_stubs)]
mod world_file_search;
// Platform-neutral, so its tests also run on CI hosts without generated stubs.
#[cfg(any(native_stubs, test))]
#[allow(unsafe_code)]
mod world_load;
#[cfg(any(native_stubs, test))]
mod world_name;
#[cfg(native_stubs)]
mod world_source;
#[cfg(native_stubs)]
pub(crate) use native::{
    ansi_argument, bstr_argument, record_native_call, wide_argument, wide_path,
};
#[cfg(native_stubs)]
pub use saved_native_reader::{pie_menu, saved_time_bone_rotation};

static TRACE_EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// A native call written as one JSONL record.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct TraceEvent {
    /// Nanoseconds since tracing was first initialized in this process.
    pub elapsed_ns: u64,
    /// The calling thread's Rust identifier.
    pub thread: String,
    /// The managed class that declared the import.
    pub class: String,
    /// The native entry point.
    pub function: String,
    /// Arguments in declaration order.
    pub arguments: Vec<Value>,
}

/// Optional exact filters. A call must match every set filter.
#[derive(Debug, Default)]
pub struct TraceFilter {
    pub class: Option<String>,
    pub function: Option<String>,
}

/// A synchronous, serialized writer for native call traces.
pub struct TraceWriter<W> {
    output: Mutex<W>,
    filter: TraceFilter,
}

impl<W: Write> TraceWriter<W> {
    /// Creates a trace writer and initializes the process-wide trace clock.
    pub fn new(output: W, filter: TraceFilter) -> Self {
        LazyLock::force(&TRACE_EPOCH);
        Self {
            output: Mutex::new(output),
            filter,
        }
    }

    /// Writes one complete JSON line. Returns whether the call passed the filters.
    pub fn append(&self, class: &str, function: &str, arguments: Vec<Value>) -> io::Result<bool> {
        self.append_lazy(class, function, || arguments)
    }

    fn append_lazy(
        &self,
        class: &str,
        function: &str,
        arguments: impl FnOnce() -> Vec<Value>,
    ) -> io::Result<bool> {
        if !self.matches(class, function) {
            return Ok(false);
        }
        let arguments = arguments();

        // Sample time under the write lock so the file and timestamps share an order.
        let mut output = self
            .output
            .lock()
            .map_err(|_| io::Error::other("script trace writer lock was poisoned"))?;
        let elapsed = TRACE_EPOCH.elapsed();
        let event = TraceEvent {
            elapsed_ns: u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX),
            thread: format!("{:?}", thread::current().id()),
            class: class.to_owned(),
            function: function.to_owned(),
            arguments,
        };
        let mut line = serde_json::to_vec(&event)?;
        line.push(b'\n');
        output.write_all(&line)?;
        Ok(true)
    }

    fn matches(&self, class: &str, function: &str) -> bool {
        self.filter
            .class
            .as_deref()
            .map_or(true, |name| name == class)
            && self
                .filter
                .function
                .as_deref()
                .map_or(true, |name| name == function)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn filters_both_fields_and_escapes_arguments_in_one_line() -> io::Result<()> {
        let mut output = Vec::new();
        let filter = TraceFilter {
            class: Some("World".to_owned()),
            function: Some("World_Load".to_owned()),
        };
        let arguments = vec![json!(12), json!("multi\nline"), json!("0x1234")];
        {
            let trace = TraceWriter::new(&mut output, filter);
            assert!(!trace.append("Objects", "World_Load", Vec::new())?);
            assert!(!trace.append("World", "World_Ready", Vec::new())?);
            assert!(!trace.append_lazy("Other", "World_Load", || panic!("filtered arguments"))?);
            assert!(trace.append("World", "World_Load", arguments.clone())?);
        }

        assert_eq!(output.iter().filter(|&&byte| byte == b'\n').count(), 1);
        let event: TraceEvent = serde_json::from_slice(&output)?;
        assert_eq!(event.class, "World");
        assert_eq!(event.function, "World_Load");
        assert_eq!(event.arguments, arguments);
        assert_eq!(event.thread, format!("{:?}", thread::current().id()));
        Ok(())
    }

    #[test]
    fn serializes_concurrent_calls_in_timestamp_order() -> io::Result<()> {
        let mut output = Vec::new();
        {
            let trace = TraceWriter::new(&mut output, TraceFilter::default());
            thread::scope(|scope| -> io::Result<()> {
                let first = scope.spawn(|| trace.append("First", "Probe", vec![json!(true)]));
                let second = scope.spawn(|| trace.append("Second", "Probe", vec![json!(false)]));
                assert!(first.join().unwrap()?);
                assert!(second.join().unwrap()?);
                Ok(())
            })?;
        }

        let events = output
            .split_inclusive(|&byte| byte == b'\n')
            .map(serde_json::from_slice::<TraceEvent>)
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(events.len(), 2);
        assert!(events[0].elapsed_ns <= events[1].elapsed_ns);
        assert_ne!(events[0].thread, events[1].thread);
        assert_ne!(events[0].class, events[1].class);
        Ok(())
    }

    #[test]
    fn propagates_output_errors() {
        let output: &mut [u8] = &mut [];
        let trace = TraceWriter::new(output, TraceFilter::default());
        let error = trace.append("World", "Probe", Vec::new()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WriteZero);
    }
}
