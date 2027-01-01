//! The active option values and the unmodified device defaults are distinct.
//! Load system inputs and run the installed rules once, before serving queries.
use super::{decimal, video};
use crate::graphics_rules::{
    self,
    options::{self, Definitions},
    Value, Variables,
};
use crate::ui_frame::SceneDetailV1;
use std::{
    collections::BTreeMap,
    ffi::{c_void, OsString},
    ptr,
    sync::{Mutex, MutexGuard, OnceLock},
};

type Store = BTreeMap<(String, String), String>;

fn inputs() -> Variables {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut inputs = super::processor()
        .map_or_else(Variables::new, |cpu| graphics_rules::processor_inputs(&cpu));
    let mut put = |k: &str, v| {
        inputs.insert(k.to_owned(), Some(v));
    };
    let mut memory = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure size identifies the full buffer to the kernel.
    if unsafe { GlobalMemoryStatusEx(&mut memory) } != 0 {
        put("memory", Value::Int((memory.ullTotalPhys >> 20) as i64));
    }
    put("locale", Value::Text(crate::game_locale::configured()));
    put("osMinorVersion", Value::Int(2));
    put("os64Bit", Value::Bool(cfg!(target_pointer_width = "64")));
    put("isMac", Value::Bool(cfg!(target_os = "macos")));
    put(
        "hyperthreading",
        Value::Bool(std::arch::x86_64::__cpuid(1).edx & (1 << 28) != 0),
    );
    put("forcedCardLevel", Value::Text("0".to_owned()));
    if let Some(adapter) = video::adapter() {
        put("cardNameText", Value::Text(adapter.description.clone()));
        put(
            "driverVersion",
            Value::Text(adapter.driver.map(|n| n.to_string()).join(".")),
        );
    }
    if let Some(card) = video::card() {
        put("cardVendor", Value::Text(card.vendor.clone()));
        put("isCardFound", Value::Bool(card.name.is_some()));
        put("isCardSupported", Value::Bool(!card.unsupported));
        if let Some(label) = &card.name {
            put("cardName", Value::Text(label.clone()));
        }
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocaleInfoW(locale: u32, kind: u32, data: *mut u16, count: i32) -> i32;
    }
    let mut clock = [0u16; 2];
    // SAFETY: the current user's time-format flag is one digit and a terminator.
    if unsafe { GetLocaleInfoW(0x400, 35, clock.as_mut_ptr(), 2) } == 2 {
        put(
            "clockFormat",
            Value::Int(if clock[0] == 49 { 24 } else { 12 }),
        );
    }
    inputs
}

pub(super) struct State {
    defs: Definitions,
    current: BTreeMap<String, u32>,
    values: Store,
    /// Whether mirrors show the scene, as the options were last applied.
    reflections: bool,
    /// Whether the scene casts shadows, applied the same way.
    shadows: bool,
    /// The step of edge smoothing in samples per pixel, applied the same way.
    samples: u32,
    /// What the open lot takes over, applied the same way.
    detail: SceneDetailV1,
    error: u32,
    line: i32,
}

impl State {
    fn load() -> Self {
        let source = super::rules();
        let error;
        let mut line = -1;
        let defs = match source {
            None => {
                error = 1;
                Definitions::default()
            }
            Some(rules) => match options::parse(rules, inputs()) {
                Ok(result) => {
                    error = result.number("configParserErrorCode").unwrap_or(0) as u32;
                    result
                }
                Err(e) => {
                    error = 5;
                    line = e
                        .chain()
                        .find_map(|cause| {
                            cause
                                .to_string()
                                .strip_prefix("GraphicsRules line ")?
                                .parse()
                                .ok()
                        })
                        .unwrap_or(-1);
                    Definitions::default()
                }
            },
        };
        let mut state = Self {
            defs,
            current: BTreeMap::new(),
            values: Store::new(),
            reflections: true,
            shadows: true,
            samples: 0,
            detail: SceneDetailV1::default(),
            error,
            line,
        };
        state.initialize(source.unwrap_or_default(), super::read_profile().as_deref());
        state
    }

    fn initialize(&mut self, source: &str, profile: Option<&str>) {
        self.values.clone_from(&self.defs.properties);
        for name in super::declared_options(source) {
            let Some(spec) = self.defs.options.get(name) else {
                continue;
            };
            let saved = profile.and_then(|p| super::profile_value(p, name).ok().flatten());
            for n in saved.into_iter().chain(spec.default) {
                if spec.apply(n, &mut self.values) {
                    self.current.insert(name.to_owned(), n);
                    break;
                }
            }
        }
        self.apply();
    }

    /// The scene keeps its settings while the player only tries out options.
    pub(super) fn apply(&mut self) {
        self.reflections = self.flag("RenderReflectionsEnabled", true);
        self.shadows = self.flag("RenderShadowsEnabled", true);
        let samples = self.lookup("Config", "FSAALevel").map_or(0, decimal);
        self.samples = samples.try_into().unwrap_or(0);
        let shadow_map = self.lookup("Config", "ShadowMapSize").map_or(0, decimal);
        self.detail = SceneDetailV1 {
            shadow_map: shadow_map.try_into().unwrap_or(0),
            tree_quality: self.current.get("TreeQuality").copied().unwrap_or(0),
            post_process: self.flag("RenderPostProcessEnabled", true).into(),
        };
    }

    fn flag(&self, name: &str, default: bool) -> bool {
        match self.lookup("Config", name) {
            Some("" | "1") => true,
            Some("0") => false,
            Some(s) if s.eq_ignore_ascii_case("true") => true,
            Some(s) if s.eq_ignore_ascii_case("false") => false,
            _ => default,
        }
    }

    fn change(&mut self, name: &str, n: u32) -> bool {
        let Some(spec) = self.defs.options.get(name) else {
            return false;
        };
        if !spec.apply(n, &mut self.values) {
            return false;
        }
        self.current.insert(name.to_owned(), n);
        self.property(name, n as i32);
        true
    }

    fn property(&mut self, key: &str, value: i32) {
        self.values.insert(
            ("options".into(), key.to_ascii_lowercase()),
            value.to_string(),
        );
    }

    pub(super) fn profile_values(&self) -> BTreeMap<String, String> {
        let mut out: BTreeMap<String, String> = self
            .current
            .iter()
            .map(|(name, n)| (name.to_ascii_lowercase(), (*n as i32).to_string()))
            .collect();
        for ((group, name), value) in &self.values {
            if group == "options" {
                out.insert(name.clone(), value.clone());
            }
        }
        out.extend(super::chosen_mode());
        if let Some(id) = video::fingerprint() {
            out.insert("lastdevice".into(), id);
        }
        out
    }

    fn lookup(&self, section: &str, name: &str) -> Option<&str> {
        self.values
            .get(&(section.to_ascii_lowercase(), name.to_ascii_lowercase()))
            .map(String::as_str)
    }
}

pub(super) fn state() -> MutexGuard<'static, State> {
    static INSTANCE: OnceLock<Mutex<State>> = OnceLock::new();
    INSTANCE
        .get_or_init(|| Mutex::new(State::load()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn error() -> u32 {
    state().error
}
pub(crate) fn line() -> i32 {
    state().line
}
pub(crate) fn card_level() -> i32 {
    state().defs.number("cardLevel").unwrap_or(0)
}
pub(crate) fn recognized() -> i8 {
    i8::from(state().defs.number("isCardMatched") == Some(1))
}
pub(crate) fn config_flag(name: &str, default: bool) -> bool {
    state().flag(name, default)
}

/// The scene worker asks for each frame, so that applied options show at once.
#[no_mangle]
pub extern "system" fn oh_mirror_reflections_v1() -> i8 {
    i8::from(state().reflections)
}

/// Asked for each frame like [`oh_mirror_reflections_v1`].
#[no_mangle]
pub extern "system" fn oh_scene_shadows_v1() -> i8 {
    i8::from(state().shadows)
}

/// Asked for each frame like [`oh_mirror_reflections_v1`].
#[no_mangle]
pub extern "system" fn oh_scene_samples_v1() -> u32 {
    state().samples
}

/// Asked for each frame like [`oh_mirror_reflections_v1`].
#[no_mangle]
pub extern "system" fn oh_scene_detail_v1() -> SceneDetailV1 {
    state().detail
}

pub(crate) fn config(name: &str, default: i32) -> i32 {
    state().lookup("Config", name).map_or(default, decimal)
}

pub(crate) unsafe fn config_word(key: Option<OsString>, out: *mut c_void) -> i8 {
    let Some(name) = key.as_deref().and_then(|n| n.to_str()) else {
        return 0;
    };
    if out.is_null() {
        return 0;
    }
    let word = out.cast::<i32>();
    let default = unsafe { word.read_unaligned() };
    unsafe { word.write_unaligned(config(name, default)) };
    1
}

pub(crate) fn config_text(key: Option<OsString>, default: Option<Vec<u16>>) -> *mut c_void {
    let Some(name) = key.as_deref().and_then(|n| n.to_str()) else {
        return ptr::null_mut();
    };
    let text = state()
        .lookup("Config", name)
        .map(|s| s.encode_utf16().collect::<Vec<_>>())
        .or(default);
    text.and_then(|s| crate::resources::task_string(&s, 0u16).ok())
        .map_or(ptr::null_mut(), |p| p.cast())
}

pub(crate) unsafe fn option(key: Option<OsString>, out: *mut c_void, default: bool) -> i8 {
    let Some(name) = key.as_deref().and_then(|n| n.to_str()) else {
        return 0;
    };
    let inner = state();
    let result = if default {
        inner.defs.options.get(name).and_then(|s| s.default)
    } else {
        inner.current.get(name).copied()
    };
    let Some(value) = result else {
        return 0;
    };
    if !out.is_null() {
        unsafe { out.cast::<u32>().write_unaligned(value) };
    }
    1
}

pub(crate) fn set_option(key: Option<OsString>, value: u32) -> i8 {
    let Some(name) = key.as_deref().and_then(|n| n.to_str()) else {
        return 0;
    };
    i8::from(state().change(name, value))
}
pub(crate) fn set_property(key: Option<OsString>, value: i32) {
    if let Some(name) = key.as_deref().and_then(|n| n.to_str()) {
        state().property(name, value);
    }
}
pub(super) fn property(name: &str) -> Option<i32> {
    state().lookup("Options", name).map(decimal)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stored_setting_does_not_modify_the_default_or_unrelated_properties() {
        let rules="option Quality\nsetting 0\nprop Config Shadows 0\nsetting 1\nprop Config Shadows 1\nend\nsetOption Quality 1";
        let mut state = State {
            defs: options::parse(rules, Variables::new()).unwrap(),
            current: Default::default(),
            values: Default::default(),
            reflections: true,
            shadows: true,
            samples: 0,
            detail: SceneDetailV1::default(),
            error: 0,
            line: -1,
        };
        state.initialize(rules, Some("[Options]\nquality=0"));
        assert_eq!(state.current["Quality"], 0);
        assert_eq!(state.defs.options["Quality"].default, Some(1));
        assert_eq!(state.lookup("config", "shadows"), Some("0"));
        assert!(!state.change("quality", 1));
        assert!(!state.change("Quality", 3));
        assert!(state.change("Quality", 1));
        state.property("Custom", -5);
        assert_eq!(state.lookup("Options", "custom"), Some("-5"));
        assert_eq!(state.lookup("Config", "shadows"), Some("1"));
    }
}
