//! ScriptCore's shared scene image, explicitly requested stills and video recorder.
pub(crate) mod audio;
mod codec;
mod movie;
mod output;
mod profile;
#[cfg(native_stubs)]
mod session;
#[allow(unsafe_code)]
mod source;

#[cfg(native_stubs)]
pub(crate) use session::{dispatch_status, key, pause, quick_clip, start, status, stop};

#[cfg(native_stubs)]
use std::ffi::OsString;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, LazyLock, Mutex, MutexGuard,
    },
};

const MAX_QUALITY: u8 = 100;
static SNAPSHOT_QUALITY: AtomicU8 = AtomicU8::new(MAX_QUALITY);

pub(crate) fn set_snapshot_quality(quality: i32) {
    // The public option is parsed as a signed decimal, then passed to the
    // recorder's unsigned quality field with saturation at full quality.
    let quality = (quality as u32).min(u32::from(MAX_QUALITY)) as u8;
    SNAPSHOT_QUALITY.store(quality, Ordering::Relaxed);
}

/// Return the most recent completed scene without any interface elements.
pub(crate) fn scene_frame() -> Option<Arc<Frame>> {
    source::scene_frame()
}

/// Select the most recent image at the requested timestamp and the movie duration in ms.
pub(crate) fn decode_video(bytes: &[u8], time_ms: u64) -> Option<(Frame, u64)> {
    codec::decode_video(bytes, time_ms)
}

/// The scene player opens one continuous host decoder for VP6. Each item is
/// (demuxer, visible width, visible height, frames per second, duration in ms).
/// A recorded clip of one colour, 40 ms per frame, that needs no decoder
/// program.
#[cfg(test)]
pub(crate) fn sample_clip(frames: u32) -> anyhow::Result<Vec<u8>> {
    codec::sample_clip(frames)
}

pub(crate) type StreamInfo = (&'static str, u32, u32, f64, u64);

pub(crate) fn stream_info(bytes: &[u8]) -> Option<StreamInfo> {
    codec::stream_info(bytes)
}

/// Tightly packed top-down RGBA8 without row padding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Frame {
    fn rgb(&self) -> Vec<u8> {
        self.rgba
            .chunks_exact(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect()
    }
}

const VIDEO_TYPE: u32 = 0x0b2c_b440;
const VIDEO_GROUP: u32 = 0x00cc_b050;

pub(crate) fn is_video(key: &oh_dbpf::Tgi) -> bool {
    key.type_id == VIDEO_TYPE && key.group == VIDEO_GROUP
}

#[derive(Default)]
struct Requests {
    scene: Vec<PathBuf>,
    ui: Vec<PathBuf>,
    skip_flash: bool,
    viewport: Option<(u64, Vec<PathBuf>, Option<movie::Sample>)>,
    next: u64,
}

impl Requests {
    fn push(&mut self, path: PathBuf, with_ui: bool) {
        if with_ui {
            self.ui.push(path)
        } else {
            self.scene.push(path)
        }
        self.skip_flash |= with_ui;
    }

    fn scene(&mut self, has_ui: bool) -> Vec<PathBuf> {
        let mut paths = std::mem::take(&mut self.scene);
        if !has_ui {
            paths.append(&mut self.ui);
            self.skip_flash = false;
        }
        paths
    }

    fn request_viewport(&mut self, sample: Option<movie::Sample>) -> u64 {
        if self.viewport.is_some() || (self.ui.is_empty() && sample.is_none()) {
            return 0;
        }
        self.skip_flash = false;
        self.next = self.next.wrapping_add(1).max(1);
        self.viewport = Some((self.next, std::mem::take(&mut self.ui), sample));
        self.next
    }

    fn complete(&mut self, ticket: u64) -> Option<(Vec<PathBuf>, Option<movie::Sample>)> {
        self.viewport
            .take_if(|(id, _, _)| *id == ticket)
            .map(|(_, paths, sample)| (paths, sample))
    }
}

#[derive(Default)]
struct Recorder {
    requests: Requests,
    names: [Option<String>; 2],
    last: [Option<PathBuf>; 2],
    settings: Option<profile::Settings>,
    #[cfg(native_stubs)]
    session: session::Session,
}

fn recorder() -> MutexGuard<'static, Recorder> {
    static RECORDER: LazyLock<Mutex<Recorder>> = LazyLock::new(Default::default);
    RECORDER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(native_stubs)]
impl Recorder {
    fn destination(&self, snapshot: bool) -> anyhow::Result<PathBuf> {
        let name = self.names[usize::from(snapshot)]
            .as_deref()
            .unwrap_or(if snapshot { "Screenshot" } else { "Video" });
        let ext = if snapshot {
            "jpg"
        } else if self.settings().flv() {
            "flv"
        } else {
            "avi"
        };
        output::requested(snapshot, name, ext)
    }

    fn settings(&self) -> profile::Settings {
        self.settings.unwrap_or(profile::Settings::OFFLINE)
    }
}

#[cfg(native_stubs)]
pub(crate) fn settings() -> *mut std::ffi::c_void {
    let words = recorder().settings().0;
    crate::slots::allocate_counted_words(&words).unwrap_or(std::ptr::null_mut())
}

#[cfg(native_stubs)]
pub(crate) fn raw_settings() -> *mut std::ffi::c_void {
    let words = recorder().settings().0.map(|value| value as i32);
    crate::native::safearray::allocate(&words).unwrap_or_else(|error| {
        eprintln!("Cannot allocate video settings: {error:#}");
        std::ptr::null_mut()
    })
}

#[cfg(native_stubs)]
#[allow(unsafe_code)]
unsafe fn read_raw_settings(data: *mut std::ffi::c_void) -> Option<[u32; 8]> {
    // SAFETY: the original export accepts a one-dimensional ULONG SAFEARRAY.
    let words = (unsafe { crate::native::safearray::read::<u32>(data) })??;
    words.try_into().ok()
}

#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn set_raw_settings(data: *mut std::ffi::c_void) {
    // SAFETY: the caller retains ownership of the SAFEARRAY until return.
    if let Some(words) = unsafe { read_raw_settings(data) } {
        apply_settings(words);
    }
}

#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn set_settings(data: *const std::ffi::c_void) {
    // SAFETY: SlotNamesMarshaler owns a signed count and the subsequent words.
    if data.is_null() || unsafe { data.cast::<i32>().read_unaligned() } != 8 {
        return;
    }
    let words = unsafe {
        data.cast::<u32>()
            .add(1)
            .cast::<[u32; 8]>()
            .read_unaligned()
    };
    apply_settings(words);
}

#[cfg(native_stubs)]
fn apply_settings(words: [u32; 8]) {
    let mut state = recorder();
    state.settings = Some(profile::Settings::from_words(words));
    state.reconfigure();
}

#[cfg(native_stubs)]
pub(crate) fn set_name(value: Option<OsString>, snapshot: bool) {
    let mut state = recorder();
    let index = usize::from(snapshot);
    state.names[index] =
        value.map(|text| output::name(&text, if snapshot { "Screenshot" } else { "Video" }));
    match state.destination(snapshot) {
        Ok(path) => state.last[index] = Some(path),
        Err(error) => eprintln!("Cannot select recording path: {error:#}"),
    }
}

#[cfg(native_stubs)]
pub(crate) fn path(snapshot: bool) -> *mut std::ffi::c_void {
    use std::os::windows::ffi::OsStrExt;
    let state = recorder();
    let value = state.last[usize::from(snapshot)]
        .as_deref()
        .unwrap_or_else(|| std::path::Path::new(""));
    crate::resources::game_paths::native_path(Some(value.as_os_str().encode_wide().collect()))
}

#[cfg(native_stubs)]
pub(crate) fn snapshot(with_ui: bool) {
    let mut state = recorder();
    match state.destination(true) {
        Ok(path) => {
            state.last[1] = Some(path.clone());
            state.requests.push(path, with_ui);
        }
        Err(error) => eprintln!("Cannot request snapshot: {error:#}"),
    }
}

#[cfg(native_stubs)]
pub(crate) fn automation_snapshot(value: Option<OsString>) {
    let Some(value) = value else { return };
    match output::automation(&value) {
        Ok(path) => {
            let mut state = recorder();
            state.last[1] = Some(path.clone());
            state.requests.push(path, true);
        }
        Err(error) => eprintln!("Cannot request automation snapshot: {error:#}"),
    }
}

/// The paint procedure defers its flash until the requested frame is captured.
pub(crate) fn camera_flash() -> bool {
    std::mem::take(&mut recorder().requests.skip_flash)
}

#[cfg(native_stubs)]
fn capture(paths: Vec<PathBuf>, sample: Option<movie::Sample>, frame: Option<Arc<Frame>>) {
    if let Some(sample) = sample {
        recorder().encode(sample, frame.as_deref());
    }
    let Some(image) = frame else {
        eprintln!("Recording readback unavailable");
        return;
    };
    for path in paths {
        match output::snapshot(&image, path) {
            Ok(path) => recorder().last[1] = Some(path),
            Err(error) => eprintln!("Cannot encode snapshot: {error:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(native_stubs)]
    #[test]
    #[allow(unsafe_code)]
    fn original_string_result_owns_a_bstr_after_the_mono_buffer_is_consumed() {
        use crate::native::variant::{destroy, payload, take_wide};
        let expected: Vec<_> = r"C:\output\кадр.jpg".encode_utf16().collect();
        let path = crate::resources::game_paths::native_path(Some(expected.clone()));
        // SAFETY: the temporary LPWStr transfers to take_wide. The BSTR
        // remains owned by its enclosing VARIANT until destroy below.
        unsafe {
            let result = take_wide(path);
            let bstr = payload(result, 8).cast::<u16>();
            assert!(!bstr.is_null());
            assert_eq!(
                bstr.cast::<u32>().sub(1).read_unaligned() as usize,
                expected.len() * 2
            );
            assert_eq!(std::slice::from_raw_parts(bstr, expected.len()), expected);
            destroy(result);
            assert!(take_wide(std::ptr::null_mut()).is_null());
        }
    }

    #[cfg(native_stubs)]
    #[test]
    #[allow(unsafe_code)]
    fn original_settings_use_signed_output_and_borrow_unsigned_input() {
        use crate::native::safearray::{allocate, destroy, read};
        let expected = recorder().settings().0.map(|v| v as i32);
        let result = raw_settings();
        let input = [2u32, 0, 1, 0, 30, 1, 0, 1];
        let valid = allocate(&input).unwrap();
        let short = allocate(&input[..7]).unwrap();
        // SAFETY: the three separate arrays are live until explicitly released below.
        unsafe {
            assert_eq!(read::<i32>(result).unwrap().unwrap(), expected);
            assert_eq!(read_raw_settings(result), None);
            assert_eq!(read_raw_settings(short), None);
            assert_eq!(read_raw_settings(valid), Some(input));
            assert_eq!(read_raw_settings(valid), Some(input));
            destroy(valid);
            destroy(short);
            destroy(result);
        }
    }

    #[test]
    fn window_requests_have_separate_frames_and_cannot_reuse_a_ticket() {
        let mut queue = Requests::default();
        queue.push("scene".into(), false);
        assert!(!queue.skip_flash);
        queue.push("hud".into(), true);
        assert!(queue.skip_flash);
        assert_eq!(queue.scene(true), [PathBuf::from("scene")]);
        let ticket = queue.request_viewport(None);
        assert_ne!(ticket, 0);
        assert!(!queue.skip_flash);
        assert_eq!(queue.request_viewport(None), 0);
        assert!(queue.complete(ticket + 1).is_none());
        assert_eq!(queue.complete(ticket).unwrap().0, [PathBuf::from("hud")]);
        assert!(queue.complete(ticket).is_none());
        queue.push("without_window".into(), true);
        assert_eq!(queue.scene(false), [PathBuf::from("without_window")]);
    }
}
