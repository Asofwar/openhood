//! Read the declarations and active assignments in the same pass that
//! evaluates control flow. Keep only owned results; source text stays local.
use super::{evaluate, run_with, Variables};
use anyhow::{Context, Result};
use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub(crate) struct Definitions {
    pub variables: Variables,
    pub options: BTreeMap<String, OptionSpec>,
    pub properties: BTreeMap<(String, String), String>,
}

#[derive(Debug, Default)]
pub(crate) struct OptionSpec {
    pub default: Option<u32>,
    integer: bool,
    choices: BTreeMap<u32, Vec<Property>>,
}
#[derive(Debug)]
struct Property {
    key: (String, String),
    value: String,
}

impl OptionSpec {
    pub fn apply(&self, n: u32, into: &mut BTreeMap<(String, String), String>) -> bool {
        if self.integer {
            if let Some(property) = self.choices.get(&0).and_then(|p| p.first()) {
                into.insert(property.key.clone(), (n as i32).to_string());
            }
            return true;
        }
        let Some(props) = self.choices.get(&n) else {
            return false;
        };
        for prop in props {
            into.insert(prop.key.clone(), prop.value.clone());
        }
        true
    }
}

fn field<'a>(text: &'a str, label: &str) -> Result<(&'a str, &'a str)> {
    let (word, rest) = text
        .split_once(char::is_whitespace)
        .with_context(|| format!("missing {label}"))?;
    Ok((word, rest.trim_start()))
}

fn property(text: &str, vars: &Variables) -> Result<Option<Property>> {
    let (section, tail) = field(text, "property key")?;
    let (key, value) = field(tail, "property value")?;
    let section = if section.starts_with('$') {
        let Some(value) = evaluate(section, vars)? else {
            return Ok(None);
        };
        value.text()
    } else {
        section.to_owned()
    };
    let value = if value.starts_with(['"', '$']) || matches!(value, "true" | "false") {
        let Some(x) = evaluate(value, vars)? else {
            return Ok(None);
        };
        x.text()
    } else {
        value.to_owned()
    };
    Ok(Some(Property {
        key: (section.to_ascii_lowercase(), key.to_ascii_lowercase()),
        value,
    }))
}

pub(crate) fn parse(text: &str, inputs: Variables) -> Result<Definitions> {
    let mut result = Definitions::default();
    let mut current = None::<String>;
    let mut setting = Some(0);
    result.variables = run_with(text, inputs, |word, rest, vars, unknown| {
        match word {
            "option" => {
                current = Some(rest.to_owned());
                result.options.entry(rest.to_owned()).or_default();
                setting = Some(0);
            }
            "end" => {
                current = None;
            }
            "integer" | "setting" | "prop" => {
                let name = current.as_ref().context("option block missing")?;
                let spec = result.options.get_mut(name).context("option missing")?;
                if word == "integer" {
                    spec.integer = true;
                    setting = Some(0);
                } else if word == "setting" {
                    setting = evaluate(rest, vars)?
                        .and_then(|x| x.integer())
                        .map(|v| v as u32);
                    if let Some(n) = setting {
                        spec.choices.entry(n).or_default();
                    }
                } else if !unknown {
                    if let (Some(n), Some(value)) = (setting, property(rest, vars)?) {
                        spec.choices.entry(n).or_default().push(value);
                    }
                }
            }
            "setOption" => {
                let (key, expr) = field(rest, "option value")?;
                let value = if unknown {
                    None
                } else {
                    evaluate(expr, vars)?
                        .and_then(|x| x.integer())
                        .map(|v| v as u32)
                };
                result.options.entry(key.to_owned()).or_default().default = value;
            }
            "setProp" => {
                if let Some(p) = property(rest, vars)? {
                    if unknown {
                        result.properties.remove(&p.key);
                    } else {
                        result.properties.insert(p.key, p.value);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(result)
}

impl Definitions {
    pub fn number(&self, key: &str) -> Option<i32> {
        self.variables
            .get(key)?
            .as_ref()?
            .integer()
            .map(|v| v as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Value;
    use super::*;
    #[test]
    fn defaults_are_distinct_from_applied_settings_and_integer_properties() {
        let rules = r#"set section Example
seti first 1
option Detail
setting 0
prop $section Enabled false
setting $first
prop $section Enabled true
prop $section Description "multiple words"
end
option Amount
integer 50
prop $section Value 0
end
if versionLessThan("1.2.3.10","1.2.4.0")
setOption Detail $first
else
setOption Detail 0
endif
setOption Amount 4
setProp $section Initial 7"#;
        let set = parse(rules, Variables::default()).unwrap();
        let key = |name: &str| ("example".to_owned(), name.to_owned());
        assert_eq!(set.options["Detail"].default, Some(1));
        let mut out = set.properties;
        assert!(set.options["Detail"].apply(1, &mut out));
        assert!(set.options["Amount"].apply(9, &mut out));
        assert_eq!(out[&key("initial")], "7");
        assert_eq!(out[&key("value")], "9");
        assert_eq!(out[&key("enabled")], "1");
        assert_eq!(out[&key("description")], "multiple words");
        assert!(!set.options["Detail"].apply(2, &mut out));
        assert!(set.options["Detail"].apply(0, &mut out));
        assert_eq!(set.options["Detail"].default, Some(1));
        assert_eq!(out[&key("enabled")], "0");
    }

    #[test]
    fn versions_compare_whole_components() {
        for (a, b, answer) in [
            ("4.12", "4.9", false),
            ("4.2", "4.2.0", false),
            ("4.2", "4.2.1", true),
        ] {
            let expr = format!(r#"versionLessThan("{a}","{b}")"#);
            assert_eq!(
                evaluate(&expr, &Variables::new()).unwrap(),
                Some(Value::Bool(answer))
            );
        }
    }
}
