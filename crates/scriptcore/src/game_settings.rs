//! Native debug options. The script result is an acknowledgement of a
//! renderer command, not a general indication that an option was applied.

use crate::ui_frame::SceneSettingsV1;
use std::{
    ffi::OsString,
    sync::{Mutex, PoisonError},
};

static SCENE: Mutex<SceneSettingsV1> = Mutex::new(SceneSettingsV1 {
    no_render: 0,
    no_fill: 0,
    style: 0,
});

fn decimal(input: &str) -> i32 {
    let input = input.trim_start();
    let negative = input.starts_with('-');
    let digits = input.strip_prefix(['-', '+']).unwrap_or(input);
    digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i32, |acc, byte| {
            let digit = i32::from(byte - b'0');
            acc.saturating_mul(10)
                .saturating_add(if negative { -digit } else { digit })
        })
}

#[derive(Debug, PartialEq)]
enum OptionValue {
    NoRender(bool),
    NoFill(bool),
    Deterministic(bool),
    Quality(i32),
}

fn parse(name: &str, value: &str) -> Option<OptionValue> {
    if value.is_empty() {
        return None;
    }
    let yes = value.eq_ignore_ascii_case("true");
    match name.to_ascii_lowercase().as_str() {
        "norender" => Some(OptionValue::NoRender(yes)),
        "rendernofill" => Some(OptionValue::NoFill(yes)),
        "deterministic" => Some(OptionValue::Deterministic(yes)),
        "screencaptureimagequality" => Some(OptionValue::Quality(decimal(value))),
        _ => None,
    }
}

pub(crate) fn set(name: Option<OsString>, value: Option<OsString>) -> i8 {
    let (Some(name), Some(value)) = (name, value) else {
        return 0;
    };
    let option = parse(&name.to_string_lossy(), &value.to_string_lossy());
    match option {
        Some(OptionValue::NoRender(enabled)) if crate::saved_frames::has_frame_producer() => {
            SCENE
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .no_render = enabled.into();
            return 1;
        }
        Some(OptionValue::NoFill(enabled)) if crate::saved_frames::has_frame_producer() => {
            SCENE.lock().unwrap_or_else(PoisonError::into_inner).no_fill = enabled.into();
            return 1;
        }
        Some(OptionValue::Deterministic(enabled)) => crate::random::set_deterministic(enabled),
        Some(OptionValue::Quality(quality)) => crate::recording::set_snapshot_quality(quality),
        _ => {}
    }
    0
}

pub(crate) fn screen_override(style: i32) {
    if (0..=3).contains(&style) {
        SCENE.lock().unwrap_or_else(PoisonError::into_inner).style = style as u32;
    }
}

/// The renderer observes all settings once at the beginning of a frame.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_scene_settings_v1() -> SceneSettingsV1 {
    *SCENE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_options_require_values_and_compare_full_names_without_case() {
        assert_eq!(parse("noRENDER", "TrUe"), Some(OptionValue::NoRender(true)));
        assert_eq!(parse("RenderNoFill", "1"), Some(OptionValue::NoFill(false)));
        assert_eq!(
            parse("Deterministic", "false"),
            Some(OptionValue::Deterministic(false))
        );
        assert_eq!(parse("NoRender", ""), None);
        assert_eq!(parse("NoRender ", "true"), None);
        assert_eq!(
            parse("ScreenCaptureImageQuality", " +81 px"),
            Some(OptionValue::Quality(81))
        );
        assert_eq!(decimal(" -9999999999999999"), i32::MIN);
        assert_eq!(decimal("unknown"), 0);
    }
}
