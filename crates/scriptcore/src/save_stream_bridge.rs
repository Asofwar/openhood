//! Windows x64 marshaling for saved objects and ScriptCore streams.

pub(crate) mod buffers;

use std::ffi::c_void;
use std::sync::OnceLock;

use anyhow::{Context, Result as AnyResult};
use oh_formats::{save_metadata::ActiveHousehold, save_objects::household::SavedHousehold};

use crate::{
    save_handles::new_game::NewScript,
    save_stream::{self, SaveStream, IO_ERROR, OUT_OF_RANGE},
    saved_lot_groups::SavedLotBinding,
    saved_native_reader::{self, ProxyLookup, SavedNativeReader},
    saved_world_objects::SavedScriptBinding,
};

type ReadObjects = extern "system" fn(
    u32,
    u32,
    i32,
    u64,
    u64,
    *const u64,
    i32,
    *const SavedScriptBinding,
    i32,
    u64,
    *const SavedLotBinding,
    i32,
    i32,
    *const NewScriptRow,
    i32,
) -> i32;
type ReleaseObjects = extern "system" fn(u32) -> i32;
static OBJECT_CALLBACKS: OnceLock<(ReadObjects, ReleaseObjects)> = OnceLock::new();
pub(super) const WORLD_PREPARED: i32 = 3;
const NULL_REFERENCE: i32 = -6;

#[link(name = "oleaut32")]
extern "system" {
    fn SysAllocStringLen(source: *const u16, length: u32) -> *mut u16;
    fn SysStringLen(value: *const u16) -> u32;
}

/// Registers the paired managed loader and registry release callbacks.
#[no_mangle]
pub extern "system" fn oh_save_enable_object_reader_v2(
    read: Option<ReadObjects>,
    release: Option<ReleaseObjects>,
) -> i32 {
    i32::from(
        read.zip(release)
            .is_some_and(|callbacks| OBJECT_CALLBACKS.set(callbacks).is_ok()),
    )
}

/// A script that a new game creates.
#[repr(C)]
pub(crate) struct NewScriptRow {
    guid: u64,
    /// The class name in UTF-8.
    class: *const u8,
    class_length: i32,
    /// How many script bindings the world file has before this object.
    bindings_before: i32,
}

type ReadNewGame = extern "system" fn(
    u32,
    u32,
    *const SavedScriptBinding,
    i32,
    u64,
    *const SavedLotBinding,
    i32,
    *const u64,
    i32,
    *const NewScriptRow,
    i32,
) -> i32;
static NEW_GAME: OnceLock<ReadNewGame> = OnceLock::new();

/// Registers the managed callback that starts the scripts of an installed world.
#[no_mangle]
pub extern "system" fn oh_world_enable_new_game_reader(read: Option<ReadNewGame>) -> i32 {
    i32::from(read.is_some_and(|read| NEW_GAME.set(read).is_ok()))
}

/// Takes the script from an object of a new game whose script did not start.
#[no_mangle]
pub extern "system" fn oh_world_script_failed(guid: u64) -> i32 {
    i32::from(matches!(
        saved_native_reader::disable_script(guid),
        Ok(Some(true))
    ))
}

/// How many calls of the running world had no implementation, or -1 for a
/// stale reader.
#[no_mangle]
pub extern "system" fn oh_save_unsupported_call_count(handle: u32) -> i64 {
    saved_native_reader::unsupported_call_count(handle)
        .and_then(|count| i64::try_from(count).ok())
        .unwrap_or(-1)
}

/// Unloads the prepared world owned by this reader. A stale reader cannot unload it.
#[no_mangle]
pub extern "system" fn oh_save_unload_prepared_world(handle: u32) -> i32 {
    i32::from(crate::save_handles::unload_prepared_world(handle))
}

/// Returns the completion payload for the verified modern save reader, or -1.
#[no_mangle]
pub extern "system" fn oh_save_completion_payload(handle: u32) -> i64 {
    if !saved_native_reader::can_post_load(handle) {
        return -1;
    }
    crate::save_handles::prepared_objn_substitutions(handle).map_or(-1, i64::from)
}

pub(super) fn release_objects(handle: u32) -> bool {
    OBJECT_CALLBACKS
        .get()
        .is_some_and(|(_, release)| release(handle) == 1)
}

type SlotPlacement = extern "system" fn(u64, u64, u32, *mut u32) -> i32;
static SLOT_PLACEMENT: OnceLock<SlotPlacement> = OnceLock::new();

/// Register the original world's containment decision for the saved world.
#[no_mangle]
pub extern "system" fn oh_save_enable_slot_placement(callback: Option<SlotPlacement>) -> i32 {
    i32::from(callback.is_some_and(|f| SLOT_PLACEMENT.set(f).is_ok()))
}

/// Callers must drop the world lock before invoking managed placement handlers.
pub(crate) fn slot_placement(child: u64, parent: u64, name: u32) -> Option<u32> {
    let mut result = 0;
    let callback = SLOT_PLACEMENT.get()?;
    (callback(child, parent, name, &mut result) == 1).then_some(result)
}

/// Registers the managed callback that issues staged proxy transfer tokens.
#[no_mangle]
pub extern "system" fn oh_save_enable_proxy_lookup(callback: Option<ProxyLookup>) -> i32 {
    saved_native_reader::register_proxy_lookup(callback)
}

/// Registers the managed callback that returns typed query arrays for saved GUIDs.
#[no_mangle]
pub extern "system" fn oh_save_enable_query_lookup(
    callback: Option<saved_native_reader::QueryLookup>,
) -> i32 {
    saved_native_reader::register_query_lookup(callback)
}

/// Registers the managed callback that counts typed saved targets directly.
#[no_mangle]
pub extern "system" fn oh_save_enable_query_count_lookup(
    callback: Option<saved_native_reader::QueryCountLookup>,
) -> i32 {
    saved_native_reader::register_query_count_lookup(callback)
}

/// Records a confirmed human Sim's spatial shape using its saved identity.
#[no_mangle]
pub extern "system" fn oh_save_set_human_spatial(guid: u64) -> i32 {
    saved_native_reader::set_human_spatial(guid)
}

/// Supplies the original species and age flags for a saved little dog's shape.
#[no_mangle]
pub extern "system" fn oh_save_set_little_dog_spatial(guid: u64, flags: u32) -> i32 {
    saved_native_reader::set_little_dog_spatial(guid, flags)
}

/// Checks that the current native reader resolved all requested objects.
#[no_mangle]
pub extern "system" fn oh_save_can_post_load(handle: u32) -> i32 {
    i32::from(saved_native_reader::can_post_load(handle))
}

/// Tells a diagnostic live session to keep going past unsupported calls.
///
/// Read natively so the check does not depend on how the managed runtime
/// sees the process environment.
#[no_mangle]
pub extern "system" fn oh_live_continue() -> i32 {
    i32::from(std::env::var_os("OPENHOOD_LIVE_CONTINUE").is_some_and(|value| value == "1"))
}

/// Whether this process is a scouting session: a live window told to keep
/// going, without a measurement. The managed host applies the same rule.
#[cfg(native_stubs)]
pub(crate) fn scouting() -> bool {
    oh_live_continue() == 1
        && std::env::var_os("OPENHOOD_BOOT_LIVE").is_some_and(|value| value == "1")
        && std::env::var_os("OPENHOOD_BOOT_SAVED_PROFILE").map_or(true, |value| value.is_empty())
}

/// Names what a scouting session does next, so that every refusal it
/// reports carries the object and the step it belongs to.
///
/// # Safety
///
/// `text` must be null or point to a UTF-16 string that ends with a zero.
#[no_mangle]
pub unsafe extern "system" fn oh_live_scout_step(text: *const u16) {
    #[cfg(native_stubs)]
    if !text.is_null() {
        // SAFETY: the caller passes a string that ends with a zero.
        let units = unsafe {
            let length = (0..).take_while(|&index| *text.add(index) != 0).count();
            std::slice::from_raw_parts(text, length)
        };
        saved_native_reader::scout::step(String::from_utf16_lossy(units));
    }
    #[cfg(not(native_stubs))]
    let _ = text;
}

/// Starts checking every unimplemented import during the original InitObjects pass.
#[no_mangle]
pub extern "system" fn oh_save_begin_initialization(handle: u32) -> i32 {
    let ready = saved_native_reader::begin_initialization(handle);
    #[cfg(native_stubs)]
    if ready {
        if scouting() {
            saved_native_reader::scout::listen();
        }
        saved_native_reader::footsteps::prepare();
    }
    i32::from(ready)
}

/// Marks the transition from saved initialization into its publication pass.
#[no_mangle]
pub extern "system" fn oh_save_begin_pending_adds(handle: u32) -> i32 {
    i32::from(saved_native_reader::begin_pending_adds(handle))
}

/// Records the order in which `PendingAdds` moved the pending objects into
/// the simulator's object table.
///
/// # Safety
///
/// `guids` must point to `count` readable GUIDs.
#[no_mangle]
pub unsafe extern "system" fn oh_save_set_publication_order(
    handle: u32,
    guids: *const u64,
    count: i32,
) -> i32 {
    let Ok(count) = usize::try_from(count) else {
        return 0;
    };
    if guids.is_null() && count != 0 {
        return 0;
    }
    let moved = if count == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(guids, count) }
    };
    i32::from(saved_native_reader::set_publication_order(handle, moved))
}

/// Advances the SACS phase of the next simulated step in the scoped save probe.
#[no_mangle]
pub extern "system" fn oh_save_update_sacs() -> u64 {
    saved_native_reader::update_sacs() as u64
}

/// Checks whether another scoped simulation step is needed to service SACS work.
#[no_mangle]
pub extern "system" fn oh_save_has_pending_sacs() -> i32 {
    i32::from(saved_native_reader::has_pending_sacs())
}

/// Release the managed thumbnail delegates before the live host exits.
#[no_mangle]
pub extern "system" fn oh_save_stop_thumbnails() {
    crate::thumbnail_manager::shutdown();
}

/// The record of a save in which no household is played.
const NO_HOUSEHOLD: i32 = -1;

pub(super) fn read_objects(
    stream: &SaveStream,
    native_reader: Option<&SavedNativeReader>,
    expected: ActiveHousehold,
    household: Option<&SavedHousehold>,
    deferred_catalog_changes: Option<i32>,
    scripts: &[NewScript],
) -> AnyResult<i32> {
    let (read, _) = OBJECT_CALLBACKS
        .get()
        .context("managed saved object reader is not registered")?;
    let record = household
        .map_or(Ok(NO_HOUSEHOLD), |saved| i32::try_from(saved.record_index))
        .context("saved household index")?;
    let members = household.map_or(&[][..], |saved| &saved.member_ids);
    let count = i32::try_from(members.len()).context("saved household size")?;
    let bindings = native_reader.map_or(&[][..], SavedNativeReader::bindings);
    let binding_count = i32::try_from(bindings.len()).context("saved script binding count")?;
    let lots = native_reader.map_or(&[][..], SavedNativeReader::lots);
    let lot_count = i32::try_from(lots.len()).context("saved lot count")?;
    // The class names and the rows outlive the call, and the callback copies them.
    let rows = script_rows(scripts)?;
    Ok(read(
        stream.id(),
        native_reader.map_or(0, SavedNativeReader::handle),
        record,
        expected.household_id,
        expected.lot_id,
        members.as_ptr(),
        count,
        bindings.as_ptr(),
        binding_count,
        saved_native_reader::global_object_manager_id(),
        lots.as_ptr(),
        lot_count,
        deferred_catalog_changes.unwrap_or(-1),
        rows.as_ptr(),
        i32::try_from(rows.len()).context("saved script count")?,
    ))
}

fn script_rows(scripts: &[NewScript]) -> AnyResult<Vec<NewScriptRow>> {
    let count = |length: usize, what| i32::try_from(length).context(what);
    scripts
        .iter()
        .map(|script| {
            Ok(NewScriptRow {
                guid: script.guid,
                class: script.class.as_ptr(),
                class_length: count(script.class.len(), "script class name")?,
                bindings_before: count(script.bindings_before, "script binding count")?,
            })
        })
        .collect()
}

/// Hands a placed installed world to the scripts.
pub(super) fn read_new_game(
    stream: &SaveStream,
    reader: &SavedNativeReader,
    layers: &[u64],
    scripts: &[NewScript],
) -> AnyResult<i32> {
    let read = NEW_GAME
        .get()
        .context("managed reader of a new game is not registered")?;
    let count = |length: usize, what| i32::try_from(length).context(what);
    let rows = script_rows(scripts)?;
    let (bindings, lots) = (reader.bindings(), reader.lots());
    // The class names and the rows outlive the call, and the callback copies them.
    Ok(read(
        stream.id(),
        reader.handle(),
        bindings.as_ptr(),
        count(bindings.len(), "script binding count")?,
        saved_native_reader::global_object_manager_id(),
        lots.as_ptr(),
        count(lots.len(), "lot count")?,
        layers.as_ptr(),
        count(layers.len(), "layer count")?,
        rows.as_ptr(),
        count(rows.len(), "count of scripts to create")?,
    ))
}

fn write_value<T>(out: *mut c_void, read: impl FnOnce() -> Result<T, i32>) -> i32 {
    if out.is_null() {
        return NULL_REFERENCE;
    }
    match read() {
        Ok(value) => {
            // The matching P/Invoke declaration supplies a writable out slot of type T.
            unsafe { out.cast::<T>().write_unaligned(value) };
            0
        }
        Err(status) => status,
    }
}

fn read_integer<const N: usize>(id: u32, width: i32, out: *mut c_void) -> i32 {
    if let Err(status) = save_stream::size(id) {
        return status;
    }
    if out.is_null() {
        return NULL_REFERENCE;
    }
    let mut bytes = [0; N];
    let Some(region) = bytes.get_mut(..width as usize) else {
        return IO_ERROR;
    };
    let status = save_stream::read_into(id, region).err().unwrap_or(0);
    // SAFETY: the integer out slot always has room for the full width.
    unsafe { out.cast::<[u8; N]>().write_unaligned(bytes) };
    status
}

pub(super) fn read_int(id: u32, width: i32, out: *mut c_void) -> i32 {
    read_integer::<4>(id, width, out)
}

pub(super) fn read_int64(id: u32, out: *mut c_void) -> i32 {
    read_integer::<8>(id, 8, out)
}

pub(super) fn read_float(id: u32, out: *mut c_void) -> i32 {
    write_value(out, || save_stream::read_exact(id).map(f32::from_le_bytes))
}

pub(super) fn read_double(id: u32, out: *mut c_void) -> i32 {
    write_value(out, || save_stream::read_exact(id).map(f64::from_le_bytes))
}

pub(super) fn read_char(id: u32, out: *mut c_void) -> i32 {
    write_value(out, || save_stream::utf8::read_one(id))
}

pub(super) fn read_string(id: u32, out: *mut c_void) -> i32 {
    if out.is_null() {
        return NULL_REFERENCE;
    }
    // The managed declaration supplies an out BSTR. Initialize it even on failure.
    let slot = out.cast::<*mut u16>();
    unsafe { slot.write(std::ptr::null_mut()) };
    let units = match save_stream::utf8::read_text(id) {
        Ok(Some(units)) => units,
        Ok(None) => return 0,
        Err(status) => return status,
    };
    let Ok(length) = u32::try_from(units.len()) else {
        return OUT_OF_RANGE;
    };
    let bstr = unsafe { SysAllocStringLen(units.as_ptr(), length) };
    if bstr.is_null() {
        return -5;
    }
    // Ownership passes to Mono's BSTR marshaler.
    unsafe { slot.write(bstr) };
    0
}

pub(crate) unsafe fn write_string(id: u32, source: *const u16) -> i32 {
    if source.is_null() {
        return NULL_REFERENCE;
    }
    if let Err(status) = save_stream::size(id) {
        return status;
    }
    // SAFETY: the original import marshals a BSTR. Its byte count includes
    // embedded zero words, with no terminating word in the payload.
    let n = unsafe { SysStringLen(source) } as usize;
    let units = unsafe { std::slice::from_raw_parts(source, n) };
    save_stream::utf8::write_text(id, units, true)
}

pub(super) fn size(id: u32) -> i32 {
    save_stream::size(id).unwrap_or_else(std::convert::identity)
}

pub(super) fn position(id: u32) -> i32 {
    save_stream::position(id).unwrap_or_else(std::convert::identity)
}

pub(super) fn seek(id: u32, offset: i32, origin: i32) -> i32 {
    save_stream::seek(id, offset, origin)
        .map(|_| 0)
        .unwrap_or_else(std::convert::identity)
}
