//! Launcher and patch requests are addressed to the application. No process
//! is started by loading a save, restoring a snapshot, or attaching a provider.
use super::*;

#[derive(Default)]
pub(super) struct Launcher {
    ui_ready: bool,
    suppress_patch: bool,
    browser: Option<String>,
}

fn url(base: Option<&str>, path: &str) -> String {
    if let Some(base) = base {
        format!("{base}/{path}")
    } else {
        path.to_owned()
    }
}
pub(crate) fn browser(value: Option<Vec<u16>>, crossroads: bool) {
    let Some(units) = value else {
        return;
    };
    let path = String::from_utf16_lossy(&units);
    let target = {
        let mut s = lock();
        let base = crossroads.then(|| s.report.as_ref().map_or("", |r| r.crossroads_url.as_str()));
        let target = url(base, &path);
        s.launcher.browser = Some(target.clone());
        target
    };
    dispatch("browser_url", json!([target]));
}

/// Navigation is a request to a registered application provider. An
/// absent browser, an unknown control and a rejected request all fail.
/// A request never starts a browser or authorizes an account action here.
pub(crate) fn browser_command(command: u32) -> i32 {
    if !matches!(command, 0x02e9_0000..=0x02e9_0010 | 0x02e9_0016..=0x02e9_001a | 0x0dc8_a3ef | 0x0ff5_232a)
    {
        return 0;
    }
    let url = lock().launcher.browser.clone();
    let route = if command == 0x0ff5_232a {
        "external_browser_command"
    } else {
        "browser_command"
    };
    i32::from(dispatch(route, json!([command, url])) == Some(0))
}
pub(crate) fn manifest() -> i32 {
    i32::from(dispatch("store_manifest", json!([])) == Some(0))
}
pub(crate) fn pipe(pipe: i32, message: i32, data: Option<Vec<u16>>) -> i8 {
    let value = data.as_deref().map(String::from_utf16_lossy);
    i8::from(dispatch("launcher_message", json!([pipe, message, value])) == Some(0))
}
pub(crate) fn launch(auth: i32) {
    let authenticated = auth as u8 != 0;
    let running = lock().report.as_ref().is_some_and(|r| r.launcher_running);
    if !running {
        dispatch("start_launcher", json!([authenticated]));
    }
    if authenticated {
        pipe(1, 4, Some(Vec::new()));
    }
}

pub(crate) fn proxy(key: i32) -> *const u16 {
    let action = {
        let mut state = lock();
        match key {
            0 => {
                let persona = state.report.as_ref().map_or("", |r| r.persona.as_str());
                return wide(&persona.encode_utf16().collect::<Vec<_>>()) as *const u16;
            }
            1 if !state.launcher.suppress_patch
                && state
                    .report
                    .as_ref()
                    .is_some_and(|r| r.patch_available && !r.patch_ignored) =>
            {
                Some("apply_patch")
            }
            2 => {
                state.launcher.suppress_patch = false;
                Some("check_patch")
            }
            3 => {
                state.launcher.suppress_patch = true;
                Some("ignore_patch")
            }
            4 => Some("registration_complete"),
            5 => {
                state.launcher.ui_ready = true;
                Some("ui_ready")
            }
            _ => None,
        }
    };
    if let Some(op) = action {
        dispatch(op, json!([]));
    }
    wide(&[]) as *const u16
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_browser_commands_do_not_reach_the_service() {
        assert_eq!(browser_command(0), 0);
        assert_eq!(browser_command(0x02e9_0015), 0);
    }
    #[test]
    fn only_service_relative_urls_gain_the_prefix() {
        assert_eq!(url(None, "a/b"), "a/b");
        assert_eq!(url(Some("root"), "a/b"), "root/a/b");
        assert_eq!(url(Some("root/"), "/a"), "root///a");
    }
}
