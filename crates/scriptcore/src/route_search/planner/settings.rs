//! Installation-specific route parameters. See docs/scriptcore/RoutePlannerSettings.md.

use std::{path::Path, sync::OnceLock};

use super::Unsupported;

#[derive(Clone, Copy)]
enum Value {
    Number(f32),
    Boolean(bool),
}

struct Section {
    name: String,
    fields: Vec<(String, Value)>,
}

#[derive(Default)]
struct Settings(Vec<Section>);

/// The number ends before the first unrelated character. An incomplete
/// exponent leaves the preceding mantissa intact.
fn decimal(text: &str) -> Option<f32> {
    let text = text.trim_start();
    let bytes = text.as_bytes();
    let mut end = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    while bytes.get(end).is_some_and(u8::is_ascii_digit) {
        end += 1;
    }
    if bytes.get(end) == Some(&b'.') {
        end += 1;
        while bytes.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let start = end + 1 + usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        if bytes.get(start).is_some_and(u8::is_ascii_digit) {
            end = start;
            while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                end += 1;
            }
        }
    }
    text[..end].parse::<f64>().ok().map(|value| value as f32)
}

fn value(section: &str, text: &str) -> Option<Value> {
    if section.eq_ignore_ascii_case("Config") {
        return Some(Value::Number(decimal(text).unwrap_or(0.0)));
    }
    let (kind, data) = text.split_once(':')?;
    let data = data.trim_start();
    match kind {
        "Float" => decimal(data).map(Value::Number),
        "Bool" if data.eq_ignore_ascii_case("true") => Some(Value::Boolean(true)),
        "Bool" if data.eq_ignore_ascii_case("false") => Some(Value::Boolean(false)),
        _ => None,
    }
}

impl Settings {
    fn parse(text: &str) -> Self {
        let mut sections = Vec::<Section>::new();
        for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
            if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                sections.push(Section {
                    name: name.trim().to_owned(),
                    fields: Vec::new(),
                });
            } else if let (Some(section), Some((key, raw))) =
                (sections.last_mut(), line.split_once('='))
            {
                if let Some(entry) = value(&section.name, raw.trim()) {
                    section.fields.push((key.trim().to_owned(), entry));
                }
            }
        }
        Self(sections)
    }

    fn get(&self, section: &str, key: &str) -> Option<Value> {
        self.0
            .iter()
            .rev()
            .filter(|s| s.name.eq_ignore_ascii_case(section))
            .flat_map(|s| s.fields.iter().rev())
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, value)| *value)
    }

    fn number(&self, section: &str, key: &str, default: f32) -> f32 {
        match self.get(section, key) {
            Some(Value::Number(value)) => value,
            _ => default,
        }
    }

    fn boolean(&self, section: &str, key: &str, default: bool) -> bool {
        match self.get(section, key) {
            Some(Value::Boolean(value)) => value,
            _ => default,
        }
    }
}

fn installed() -> Result<&'static Settings, Unsupported> {
    static SETTINGS: OnceLock<Result<Settings, Unsupported>> = OnceLock::new();
    SETTINGS
        .get_or_init(|| {
            let Some(root) = std::env::var_os("OPENHOOD_GAME_DIR") else {
                return Ok(Settings::default());
            };
            let path = Path::new(&root).join("Game/Bin/Sims3.ini");
            let bytes = std::fs::read(path).map_err(|_| Unsupported)?;
            Ok(Settings::parse(&String::from_utf8_lossy(&bytes)))
        })
        .as_ref()
        .map_err(|_| Unsupported)
}

pub(crate) fn number(section: &str, key: &str, default: f32) -> Result<f32, Unsupported> {
    Ok(installed()?.number(section, key, default))
}

pub(crate) fn boolean(section: &str, key: &str, default: bool) -> Result<bool, Unsupported> {
    Ok(installed()?.boolean(section, key, default))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_config_reads_a_numeric_prefix_or_zero_and_preserves_absent_defaults() {
        let settings = Settings::parse(
            "\u{feff}[Config]\r\n Speed = -.625e+1 m\r\n Bad = text\r\n Tail = +3e\r\n",
        );
        assert_eq!(settings.number("config", "SPEED", 1.), -6.25);
        assert_eq!(settings.number("Config", "Bad", 1.), 0.);
        assert_eq!(settings.number("Config", "Tail", 1.), 3.);
        assert_eq!(settings.number("Config", "Missing", 1.), 1.);
    }

    #[test]
    fn registered_parameters_match_section_key_and_exact_type() {
        let settings = Settings::parse(
            "[Routing : Lot]\nSome Key = Float: 23.75e1\nSwitch = Bool: TrUe\n\
             [Routing: Lot]\nSome Key=Float:1.5\nSwitch=Bool:FALSE\n\
             [Other]\nA=float:5\nB=Bool:1\nC=Float:broken\nD=6\n",
        );
        assert_eq!(settings.number("routing : lot", "some key", 0.), 237.5);
        assert_eq!(settings.number("Routing: Lot", "Some Key", 0.), 1.5);
        assert!(settings.boolean("Routing : Lot", "Switch", false));
        assert!(!settings.boolean("Routing: Lot", "Switch", true));
        assert!(settings.boolean("Other", "B", true));
        for key in ["A", "B", "C", "D", "E"] {
            assert_eq!(settings.number("Other", key, 9.), 9.);
        }
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and the installed routing configuration"]
    fn installed_route_parameters_are_readable() {
        assert!(std::env::var_os("OPENHOOD_GAME_DIR").is_some());
        assert!(number("Config", "Stroller_MaxIncline", f32::NAN)
            .unwrap()
            .is_finite());
        assert!(number("Config", "Stroller_MinimumPathLength", f32::NAN)
            .unwrap()
            .is_finite());
        assert!(number(
            "Routing: World Routing Tuning",
            "WR Long Distance Threshold",
            f32::NAN
        )
        .unwrap()
        .is_finite());
        let option = |fallback| {
            boolean(
                "Routing : Lot Transition Tuning",
                "Entrance Preferred Over Road",
                fallback,
            )
        };
        assert_eq!(option(false).unwrap(), option(true).unwrap());
    }
}
