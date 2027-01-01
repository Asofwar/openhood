//! Device options declared by the graphics rules and stored in the user's profile.
//!
//! The rules are described in `docs/scriptcore/DeviceConfig.md`.

#[cfg(native_stubs)]
use std::{ffi::c_void, sync::Mutex};

#[cfg(native_stubs)]
#[derive(Clone, Copy, PartialEq)]
struct DisplayMode {
    width: u32,
    height: u32,
    refresh: u32,
    fullscreen: u8,
}

#[cfg(native_stubs)]
static DISPLAY: Mutex<Option<DisplayMode>> = Mutex::new(None);

/// The mode the scripts asked for last, which the next save keeps.
#[cfg(native_stubs)]
static CHOSEN: Mutex<Option<DisplayMode>> = Mutex::new(None);

/// The mode of the profile the first window opened with. It is not a choice,
/// so no save writes it.
#[cfg(native_stubs)]
static START: Mutex<Option<DisplayMode>> = Mutex::new(None);

#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod video;

#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod state;

#[cfg(any(native_stubs, test))]
pub(crate) mod media;

/// The live 3D render target can have a different aspect from the UI layout.
#[cfg(native_stubs)]
pub(crate) fn render_size() -> Option<[u32; 2]> {
    DISPLAY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .map(|mode| [mode.width, mode.height])
}

/// Width, height, refresh and fullscreen flag of the shown mode.
#[cfg(native_stubs)]
pub(crate) fn current_mode() -> Option<[u32; 4]> {
    DISPLAY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .map(|m| [m.width, m.height, m.refresh, u32::from(m.fullscreen)])
}

/// The mode the scripts are told. A window keeps the size that was asked for
/// while the work area or its border gives the client another one.
#[cfg(native_stubs)]
fn reported() -> Option<DisplayMode> {
    let shown = (*DISPLAY.lock().unwrap_or_else(|e| e.into_inner()))?;
    let chosen = *CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    let asked = chosen.or_else(|| *START.lock().unwrap_or_else(|e| e.into_inner()));
    Some(match asked {
        Some(asked) if shown.fullscreen == 0 && asked.fullscreen == 0 => DisplayMode {
            width: asked.width,
            height: asked.height,
            ..shown
        },
        _ => shown,
    })
}

/// Width, height, refresh and fullscreen flag of the reported mode.
#[cfg(native_stubs)]
pub(crate) fn reported_mode() -> Option<[u32; 4]> {
    reported().map(|m| [m.width, m.height, m.refresh, u32::from(m.fullscreen)])
}

/// The frame producer owns the current mode. A reader sees a single resize
/// even when the simulation and the window are on different threads.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_set_display_mode_v1(
    width: u32,
    height: u32,
    refresh: u32,
    fullscreen: u8,
) {
    let mode = (width != 0 && height != 0).then_some(DisplayMode {
        width,
        height,
        refresh,
        fullscreen: u8::from(fullscreen != 0),
    });
    let old = std::mem::replace(
        &mut *DISPLAY.lock().unwrap_or_else(|e| e.into_inner()),
        mode,
    );
    if let (Some(old), Some(new)) = (old, mode) {
        if old != new {
            let values = |m: DisplayMode| [m.width, m.height, m.refresh, u32::from(m.fullscreen)];
            crate::windows::services::display_changed(values(old), values(new));
        }
    }
}

#[cfg(native_stubs)]
pub(crate) fn choose_mode(width: u32, height: u32, refresh: u32, fullscreen: bool) {
    *CHOSEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(DisplayMode {
        width,
        height,
        refresh,
        fullscreen: u8::from(fullscreen),
    });
}

/// The profile entries of the chosen mode. Without a choice the profile
/// keeps its own.
#[cfg(native_stubs)]
fn chosen_mode() -> impl Iterator<Item = (String, String)> {
    let chosen = *CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    chosen.into_iter().flat_map(|m| {
        let size = format!("{} {} {}", m.width, m.height, m.refresh);
        [
            ("resolution".to_owned(), size),
            ("fullscreen".to_owned(), m.fullscreen.to_string()),
        ]
    })
}

/// The size `profile` starts with among the `modes` of the monitor and whether
/// it fills the screen. `None` is a window without a saved size.
#[cfg(any(native_stubs, test))]
fn start_size(profile: &str, modes: &[[u32; 3]]) -> Option<([u32; 2], bool)> {
    const DEFAULT: [u32; 2] = [1024, 768];
    let fullscreen = property_value(Some(profile), "fullscreen", 0) != 0;
    let wanted = profile_entries(profile, "resolution")
        .last()
        .and_then(|text| {
            let mut words = text.split_whitespace().map(str::parse::<u32>);
            let mut number = || words.next()?.ok();
            let (width, height, _refresh) = (number()?, number()?, number()?);
            (width != 0 && height != 0).then_some([width, height])
        });
    if !fullscreen && wanted.is_none() {
        return None;
    }
    let at_least = |height| {
        let sizes = modes.iter().map(|&[w, h, _]| [w, h]);
        sizes
            .filter(|&[w, h]| w >= 1024 && h >= height)
            .collect::<Vec<_>>()
    };
    let mut offered = at_least(768);
    if offered.is_empty() {
        offered = at_least(600);
    }
    let Some(&first) = offered.first() else {
        // Nothing is known about the monitor.
        return Some((wanted.unwrap_or(DEFAULT), fullscreen));
    };
    let listed = |size: &[u32; 2]| offered.contains(size);
    let size = wanted.filter(listed).or(Some(DEFAULT).filter(listed));
    Some((size.unwrap_or(first), fullscreen))
}

/// Read before the first window opens. It is not a request of the scripts,
/// so nobody is asked to confirm the mode. The points of an input script belong
/// to the ordinary window, which then ignores the saved size.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_start_display_v1() -> crate::ui_frame::UiControlV1 {
    let modes = video::adapter().map_or(&[][..], |adapter| &adapter.modes);
    let size = read_profile().and_then(|profile| start_size(&profile, modes));
    let scripted = std::env::var_os("OPENHOOD_LIVE_INPUT").is_some_and(|path| !path.is_empty());
    let size = size.filter(|&(_, fullscreen)| fullscreen || !scripted);
    let mode = size.map(|([width, height], fullscreen)| DisplayMode {
        width,
        height,
        refresh: 0,
        fullscreen: u8::from(fullscreen),
    });
    *START.lock().unwrap_or_else(|e| e.into_inner()) = mode;
    mode.map_or_else(Default::default, |mode| crate::ui_frame::UiControlV1 {
        width: mode.width,
        height: mode.height,
        fullscreen: u32::from(mode.fullscreen),
        ..Default::default()
    })
}

/// The three by-reference integers precede a single I1 flag. With no
/// rendering device the native call leaves all four outputs untouched.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn get_current_resolution(
    width: *mut c_void,
    height: *mut c_void,
    refresh: *mut c_void,
    fullscreen: *mut c_void,
) {
    let Some(mode) = reported() else {
        return;
    };
    for (out, value) in [
        (width, mode.width),
        (height, mode.height),
        (refresh, mode.refresh),
    ] {
        if !out.is_null() {
            // SAFETY: a non-null managed out parameter names four writable bytes.
            unsafe { out.cast::<u32>().write_unaligned(value) };
        }
    }
    if !fullscreen.is_null() {
        // SAFETY: the caller marshals the Boolean as a single writable byte.
        unsafe { fullscreen.cast::<u8>().write(mode.fullscreen) };
    }
}

/// Option names declared by `option <Name>` lines, in file order.
pub(crate) fn declared_options(rules: &str) -> Vec<&str> {
    rules
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some("option"))
                .then(|| words.next())
                .flatten()
        })
        .collect()
}

#[cfg(test)]
/// Outcome of reading one option.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum OptionValue {
    /// The rules do not declare the name.
    Undeclared,
    /// The stored profile value.
    Value(u32),
    /// The profile does not select a valid setting. Consult the active rule defaults.
    Unresolved,
}

fn profile_entries<'a>(profile: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> {
    let profile = profile.strip_prefix('\u{feff}').unwrap_or(profile);
    let mut in_options = false;
    profile.lines().filter_map(move |line| {
        let line = line.trim();
        if line.starts_with('[') {
            in_options = line.eq_ignore_ascii_case("[options]");
            return None;
        }
        let (key, text) = line.split_once('=')?;
        (in_options && key.trim().eq_ignore_ascii_case(name)).then(|| text.trim())
    })
}

fn profile_value(profile: &str, name: &str) -> Result<Option<u32>, ()> {
    let mut value = None;
    for text in profile_entries(profile, name) {
        let parsed = text.parse::<i64>().map_err(|_| ())?;
        let parsed = u32::try_from(parsed)
            .or_else(|_| i32::try_from(parsed).map(|signed| signed as u32))
            .map_err(|_| ())?;
        if value.replace(parsed).is_some() {
            return Err(());
        }
    }
    Ok(value)
}

/// Properties use the signed decimal prefix of the value. The fallback
/// applies only when the key is absent, even for an empty or nonnumeric value.
fn property_value(profile: Option<&str>, name: &str, fallback: i32) -> i32 {
    let Some(text) = profile.and_then(|profile| profile_entries(profile, name).last()) else {
        return fallback;
    };
    decimal(text)
}

fn decimal(text: &str) -> i32 {
    let text = text.trim_start();
    let sign = if text.starts_with('-') { -1 } else { 1 };
    text.strip_prefix(['+', '-'])
        .unwrap_or(text)
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0_i32, |value, digit| {
            value
                .saturating_mul(10)
                .saturating_add(sign * i32::from(digit - b'0'))
        })
}

#[cfg(native_stubs)]
pub(crate) mod profile;

#[cfg(native_stubs)]
pub(crate) use profile::read as read_profile;

#[cfg(native_stubs)]
pub(crate) fn get_property(name: Option<std::ffi::OsString>, fallback: i32) -> i32 {
    let Some(key) = name.as_deref().and_then(std::ffi::OsStr::to_str) else {
        return fallback;
    };
    state::property(key).unwrap_or_else(|| property_value(read_profile().as_deref(), key, fallback))
}

#[cfg(test)]
/// Looks up an option by its exact declared name.
pub(crate) fn option_value(rules: &str, profile: Option<&str>, name: &str) -> OptionValue {
    if !declared_options(rules).contains(&name) {
        return OptionValue::Undeclared;
    }
    match profile.map(|profile| profile_value(profile, name)) {
        Some(Ok(Some(value))) => OptionValue::Value(value),
        _ => OptionValue::Unresolved,
    }
}

/// `Game/Bin/GraphicsRules.sgr` of `OPENHOOD_GAME_DIR`, read once.
#[cfg(native_stubs)]
pub(crate) fn rules() -> Option<&'static str> {
    use std::sync::OnceLock;

    static RULES: OnceLock<Option<String>> = OnceLock::new();
    RULES
        .get_or_init(|| {
            let game = std::env::var_os("OPENHOOD_GAME_DIR")?;
            let path = std::path::Path::new(&game).join("Game/Bin/GraphicsRules.sgr");
            let bytes = std::fs::read(path).ok()?;
            Some(String::from_utf8_lossy(&bytes).into_owned())
        })
        .as_deref()
}

/// Collects the Windows and CPUID values used by the processor rules.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
fn processor() -> Option<crate::graphics_rules::Processor> {
    #[repr(C)]
    struct SystemInfo {
        architecture: u32,
        page_size: u32,
        minimum_address: usize,
        maximum_address: usize,
        active_mask: usize,
        processors: u32,
        processor_type: u32,
        granularity: u32,
        level: u16,
        revision: u16,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemInfo(info: *mut SystemInfo);
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            key: isize,
            subkey: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut u16,
            bytes: *mut u32,
        ) -> i32;
    }
    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002_u32 as i32 as isize;
    const RRF_RT_REG_DWORD: u32 = 0x0000_0010;
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();

    let (subkey, value) = (
        wide("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
        wide("~MHz"),
    );
    let mut speed = 0u32;
    let mut bytes = 4u32;
    // SAFETY: the strings are NUL-terminated and the output is one DWORD.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            std::ptr::from_mut(&mut speed).cast::<u16>(),
            &mut bytes,
        )
    };
    // Only a positive registry speed overrides the measured frequency.
    if status != 0 || speed == 0 {
        return None;
    }
    // SAFETY: GetSystemInfo fills the whole structure.
    let processors = unsafe {
        let mut info = std::mem::zeroed::<SystemInfo>();
        GetSystemInfo(&mut info);
        info.processors
    };
    let vendor_leaf = std::arch::x86_64::__cpuid(0);
    let vendor = [vendor_leaf.ebx, vendor_leaf.edx, vendor_leaf.ecx]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .map(char::from)
        .collect();
    let signature = std::arch::x86_64::__cpuid(1).eax;
    Some(crate::graphics_rules::Processor {
        vendor,
        speed: i64::from(speed),
        // A 32-bit process sees at most 32 processors.
        count: i64::from(processors.min(32)),
        family: i64::from((signature >> 8) & 0xF),
        model: i64::from((signature >> 4) & 0xF),
        // Without a compatibility manifest Windows 8 and later report 6.2.
        os_major: 6,
    })
}

/// `DeviceConfig_GetProcessorLevel` caches the `cpuLevel` selected by the rules.
#[cfg(native_stubs)]
pub(crate) fn processor_level() -> i32 {
    use std::sync::OnceLock;

    static LEVEL: OnceLock<Option<i32>> = OnceLock::new();
    let level = *LEVEL.get_or_init(|| {
        crate::graphics_rules::processor_level(rules()?, &processor()?)
            .ok()
            .flatten()
    });
    level.unwrap_or_else(|| {
        crate::saved_native_reader::record_unimplemented("DeviceConfig_GetProcessorLevel");
        0
    })
}

#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn get_option(
    name: Option<std::ffi::OsString>,
    value: *mut core::ffi::c_void,
) -> i8 {
    unsafe { state::option(name, value, false) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_window_has_the_size_and_the_screen_of_the_profile() {
        let modes = [
            [800, 600, 60],
            [1280, 720, 60],
            [1280, 800, 60],
            [1024, 768, 75],
        ];
        let start = |lines: &str, modes: &[[u32; 3]]| {
            start_size(&format!("[Options]\r\n{lines}\r\n"), modes)
        };
        let full = "resolution = 1280 800 0\r\nfullscreen = 1";
        assert_eq!(start(full, &modes), Some(([1280, 800], true)));
        assert_eq!(start(full, &[]), Some(([1280, 800], true)));
        let sized = Some(([1280, 800], false));
        assert_eq!(start("resolution = 1280 800 0", &modes), sized);
        let window = "resolution = 1280 800 0\r\nfullscreen = 0";
        assert_eq!(start(window, &modes), sized);
        assert_eq!(start(window, &[]), sized);
        for size in ["1280 720 60", "1920 1080 0"] {
            let profile = format!("resolution = {size}\r\nfullscreen = 0");
            assert_eq!(start(&profile, &modes), Some(([1024, 768], false)));
        }
        for size in ["1280 800", "0 0 0", "wide high 0", ""] {
            let profile = format!("resolution = {size}\r\nfullscreen = 0");
            assert_eq!(start(&profile, &modes), None, "{size}");
        }
        assert_eq!(start("fullscreen = 0", &modes), None);
        // Lower than the game allows, not offered, malformed and empty sizes.
        for size in ["1280 720 60", "1920 1080 0", "1280 800", "0 0 0"] {
            let profile = format!("resolution = {size}\r\nfullscreen = 1");
            assert_eq!(start(&profile, &modes), Some(([1024, 768], true)), "{size}");
        }
        assert_eq!(start("fullscreen = 1", &modes), Some(([1024, 768], true)));
        let others = [[1366, 768, 60], [1920, 1080, 60]];
        assert_eq!(start(full, &others), Some(([1366, 768], true)));
        assert_eq!(start(full, &[[1024, 600, 60]]), Some(([1024, 600], true)));
    }

    #[cfg(native_stubs)]
    #[test]
    #[allow(unsafe_code)]
    fn current_resolution_copies_the_device_snapshot_and_one_byte_flag() {
        // Tests of a world read the size that this one changes.
        let _serial = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let publish: crate::ui_frame::SetDisplayModeV1 = oh_set_display_mode_v1;
        let read = || {
            let mut dimensions = [u32::MAX; 3];
            let mut flags = [0xa5_u8; 2];
            let [width, height, refresh] = &mut dimensions;
            // SAFETY: these four output buffers are disjoint and live for the call.
            unsafe {
                get_current_resolution(
                    std::ptr::from_mut(width).cast(),
                    std::ptr::from_mut(height).cast(),
                    std::ptr::from_mut(refresh).cast(),
                    flags.as_mut_ptr().cast(),
                );
            }
            (dimensions, flags)
        };
        let forget = || *CHOSEN.lock().unwrap_or_else(|e| e.into_inner()) = None;
        forget();
        publish(640, 360, 0, 0);
        assert_eq!(read(), ([640, 360, 0], [0, 0xa5]));
        assert_eq!(render_size(), Some([640, 360]));
        publish(2560, 1440, 144, 1);
        assert_eq!(read(), ([2560, 1440, 144], [1, 0xa5]));
        assert_eq!(render_size(), Some([2560, 1440]));
        // The work area cuts a window, the scripts are told the chosen size.
        choose_mode(1920, 1080, 60, false);
        assert_eq!(read(), ([2560, 1440, 144], [1, 0xa5]));
        publish(1904, 1001, 144, 0);
        assert_eq!(read(), ([1920, 1080, 144], [0, 0xa5]));
        assert_eq!(render_size(), Some([1904, 1001]));
        forget();
        publish(0, 0, 0, 0);
        assert_eq!(read(), ([u32::MAX; 3], [0xa5; 2]));
        assert_eq!(render_size(), None);
    }

    const RULES: &str = "seti cardLevel 1\noption SimQuality\n  setOption x 1\n\toption   SnowEnabled \n# option Hidden\n";

    #[test]
    fn properties_use_the_signed_profile_prefix_without_requiring_a_rule() {
        let profile = "\u{feff}[display]\nFlag=2\n[OpTions]\nfLag = -13 pixels\nUnit=+4.7\nBlank=\nBad=wrong\n[extra]\nUnit=7";
        assert_eq!(property_value(Some(profile), "FLAG", 9), -13);
        assert_eq!(property_value(Some(profile), "unit", -1), 4);
        assert_eq!(property_value(Some(profile), "Blank", -1), 0);
        assert_eq!(property_value(Some(profile), "Bad", 9), 0);
        assert_eq!(property_value(Some(profile), "Absent", -1), -1);
        assert_eq!(property_value(None, "flag", 7), 7);
    }

    #[test]
    fn reads_declared_names_only_from_option_lines() {
        assert_eq!(declared_options(RULES), ["SimQuality", "SnowEnabled"]);
    }

    #[test]
    fn returns_the_profile_value_of_an_exactly_declared_name() {
        let profile =
            "\u{feff}[video]\nsimquality = 9\n[options]\nsimquality = 3\nsnowenabled = -1\n";
        assert_eq!(
            option_value(RULES, Some(profile), "SimQuality"),
            OptionValue::Value(3)
        );
        assert_eq!(
            option_value(RULES, Some(profile), "SnowEnabled"),
            OptionValue::Value(u32::MAX)
        );
        assert_eq!(
            option_value(RULES, Some(profile), "simquality"),
            OptionValue::Undeclared
        );
        assert_eq!(
            option_value(RULES, Some(profile), "Missing"),
            OptionValue::Undeclared
        );
    }

    #[test]
    fn leaves_absent_or_ambiguous_values_unresolved() {
        assert_eq!(
            option_value(RULES, None, "SimQuality"),
            OptionValue::Unresolved
        );
        assert_eq!(
            option_value(RULES, Some("[options]\nsnowenabled = 1\n"), "SimQuality"),
            OptionValue::Unresolved
        );
        let twice = "[options]\nsimquality = 1\nSimQuality = 2\n";
        assert_eq!(
            option_value(RULES, Some(twice), "SimQuality"),
            OptionValue::Unresolved
        );
        let text = "[options]\nsimquality = high\n";
        assert_eq!(
            option_value(RULES, Some(text), "SimQuality"),
            OptionValue::Unresolved
        );
    }
}
