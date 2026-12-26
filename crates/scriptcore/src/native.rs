use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::ffi::OsStringExt;
use std::sync::{OnceLock, RwLock};

use serde_json::Value;

use crate::{TraceFilter, TraceWriter};

pub(crate) mod cas;
pub(crate) mod delegate;
pub(crate) mod safearray;
pub(crate) mod variant;

static TRACE: OnceLock<Option<TraceWriter<File>>> = OnceLock::new();
static TRACE_ERROR: OnceLock<()> = OnceLock::new();
const MAX_TRACE_STRING: usize = 4096;

/// Current service state, supplied by the application without account data.
#[derive(Default)]
#[repr(C)]
pub struct ServiceStatus {
    social_state: u32,
    session_usable: u32,
    recorder_state: u32,
}

type StatusReader = extern "system" fn() -> ServiceStatus;

pub(super) struct Services(RwLock<Option<StatusReader>>);
pub(super) static SERVICES: Services = Services(RwLock::new(None));

/// Installs the host's live status reader. Unregister waits for in-flight
/// reads. The offline host has neither a session nor an active recorder.
#[no_mangle]
pub extern "system" fn oh_set_ui_service_status_v1(reader: Option<StatusReader>) -> i32 {
    let Ok(mut current) = SERVICES.0.write() else {
        return 0;
    };
    if current.is_some() && reader.is_some() {
        return 0;
    }
    *current = reader;
    1
}

impl Services {
    fn status(&self) -> ServiceStatus {
        self.0
            .read()
            .ok()
            .and_then(|reader| reader.map(|read| read()))
            .unwrap_or_default()
    }

    pub(super) fn social_state(&self) -> u32 {
        self.status().social_state
    }

    pub(super) fn is_logged_in(&self) -> i8 {
        let status = self.status();
        i8::from(status.social_state == 8 && status.session_usable != 0)
    }

    pub(super) fn recording_status(&self) -> u32 {
        if let Some(status) = crate::recording::status() {
            return status;
        }
        match self.status().recorder_state {
            state @ 1..=4 => state,
            _ => 0,
        }
    }
}

pub(super) fn record_native_call(
    class: &str,
    function: &str,
    arguments: impl FnOnce() -> Vec<Value>,
) {
    let mut arguments = Some(arguments);
    #[cfg(any(native_stubs, test))]
    let mut scouted = None;
    #[cfg(any(native_stubs, test))]
    if crate::saved_native_reader::scout::listening() {
        if let Some(read) = arguments.take() {
            let values = read();
            crate::saved_native_reader::scout::note_call(function, &values);
            scouted = Some(values);
        }
    }
    let arguments = move || match arguments {
        Some(read) => read(),
        #[cfg(any(native_stubs, test))]
        None => scouted.unwrap_or_default(),
        #[cfg(not(any(native_stubs, test)))]
        None => Vec::new(),
    };
    let output = TRACE.get_or_init(|| {
        let path = std::env::var_os("OPENHOOD_NATIVE_TRACE")?;
        match OpenOptions::new().append(true).create(true).open(path) {
            Ok(file) => Some(TraceWriter::new(
                file,
                TraceFilter {
                    class: std::env::var("OPENHOOD_NATIVE_TRACE_CLASS").ok(),
                    function: std::env::var("OPENHOOD_NATIVE_TRACE_FUNCTION").ok(),
                },
            )),
            Err(error) => {
                report_error(error);
                None
            }
        }
    });
    if let Some(writer) = output {
        if let Err(error) = writer.append_lazy(class, function, arguments) {
            report_error(error);
        }
    }
}

pub(crate) fn tracing(class: &str, function: &str) -> bool {
    TRACE
        .get()
        .and_then(Option::as_ref)
        .is_some_and(|writer| writer.matches(class, function))
}

pub(super) fn vector3_argument(bytes: [u8; 12]) -> Value {
    serde_json::json!(read_vector3(bytes))
}

pub(super) fn lot_location_argument(bytes: [u8; 12]) -> Value {
    let [a, b, c, d, e, f, g, h, level, _, lo, hi] = bytes;
    serde_json::json!({
        "x": i32::from_le_bytes([a, b, c, d]),
        "z": i32::from_le_bytes([e, f, g, h]),
        "level": level as i8,
        "room": i16::from_le_bytes([lo, hi]),
    })
}

pub(super) fn read_vector3(bytes: [u8; 12]) -> [f32; 3] {
    std::array::from_fn(|axis| {
        let start = axis * 4;
        f32::from_le_bytes(
            bytes[start..start + 4]
                .try_into()
                .expect("vector component"),
        )
    })
}

/// # Safety
/// A non-null pointer refers to a managed PathData passed by reference.
/// The alignment holes before the object ID and after the vector may be uninitialized.
pub(super) unsafe fn set_route_path_data(handle: u32, data: *mut core::ffi::c_void) {
    if data.is_null() {
        return;
    }
    let words = data.cast::<u32>();
    // SAFETY: read the fields individually so neither padding word is touched.
    let (hash, owner, point) = unsafe {
        (
            words.read_unaligned(),
            words.add(2).cast::<[u32; 2]>().read_unaligned(),
            words.add(4).cast::<[f32; 3]>().read_unaligned(),
        )
    };
    crate::saved_native_reader::set_path_data(handle, hash, owner, point);
}

pub(super) fn write_vector3(components: [f32; 3]) -> [u8; 12] {
    let mut bytes = [0; 12];
    for (target, component) in bytes.chunks_exact_mut(4).zip(components) {
        target.copy_from_slice(&component.to_le_bytes());
    }
    bytes
}

fn report_error(error: io::Error) {
    TRACE_ERROR.get_or_init(|| {
        let _ = writeln!(
            io::stderr(),
            "native trace could not write an event: {error}"
        );
    });
}

/// Captures a NUL-terminated narrow string supplied by Mono's marshaler.
///
/// The pointer must remain valid through the terminator or the capture limit.
pub(super) unsafe fn ansi_argument(pointer: *const u8) -> Value {
    let Some(data) = (unsafe { read_string(pointer, MAX_TRACE_STRING) }) else {
        return Value::Null;
    };
    Value::String(String::from_utf8_lossy(&data).into_owned())
}

/// Captures a NUL-terminated UTF-16 string supplied by Mono's marshaler.
///
/// The pointer must remain valid through the terminator or the capture limit.
pub(super) unsafe fn wide_argument(pointer: *const u16) -> Value {
    let Some(data) = (unsafe { read_string(pointer, MAX_TRACE_STRING) }) else {
        return Value::Null;
    };
    Value::String(String::from_utf16_lossy(&data))
}

#[link(name = "oleaut32")]
extern "system" {
    fn SysStringLen(value: *const u16) -> u32;
}

/// Captures a length-prefixed UTF-16 BSTR, including embedded NULs.
///
/// A nonnull pointer must be a live BSTR supplied by Mono's marshaler.
pub(super) unsafe fn bstr_argument(pointer: *const u16) -> Value {
    if pointer.is_null() {
        return Value::Null;
    }
    let length = (unsafe { SysStringLen(pointer) } as usize).min(MAX_TRACE_STRING);
    let units = unsafe { std::slice::from_raw_parts(pointer, length) };
    Value::String(String::from_utf16_lossy(units))
}

/// Reads the Windows path passed by Mono independently of the trace limit.
///
/// The pointer must remain valid through its terminator or the Windows path limit.
pub(super) unsafe fn wide_path(pointer: *const u16) -> Option<OsString> {
    let units = unsafe { read_string(pointer, 32_767) }?;
    (units.len() < 32_767).then(|| OsString::from_wide(&units))
}

/// `LocalizedStringService_GetLocalizedStringByString`; a null name hashes
/// as an empty one.
///
/// A non-null pointer must reference a NUL-terminated UTF-16 string owned by Mono.
#[cfg(native_stubs)]
pub(super) unsafe fn localized_string_by_name(pointer: *const u16) -> *mut std::ffi::c_void {
    let name = unsafe { read_string(pointer, usize::MAX) }.unwrap_or_default();
    crate::game_locale::localized_string_by_name(&name)
}

/// `UIManager_SetStringPropertyImpl` leaves the property unchanged for a null string.
///
/// A non-null pointer must reference a NUL-terminated UTF-16 string owned by Mono.
pub(super) unsafe fn set_window_string(handle: u32, property: u32, pointer: *const u16) {
    let Some(units) = (unsafe { read_string(pointer, usize::MAX) }) else {
        return;
    };
    if !crate::windows::set_string_property(handle, property, String::from_utf16_lossy(&units)) {
        crate::saved_native_reader::record_initialization_stub("UIManager_SetStringPropertyImpl");
    }
}

/// `UIManager_ComboBoxGenericImpl` passes optional text to the selected combo box operation.
///
/// A non-null pointer must reference a NUL-terminated UTF-16 string owned by Mono.
pub(super) unsafe fn combo_box_generic(
    handle: u32,
    operation: u32,
    index: i32,
    text: *const u16,
) -> i32 {
    let text =
        unsafe { read_string(text, usize::MAX) }.map(|units| String::from_utf16_lossy(&units));
    crate::windows::combo::generic(handle, operation, index, text)
}

/// `UIManager_AddTriggerHookImpl` registers a named trigger for the window and mode.
///
/// A non-null pointer must reference a NUL-terminated UTF-16 string owned by Mono.
pub(super) unsafe fn add_trigger_hook(
    handle: u32,
    name: *const u16,
    mode: i32,
    priority: i32,
    modal: i32,
) -> u32 {
    let name =
        unsafe { read_string(name, usize::MAX) }.map(|units| String::from_utf16_lossy(&units));
    name.and_then(|name| {
        crate::windows::add_trigger_hook(handle, &name, mode, priority, modal != 0)
    })
    .unwrap_or_else(|| {
        crate::saved_native_reader::record_initialization_stub("UIManager_AddTriggerHookImpl");
        0
    })
}

/// Records the two event names passed to native car locomotion.
///
/// Non-null pointers must reference NUL-terminated UTF-16 strings owned by Mono.
pub(super) unsafe fn set_route_sound_spec(guid: u64, start: *const u16, stop: *const u16) {
    use oh_world::native_objects::vehicle::{RouteSoundSpec, VehicleRouteUpdate};

    let start_loop = unsafe { read_string(start, usize::MAX) }.unwrap_or_default();
    let stop = unsafe { read_string(stop, usize::MAX) }.unwrap_or_default();
    crate::saved_native_reader::update_vehicle_route(
        guid,
        VehicleRouteUpdate::Sound(RouteSoundSpec { start_loop, stop }),
    );
}

pub(crate) unsafe fn start_object_sound(
    owner: u64,
    name: *const u16,
    flags: u32,
    entry: &'static str,
) -> u32 {
    // The native descriptor has 64 bytes including its terminator.
    let units = unsafe { read_string(name, 63) }.unwrap_or_default();
    let name = String::from_utf16_lossy(&units);
    crate::saved_native_reader::start_object_sound(owner, &name, flags, entry)
}

/// Reads the count-prefixed buffer OpenHood's compat layer builds from a
/// managed `float[]`. Null stays `Some(None)`; a negative count is `None`.
pub(crate) unsafe fn float_array(buffer: *const core::ffi::c_void) -> Option<Option<Vec<f32>>> {
    unsafe { counted_array(buffer) }
}

/// Reads room identifiers from the signed integer array passed by RouteRoomMarshaler.
pub(crate) unsafe fn route_rooms(buffer: *const core::ffi::c_void) -> Option<Option<Vec<i32>>> {
    unsafe { counted_array(buffer) }
}

/// The color import consumes the first four words of the counted array.
/// A shorter or missing array cannot be applied to a design.
///
/// # Safety
/// The marshaler owns the signed count and that many following u32s for this call.
pub(crate) unsafe fn color_words(buffer: *const core::ffi::c_void) -> Option<[u32; 4]> {
    if buffer.is_null() || unsafe { buffer.cast::<i32>().read_unaligned() } < 4 {
        return None;
    }
    Some(unsafe {
        buffer
            .cast::<u8>()
            .add(4)
            .cast::<[u32; 4]>()
            .read_unaligned()
    })
}

/// A color preset exposes four named channels. The managed caller may
/// supply a prefix of those channels but there is no fifth property.
pub(crate) unsafe fn tattoo_colors(buffer: *const core::ffi::c_void) -> Option<Vec<u32>> {
    if buffer.is_null() || !(1..=4).contains(&unsafe { buffer.cast::<i32>().read_unaligned() }) {
        return None;
    }
    unsafe { counted_array(buffer) }.flatten()
}

/// A missing hash list, like an invalid count, cannot define a slot goal.
pub(crate) unsafe fn route_slot_hashes(buffer: *const core::ffi::c_void) -> Option<Vec<u32>> {
    unsafe { counted_array(buffer) }.flatten()
}

/// Reads a counted list of object GUIDs for a routing exclusion or photo.
///
/// # Safety
/// A non-null pointer must reference a count followed by that many packed u64s.
pub(crate) unsafe fn object_ids(buffer: *const core::ffi::c_void) -> Option<Option<Vec<u64>>> {
    unsafe { counted_array(buffer) }
}

pub(crate) mod route_arrays;

/// The spec count comes from whole groups of four words. Extra GUIDs and
/// an incomplete tail do not produce new actors. Reject a short GUID array
/// before mutating a route instead of indexing past the managed allocation.
///
/// # Safety
/// Each non-null input must contain a signed count and its packed elements.
pub(crate) unsafe fn route_members(
    packed: *const core::ffi::c_void,
    guids: *const core::ffi::c_void,
) -> Option<Vec<oh_world::native_objects::vehicle::RouteMember>> {
    let words = unsafe { counted_array::<u32>(packed) }?.unwrap_or_default();
    let ids = unsafe { object_ids(guids) }?.unwrap_or_default();
    route_arrays::companions(&words, &ids)
}

/// The matching managed marshaler allocates one i32 count followed by that many T values.
unsafe fn counted_array<T: Copy>(buffer: *const core::ffi::c_void) -> Option<Option<Vec<T>>> {
    if buffer.is_null() {
        return Some(None);
    }
    let count = usize::try_from(unsafe { buffer.cast::<i32>().read_unaligned() }).ok()?;
    let data = unsafe { buffer.cast::<u8>().add(4).cast::<T>() };
    Some(Some(
        (0..count)
            .map(|i| unsafe { data.add(i).read_unaligned() })
            .collect(),
    ))
}

/// Reads `count` XYZ vertices of a routing contour passed as `float[]` by reference.
///
/// Mono passes the reference as the address of a pointer to the array data.
pub(crate) unsafe fn contour_vertices(
    array: *const core::ffi::c_void,
    count: i32,
) -> Option<Vec<[f32; 3]>> {
    let count = usize::try_from(count).ok()?;
    let data = if array.is_null() {
        std::ptr::null()
    } else {
        unsafe { array.cast::<*const f32>().read_unaligned() }
    };
    if data.is_null() {
        return (count == 0).then(Vec::new);
    }
    Some(
        (0..count)
            .map(|i| std::array::from_fn(|axis| unsafe { data.add(i * 3 + axis).read_unaligned() }))
            .collect(),
    )
}

/// `Audio_StartSoundImpl`: a sound with no owner or position, played as a
/// 2D voice. The name is read like the positioned start's.
#[cfg(native_stubs)]
pub(crate) unsafe fn start_sound(name: *const u16) -> u32 {
    let units = unsafe { read_string(name, 127) }.unwrap_or_default();
    let name = String::from_utf16_lossy(&units);
    crate::saved_native_reader::start_sound(&name)
}

/// `Audio_CreateSoundImpl`: the name is read like [`start_sound`]'s.
#[cfg(native_stubs)]
pub(crate) unsafe fn create_sound(name: *const u16) -> u32 {
    let units = unsafe { read_string(name, 127) }.unwrap_or_default();
    let name = String::from_utf16_lossy(&units);
    crate::saved_native_reader::create_sound(&name)
}

pub(crate) unsafe fn start_sound_at_position(name: *const u16, position: [f32; 3]) -> u32 {
    // The sound name shares a 128-byte descriptor with its terminator.
    let units = unsafe { read_string(name, 127) }.unwrap_or_default();
    let name = String::from_utf16_lossy(&units);
    crate::saved_native_reader::start_sound_at_position(&name, position)
}

/// FNV-1 over UTF-16 units in the CRT's C locale, folded to 24 bits.
/// A non-null pointer must reference a terminated buffer owned by Mono.
pub(crate) unsafe fn model_name_hash(pointer: *const u16) -> u32 {
    let Some(units) = (unsafe { read_string(pointer, usize::MAX) }) else {
        return 0;
    };
    model_hash(units)
}

pub(crate) use model_hash as group_name_hash;

pub(crate) fn model_hash(units: impl IntoIterator<Item = u16>) -> u32 {
    let hash = units.into_iter().fold(0x811c9dc5u32, |h, unit| {
        let lower = u8::try_from(unit).map_or(unit, |byte| u16::from(byte.to_ascii_lowercase()));
        h.wrapping_mul(0x01000193) ^ u32::from(lower)
    });
    (hash & 0x00ff_ffff) ^ (hash >> 24)
}

/// Hash the supported ASCII subset of the game's lowercased UTF-16 names.
/// Null has a separate native meaning (clear material or skip geometry).
pub(crate) unsafe fn appearance_name(pointer: *const u16) -> Option<u32> {
    let Some(units) = (unsafe { read_string(pointer, usize::MAX) }) else {
        return Some(0);
    };
    units.into_iter().try_fold(0x811c9dc5u32, |h, unit| {
        let byte = u8::try_from(unit).ok().filter(u8::is_ascii)?;
        Some(h.wrapping_mul(0x01000193) ^ u32::from(byte.to_ascii_lowercase()))
    })
}

pub(crate) unsafe fn effect_name(pointer: *const u16) -> Option<String> {
    let units = unsafe { read_string(pointer, 255) }?;
    // Reserve space for the terminator in the 256-byte UTF-8 effect descriptor.
    let mut value = String::from_utf16_lossy(&units);
    let mut end = value.len().min(255);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value.truncate(end);
    Some(value)
}

/// Copies a nullable Mono string without its terminating zero.
///
/// A non-null pointer must be readable through the first zero or `limit` units.
pub(super) unsafe fn read_string<T: Default + Copy + PartialEq>(
    pointer: *const T,
    limit: usize,
) -> Option<Vec<T>> {
    if pointer.is_null() {
        return None;
    }
    let mut data = Vec::new();
    for offset in 0..limit {
        let value = unsafe { pointer.add(offset).read() };
        if value == T::default() {
            break;
        }
        data.push(value);
    }
    Some(data)
}

/// Reports unavailable servers through the managed login boundary.
///
/// A non-null output must point to the writable LPWStr slot supplied by Mono.
pub(super) unsafe fn offline_login(error_message: *mut core::ffi::c_void) -> u32 {
    if !error_message.is_null() {
        unsafe {
            error_message
                .cast::<*mut u16>()
                .write(core::ptr::null_mut())
        };
    }
    5 // ScriptCore.OnlineFeatures.Login sets serversDown for this result.
}

/// Copies a nullable, NUL-terminated Mono UTF-16 buffer into the steering label.
///
/// A non-null pointer must be readable through its terminator.
pub(super) unsafe fn set_steering_debug_identifier(guid: u64, pointer: *const u16) {
    let units = unsafe { read_string(pointer, usize::MAX) }.unwrap_or_default();
    crate::saved_native_reader::set_steering_debug_identifier(guid, steering_label(&units));
}

fn steering_label(units: &[u16]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(units.len());
    for &unit in units {
        if let Some(character) = char::from_u32(u32::from(unit)) {
            bytes.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
        } else {
            // The original narrow encoding treats surrogate units independently.
            bytes.extend([
                0xe0 | (unit >> 12) as u8,
                0x80 | ((unit >> 6) & 0x3f) as u8,
                0x80 | (unit & 0x3f) as u8,
            ]);
        }
    }
    bytes
}

/// A successful lookup supplies two 12-byte managed vectors and a signed
/// node index. Non-null pointers must be writable for the respective type.
pub(super) unsafe fn write_route_sample(
    route: u32,
    distance: f32,
    point: *mut core::ffi::c_void,
    tangent: *mut core::ffi::c_void,
    index: *mut core::ffi::c_void,
    whole: bool,
) {
    let Some(pose) = crate::saved_native_reader::route_sample(route, distance, whole) else {
        return;
    };
    for (output, vector) in [(point, pose.position), (tangent, pose.direction)] {
        if !output.is_null() {
            unsafe { output.cast::<[f32; 3]>().write_unaligned(vector) };
        }
    }
    if !index.is_null() {
        unsafe { index.cast::<i32>().write_unaligned(pose.index as i32) };
    }
}

/// Writes a world point or direction from an indexed path or a group
/// of segments on the current path.
///
/// A non-null output must be the writable 12-byte Vector3 supplied by Mono.
pub(super) unsafe fn write_route_vector(
    route: u32,
    index: u32,
    output: *mut core::ffi::c_void,
    query: crate::saved_routes::paths::Vector,
) -> i8 {
    let vector =
        crate::saved_native_reader::with_route(route, |route| route.vector(query, index)).flatten();
    if !output.is_null() && (vector.is_some() || query.clears_missing()) {
        unsafe {
            output
                .cast::<[f32; 3]>()
                .write_unaligned(vector.unwrap_or_default())
        };
    }
    i8::from(vector.is_some())
}

/// Read both values before touching either output. Inactive queries must
/// preserve the caller's vectors, even when the object itself exists.
///
/// # Safety
/// Each non-null output must be a writable three-float managed vector.
pub(super) unsafe fn write_routing_motion(
    guid: u64,
    position: *mut core::ffi::c_void,
    velocity: *mut core::ffi::c_void,
) -> i8 {
    let Some([point, speed]) = crate::saved_native_reader::routing_motion(guid) else {
        return 0;
    };
    for (output, value) in [(position, point), (velocity, speed)] {
        if !output.is_null() {
            unsafe { output.cast::<[f32; 3]>().write_unaligned(value) };
        }
    }
    1
}

/// In the supported release this query always copies the input point
/// to the caller and reports that no displacement was necessary.
/// The output, when present, is a writable managed Vector3.
pub(super) unsafe fn place_destination_point(
    input: [u8; 12],
    output: *mut core::ffi::c_void,
) -> i8 {
    if !output.is_null() {
        unsafe { output.cast::<[u8; 12]>().write_unaligned(input) };
    }
    0
}

pub(super) unsafe fn near_shore(id: u64, to: *mut core::ffi::c_void) -> i8 {
    if to.is_null() {
        return 0;
    }
    // SAFETY: The caller supplies a pointer to one Vector3, read only.
    let end = unsafe { to.cast::<[f32; 3]>().read_unaligned() };
    i8::from(crate::saved_native_reader::lot_queries::near_shore(id, end))
}

pub(super) unsafe fn nearby_swim(
    start: [u8; 12],
    distance: f32,
    minimum: f32,
    out: *mut core::ffi::c_void,
) -> i8 {
    let Some(p) = crate::saved_native_reader::lot_queries::nearby_swim(
        read_vector3(start),
        distance,
        minimum,
    ) else {
        return 0;
    };
    if !out.is_null() {
        // SAFETY: The import supplies writable storage for one Vector3.
        unsafe { out.cast::<[f32; 3]>().write_unaligned(p) }
    }
    1
}

pub(super) unsafe fn nearest_swim(
    start: [u8; 12],
    land: *mut core::ffi::c_void,
    water: *mut core::ffi::c_void,
) -> i8 {
    let Some([p, q]) = crate::saved_native_reader::lot_queries::nearest_swim(read_vector3(start))
    else {
        return 0;
    };
    for (out, point) in [(land, p), (water, q)] {
        if !out.is_null() {
            // SAFETY: each out argument is storage for a managed Vector3.
            unsafe { out.cast::<[f32; 3]>().write_unaligned(point) }
        }
    }
    1
}

/// The two output vectors remain untouched when the world has no matching rail.
/// Non-null pointers are writable, possibly unaligned Vector3 buffers.
pub(super) unsafe fn write_rail_pose(
    owner: u64,
    start: i32,
    end: i32,
    pos: *mut core::ffi::c_void,
    dir: *mut core::ffi::c_void,
) {
    if let Some([p, d]) = crate::saved_native_reader::rail_pose(owner, start, end) {
        for (out, value) in [(pos, p), (dir, d)] {
            if !out.is_null() {
                unsafe { out.cast::<[f32; 3]>().write_unaligned(value) }
            }
        }
    }
}

/// `Route_GetDestPoint` returns true for a valid subpath and writes its
/// endpoint if the output pointer is non-null. An unknown route or a route
/// without a valid subpath returns false and leaves the output untouched.
///
/// A non-null output must be the writable 12-byte Vector3 supplied by Mono.
pub(super) unsafe fn write_route_dest_point(route: u32, output: *mut core::ffi::c_void) -> i8 {
    let Some(point) =
        crate::saved_native_reader::with_route(route, |route| route.dest_point()).flatten()
    else {
        return 0;
    };
    if !output.is_null() {
        unsafe { output.cast::<[f32; 3]>().write_unaligned(point) };
    }
    1
}

/// `World_FindGoodLocationForSpecialLotObject`: the place and rotation of a
/// lot's mailbox or trash can; null outputs are skipped.
///
/// Non-null pointers must be the Vector3 and Quaternion supplied by Mono.
pub(super) unsafe fn find_special_lot_location(
    object: u64,
    near: u64,
    lot: u64,
    out_position: *mut core::ffi::c_void,
    out_rotation: *mut core::ffi::c_void,
) -> i8 {
    let Some((position, rotation)) =
        crate::saved_native_reader::special_lot::find_location(object, near, lot)
    else {
        return 0;
    };
    if !out_position.is_null() {
        unsafe { out_position.cast::<[f32; 3]>().write_unaligned(position) };
    }
    if !out_rotation.is_null() {
        unsafe { out_rotation.cast::<[f32; 4]>().write_unaligned(rotation) };
    }
    1
}

/// `World_FindPlaceOnRoad` returns `false` for a null start position
/// and skips any null output pointers.
///
/// Non-null pointers must be the Vector3 and Quaternion supplied by Mono.
pub(super) unsafe fn find_place_on_road(
    object: u64,
    position: *mut core::ffi::c_void,
    kind: u32,
    out_position: *mut core::ffi::c_void,
    out_rotation: *mut core::ffi::c_void,
) -> i8 {
    if position.is_null() {
        return 0;
    }
    let start = unsafe { position.cast::<[f32; 3]>().read_unaligned() };
    let Some(place) = crate::saved_native_reader::place_on_road(object, start, kind) else {
        return 0;
    };
    if !out_position.is_null() {
        unsafe {
            out_position
                .cast::<[f32; 3]>()
                .write_unaligned(place.position)
        };
    }
    if !out_rotation.is_null() {
        unsafe {
            out_rotation
                .cast::<[f32; 4]>()
                .write_unaligned(place.rotation)
        };
    }
    1
}

/// Non-null pointers must have room for two Vector2 values and a signed
/// byte, respectively. Mono may pass unaligned or aliased output fields.
pub(super) unsafe fn write_footprint_extents(
    guid: u64,
    name: u32,
    min: *mut core::ffi::c_void,
    max: *mut core::ffi::c_void,
    level: *mut core::ffi::c_void,
) -> i8 {
    let Some(result) = crate::saved_native_reader::footprints::extents(guid, name) else {
        return 0;
    };
    if !level.is_null() {
        unsafe { level.cast::<i8>().write_unaligned(result.level) };
    }
    if !min.is_null() {
        unsafe { min.cast::<[f32; 2]>().write_unaligned(result.min) };
    }
    if !max.is_null() {
        unsafe { max.cast::<[f32; 2]>().write_unaligned(result.max) };
    }
    i8::from(result.found)
}

/// Writes the scoped saved location supported by the reader.
///
/// Non-null pointers must be writable out parameters supplied by Mono.
pub(super) unsafe fn write_object_location(
    guid: u64,
    lot: *mut core::ffi::c_void,
    level: *mut core::ffi::c_void,
    room: *mut core::ffi::c_void,
) {
    let Some((lot_id, level_id, room_id)) = crate::saved_native_reader::object_location(guid)
    else {
        return;
    };
    if !lot.is_null() {
        unsafe { lot.cast::<u64>().write_unaligned(lot_id) };
    }
    if !level.is_null() {
        unsafe { level.cast::<i32>().write_unaligned(level_id) };
    }
    if !room.is_null() {
        unsafe { room.cast::<i32>().write_unaligned(room_id) };
    }
}

include!(concat!(env!("OUT_DIR"), "/native_stubs.rs"));

/// Invoked by the mounted bicycle test, where both handles alias the same path.
#[cfg(test)]
pub(super) fn check_mounted_route_samples(handle: u32, alias: u32) {
    let mut point = [0u8; 13];
    let mut tangent = [0u8; 13];
    let mut index = [0xffu8; 5];
    for (route, whole) in [(alias, false), (handle, true), (u32::MAX, true)] {
        // SAFETY: the three slices own 12, 12, and 4 writable bytes respectively.
        unsafe {
            write_route_sample(
                route,
                3.,
                point[1..].as_mut_ptr().cast(),
                tangent[1..].as_mut_ptr().cast(),
                index[1..].as_mut_ptr().cast(),
                whole,
            )
        }
        assert_eq!(&point[1..], &write_vector3([1000., 0., 3.]));
        assert_eq!(&tangent[1..], &write_vector3([0., 0., 1.]));
        assert_eq!(index, [0xff, 0, 0, 0, 0]);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn destination_placement_copies_all_lanes_even_when_unchanged() {
        let input = super::write_vector3([-0., 3., f32::from_bits(0x7fc0_1122)]);
        let mut bytes = [0x55u8; 14];
        let changed =
            unsafe { super::place_destination_point(input, bytes[1..].as_mut_ptr().cast()) };
        assert_eq!(changed, 0);
        assert_eq!(&bytes[1..13], &input);
        assert_eq!([bytes[0], bytes[13]], [0x55; 2]);
    }
    use super::{model_name_hash, steering_label, wide_argument, wide_path, MAX_TRACE_STRING};
    use std::os::windows::ffi::OsStrExt;

    #[test]
    fn ignored_ids_follow_the_four_byte_count_without_alignment_padding() {
        let ids = [
            0,
            0x8765_4321_0123_4567_u64,
            u64::MAX,
            0x8765_4321_0123_4567,
        ];
        let mut data = (ids.len() as i32).to_ne_bytes().to_vec();
        data.extend(ids.iter().flat_map(|id| id.to_ne_bytes()));
        // SAFETY: every positive count has that many complete u64s.
        unsafe {
            assert_eq!(
                super::object_ids(data.as_ptr().cast()),
                Some(Some(ids.to_vec()))
            );
            assert_eq!(super::object_ids(std::ptr::null()), Some(None));
            assert_eq!(
                super::object_ids([0_i32].as_ptr().cast()),
                Some(Some(vec![]))
            );
            assert_eq!(super::object_ids([-1_i32].as_ptr().cast()), None);
        }
    }

    #[test]
    fn colors_require_four_words_but_do_not_consume_extra_values() {
        let words = [5u32, u32::MAX, 0x8012_3456, 0, 3, 7];
        let mut raw = vec![0u8];
        raw.extend(words.into_iter().flat_map(u32::to_ne_bytes));
        // SAFETY: the initial unaligned block has five elements. The other
        // buffers have invalid or insufficient counts and no color is read.
        unsafe {
            assert_eq!(
                super::color_words(raw.as_ptr().add(1).cast()),
                Some([u32::MAX, 0x8012_3456, 0, 3])
            );
            assert!(super::color_words([3u32, 1, 2, 3].as_ptr().cast()).is_none());
            assert!(super::color_words([-1i32].as_ptr().cast()).is_none());
            assert!(super::color_words(std::ptr::null()).is_none());
        }
    }

    #[test]
    fn companion_buffers_keep_zero_slots_and_ignore_partial_specs() {
        let words = [9u32, 1, 2, 3, 4, 5, 6, 7, 8, 9];
        let ids = [2u32, 0, 0, 0x1234, 0xabcd];
        let decode = |ids: &[u32]| unsafe {
            super::route_members(words.as_ptr().cast(), ids.as_ptr().cast())
        };
        let list = decode(&ids).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].guid, 0);
        assert_eq!(list[1].guid, 0xabcd_0000_1234);
        assert_eq!(list[1].spec, [5, 6, 7, 8]);
        assert!(decode(&[1, 2, 3]).is_none());
        assert!(decode(&[u32::MAX]).is_none());
    }

    #[test]
    fn route_slot_hashes_keep_the_high_bit_and_the_input_order() {
        let values = [3_u32, u32::MAX, 0, 0x8000_0020];
        // SAFETY: each buffer contains the advertised number of elements.
        unsafe {
            assert_eq!(
                super::route_slot_hashes(values.as_ptr().cast()),
                Some(values[1..].to_vec())
            );
            assert_eq!(
                super::route_slot_hashes([0_i32].as_ptr().cast()),
                Some(vec![])
            );
            assert_eq!(super::route_slot_hashes(std::ptr::null()), None);
            assert_eq!(super::route_slot_hashes([-1_i32].as_ptr().cast()), None);
        }
    }

    #[test]
    fn room_arrays_keep_signed_ids_and_distinguish_empty_null_and_bad_counts() {
        let values = [3_i32, -1, 0, 105];
        // SAFETY: all non-null buffers contain an i32 count and its full payload.
        unsafe {
            assert_eq!(
                super::route_rooms(values.as_ptr().cast()),
                Some(Some(vec![-1, 0, 105]))
            );
            assert_eq!(
                super::route_rooms([0_i32].as_ptr().cast()),
                Some(Some(vec![]))
            );
            assert_eq!(super::route_rooms(std::ptr::null()), Some(None));
            assert_eq!(super::route_rooms([-1_i32].as_ptr().cast()), None);
        }
    }

    #[test]
    fn inactive_motion_preserves_both_vector_outputs() {
        let mut p = [9u8; 13];
        let mut v = [1u8; 13];
        let ok = unsafe {
            super::write_routing_motion(
                0,
                p.as_mut_ptr().add(1).cast(),
                v.as_mut_ptr().add(1).cast(),
            )
        };
        assert_eq!(ok, 0);
        assert_eq!(p, [9; 13]);
        assert_eq!(v, [1; 13]);
    }

    #[test]
    fn missing_route_writes_zero_for_paths_and_keeps_the_segment_output() {
        use crate::saved_routes::paths::Vector;
        let mut buffer = [0x5au8; 14];
        let out = buffer[1..13].as_mut_ptr().cast();
        // The middle twelve bytes hold the possibly unaligned managed vector.
        unsafe {
            assert_eq!(
                super::write_route_vector(u32::MAX, 0, out, Vector::SegmentEnd),
                0
            );
            assert_eq!(buffer, [0x5a; 14]);
            super::write_route_vector(u32::MAX, 0, out, Vector::PathEnd);
        }
        assert_eq!(&buffer[1..13], &[0; 12]);
        assert_eq!([buffer[0], buffer[13]], [0x5a; 2]);
    }

    #[test]
    fn activation_services_observe_live_session_and_capture_changes() {
        use super::{oh_set_ui_service_status_v1, ServiceStatus, SERVICES};
        use std::sync::atomic::{AtomicU32, Ordering};
        static MODE: AtomicU32 = AtomicU32::new(0);
        extern "system" fn status() -> ServiceStatus {
            let mode = MODE.load(Ordering::Relaxed);
            ServiceStatus {
                social_state: if mode == 0 { 7 } else { 8 },
                session_usable: u32::from(mode != 1),
                recorder_state: mode,
            }
        }
        assert_eq!(SERVICES.is_logged_in(), 0);
        assert_eq!(SERVICES.recording_status(), 0);
        assert_eq!(oh_set_ui_service_status_v1(Some(status)), 1);
        assert_eq!(oh_set_ui_service_status_v1(Some(status)), 0);
        for (phase, online, recording) in [
            (0, 0, 0),
            (1, 0, 1),
            (2, 1, 2),
            (3, 1, 3),
            (4, 1, 4),
            (5, 1, 0),
        ] {
            MODE.store(phase, Ordering::Relaxed);
            assert_eq!(SERVICES.is_logged_in(), online);
            assert_eq!(SERVICES.recording_status(), recording);
        }
        assert_eq!(oh_set_ui_service_status_v1(None), 1);
        assert_eq!(SERVICES.is_logged_in(), 0);
        assert_eq!(SERVICES.recording_status(), 0);
    }

    #[test]
    fn lot_location_trace_preserves_signed_fields_and_skips_padding() {
        let bytes = [2, 1, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xfe, 0x88, 0xfd, 0xff];
        assert_eq!(
            super::lot_location_argument(bytes),
            serde_json::json!({"x":258,"z":-1,"level":-2,"room":-3})
        );
    }

    #[test]
    fn model_names_hash_utf16_units_with_ascii_case_folding() {
        let hash = |name: &str| {
            let units = name.encode_utf16().chain([0]).collect::<Vec<_>>();
            unsafe { model_name_hash(units.as_ptr()) }
        };
        assert_eq!(hash("fooPlant"), 0x57_f589);
        assert_eq!(hash("FOOPLANT"), 0x57_f589);
        assert_eq!(hash(""), 0x1c_9d44);
        assert_eq!(hash("ф"), 0x0c_595e);
        assert_eq!(hash("Ф"), 0x0c_593e);
        assert_eq!(hash("AФ"), 0x77_290e);
        assert_eq!(hash("ф🐱"), 0x04_e561);
        let unpaired = [0xd83d_u16, 0];
        assert_eq!(unsafe { model_name_hash(unpaired.as_ptr()) }, 0x0c_8527);
        assert_eq!(unsafe { model_name_hash(std::ptr::null()) }, 0);
    }

    #[test]
    fn steering_label_converts_each_utf16_unit() {
        assert_eq!(steering_label(&[]), b"");
        assert_eq!(
            steering_label(&[0x0041, 0x0411, 0xd83d, 0xdc31]),
            [0x41, 0xd0, 0x91, 0xed, 0xa0, 0xbd, 0xed, 0xb0, 0xb1]
        );
    }

    #[test]
    fn save_path_preserves_units_beyond_trace_limit() {
        let path = "x".repeat(MAX_TRACE_STRING + 32) + "/Family.sims3";
        let units = path.encode_utf16().chain([0]).collect::<Vec<_>>();
        // Both decoders receive the same live, terminated marshaler buffer.
        let decoded = unsafe { wide_path(units.as_ptr()) }.expect("wide path");
        assert!(decoded.encode_wide().eq(path.encode_utf16()));
        let trace = unsafe { wide_argument(units.as_ptr()) };
        assert_eq!(
            trace.as_str().expect("trace argument").len(),
            MAX_TRACE_STRING
        );
    }
}
