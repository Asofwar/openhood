//! Device options declared by the graphics rules and stored in the user's profile.
//!
//! The rules are described in `docs/scriptcore/DeviceConfig.md`.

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

/// Outcome of reading one option.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum OptionValue {
    /// The rules do not declare the name.
    Undeclared,
    /// The stored profile value.
    Value(u32),
    /// The value would come from the rules' defaults, which are not evaluated.
    Unresolved,
}

/// The single `[options]` entry of `Options.ini` whose key matches without regard to case.
fn profile_value(profile: &str, name: &str) -> Result<Option<u32>, ()> {
    let profile = profile.strip_prefix('\u{feff}').unwrap_or(profile);
    let mut in_options = false;
    let mut value = None;
    for line in profile.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_options = line.eq_ignore_ascii_case("[options]");
            continue;
        }
        let Some((key, text)) = line.split_once('=') else {
            continue;
        };
        if !in_options || !key.trim().eq_ignore_ascii_case(name) {
            continue;
        }
        let parsed = text.trim().parse::<i64>().map_err(|_| ())?;
        let parsed = u32::try_from(parsed)
            .or_else(|_| i32::try_from(parsed).map(|signed| signed as u32))
            .map_err(|_| ())?;
        if value.replace(parsed).is_some() {
            return Err(());
        }
    }
    Ok(value)
}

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

#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn get_option(
    name: Option<std::ffi::OsString>,
    value: *mut core::ffi::c_void,
) -> i8 {
    use std::sync::OnceLock;

    const ENTRY: &str = "DeviceConfig_GetOption";
    static RULES: OnceLock<Option<String>> = OnceLock::new();
    let rules = RULES.get_or_init(|| {
        let game = std::env::var_os("OPENHOOD_GAME_DIR")?;
        let path = std::path::Path::new(&game).join("Game/Bin/GraphicsRules.sgr");
        let bytes = std::fs::read(path).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    });
    let (Some(rules), Some(name)) = (rules.as_deref(), name.and_then(|n| n.into_string().ok()))
    else {
        crate::saved_native_reader::record_unimplemented(ENTRY);
        return 0;
    };
    let profile = std::env::var_os("OPENHOOD_USER_DIR")
        .and_then(|dir| std::fs::read(std::path::Path::new(&dir).join("Options.ini")).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    match option_value(rules, profile.as_deref(), &name) {
        OptionValue::Undeclared => 0,
        OptionValue::Value(stored) => {
            if let Some(out) = unsafe { value.cast::<u32>().as_mut() } {
                *out = stored;
            }
            1
        }
        OptionValue::Unresolved => {
            crate::saved_native_reader::record_unimplemented(ENTRY);
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: &str = "seti cardLevel 1\noption SimQuality\n  setOption x 1\n\toption   SnowEnabled \n# option Hidden\n";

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
