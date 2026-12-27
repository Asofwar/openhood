use std::{collections::BTreeMap, fs, path::Path, str::FromStr};

use anyhow::{ensure, Context, Result};

use super::{graphics_options, read_graphics_rules, rule_lines};

/// Reads the installed dynamic-shadow setting for the selected profile.
/// A missing profile or a selection without a shadow property leaves the caller's setting intact.
pub fn render_shadows_enabled(game: &Path, user: &Path) -> Result<Option<bool>> {
    selected_flag(game, user, "RenderShadowsEnabled")
}

/// Reads whether mirrors show the scene in the selected profile. Otherwise they
/// have only the environment probe. A missing profile leaves the caller's setting.
pub fn render_reflections_enabled(game: &Path, user: &Path) -> Result<Option<bool>> {
    selected_flag(game, user, "RenderReflectionsEnabled")
}

/// Reads whether the selected profile draws the active lot's objects with
/// their most detailed LOD at any distance (`ForceActiveLotObjectsToHighLOD`).
/// A missing profile or property leaves the caller's setting intact.
pub fn active_lot_objects_high_lod(game: &Path, user: &Path) -> Result<Option<bool>> {
    selected_flag(game, user, "ForceActiveLotObjectsToHighLOD")
}

/// Reads the camera speed, in metres per second, above which a game with one
/// detailed lot (`MaxActiveLots = 1`) keeps that lot. The profile may ask for
/// more lots and a higher speed, which only suits a renderer that shows them.
pub fn one_lot_camera_speed(game: &Path) -> Result<Option<f32>> {
    read_graphics_rules(game, SPEED, parse_one_lot_speed)
}

const SPEED: &str = "CameraSpeedThreshold";

fn parse_one_lot_speed(rules: &str) -> Result<Option<f32>> {
    parse_property(rules, SPEED, "[options]\nmaxactivelots = 1\n", "")
}

fn selected_flag(game: &Path, user: &Path, property: &str) -> Result<Option<bool>> {
    selected_property(game, user, property)
}

fn selected_property<T>(game: &Path, user: &Path, property: &str) -> Result<Option<T>>
where
    T: FromStr<Err: std::error::Error + Send + Sync + 'static>,
{
    let options = fs::read_to_string(user.join("Options.ini")).unwrap_or_default();
    let defaults = fs::read_to_string(user.join("DeviceConfig.log")).unwrap_or_default();
    if options.is_empty() && defaults.is_empty() {
        return Ok(None);
    }
    read_graphics_rules(game, property, |rules| {
        parse_property(rules, property, &options, &defaults)
    })
}

#[cfg(test)]
fn parse_shadows(rules: &str, options: &str, defaults: &str) -> Result<Option<bool>> {
    parse_property(rules, "RenderShadowsEnabled", options, defaults)
}

// Device defaults already contain the hardware choice. Only the installed
// setting numbers and their literal properties are needed here.
fn parse_property<T>(
    rules: &str,
    property: &str,
    options: &str,
    defaults: &str,
) -> Result<Option<T>>
where
    T: FromStr<Err: std::error::Error + Send + Sync + 'static>,
{
    let mut symbols = BTreeMap::new();
    let mut flag = None;
    let mut lines = rule_lines(rules);
    while let Some(line) = lines.next() {
        let mut words = line.split_whitespace();
        let option = match (words.next(), words.next()) {
            (Some("seti"), Some(symbol)) => {
                if let Some(value) = words.next().and_then(|s| s.parse::<i32>().ok()) {
                    symbols.insert(symbol, value);
                }
                continue;
            }
            (Some("option"), Some(name)) => name,
            _ => continue,
        };
        let mut settings = BTreeMap::new();
        let mut setting = None;
        let mut ended = false;
        for line in lines.by_ref() {
            let mut words = line.split_whitespace();
            match (words.next(), words.next(), words.next()) {
                (Some("end"), _, _) => {
                    ended = true;
                    break;
                }
                (Some("setting"), Some(name), _) => {
                    setting = match name.strip_prefix('$') {
                        Some(symbol) => symbols.get(symbol).copied(),
                        None => name.parse().ok(),
                    };
                    if let Some(number) = setting {
                        settings.entry(number).or_insert(None);
                    }
                }
                (Some("prop"), Some("$ConfigGroup"), Some(name)) if name == property => {
                    let number = setting.with_context(|| format!("unknown {property} setting"))?;
                    let value = words
                        .next()
                        .with_context(|| format!("missing {property} value"))?;
                    ensure!(
                        settings.insert(number, Some(value)).flatten().is_none(),
                        "duplicate {property} in {option} setting {number}"
                    );
                }
                _ => {}
            }
        }
        if !settings.values().any(Option::is_some) {
            continue;
        }
        ensure!(ended, "incomplete {option} option");
        let selected = graphics_options(options, defaults)
            .filter(|(key, _)| key.eq_ignore_ascii_case(option))
            .filter_map(|(_, value)| settings.get(&value.parse::<i32>().ok()?))
            .last();
        if let Some(Some(value)) = selected {
            flag = Some(
                value
                    .parse()
                    .with_context(|| format!("invalid {property} value"))?,
            );
        }
    }
    Ok(flag)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: &str = r#"
seti Lite 71
seti Full 83
option LightingQuality
    setting $Full
        prop $ConfigGroup RenderShadowsEnabled false
    setting $Lite
        prop $ConfigGroup RenderShadowsEnabled true // configured by the installation
end
seti Legacy 9
seti Current 8
option AdvancedRendering
    setting $Legacy
        prop $ConfigGroup RenderShadowsEnabled false
    setting $Current
        prop $ConfigGroup OtherProperty false
end
"#;
    const DEFAULTS: &str = "=== Default Options ===\nLightingQuality 83\n=== Other ===\n";

    #[test]
    fn profile_picks_installed_setting_numbers_and_preserves_prior_properties() -> Result<()> {
        let root = tempfile::tempdir()?;
        let bin = root.path().join("Game/Bin");
        let user = root.path().join("user");
        fs::create_dir_all(&user)?;
        assert_eq!(render_shadows_enabled(root.path(), &user)?, None);
        fs::create_dir_all(&bin)?;
        fs::write(bin.join("GraphicsRules.sgr"), RULES)?;
        fs::write(user.join("DeviceConfig.log"), DEFAULTS)?;
        assert_eq!(render_shadows_enabled(root.path(), &user)?, Some(false));
        fs::write(
            user.join("Options.ini"),
            "[options]\nadvancedrendering = 8\nlightingquality = 71 ; user\n",
        )?;
        assert_eq!(render_shadows_enabled(root.path(), &user)?, Some(true));
        Ok(())
    }

    #[test]
    fn last_matching_rule_wins_independently_of_profile_order() -> Result<()> {
        let profile = "AdvancedRendering=9\nLightingQuality=71";
        assert_eq!(parse_shadows(RULES, profile, "")?, Some(false));
        assert_eq!(
            parse_shadows(RULES, "LightingQuality=42", DEFAULTS)?,
            Some(false)
        );
        assert_eq!(parse_shadows(RULES, "AdvancedRendering=8", "")?, None);
        Ok(())
    }

    #[test]
    fn the_number_of_active_lots_selects_the_camera_speed_threshold() -> Result<()> {
        let rules = "
option MaxActiveLots
    setting 1
        prop $ConfigGroup MaxActiveLots 1
        prop $ConfigGroup CameraSpeedThreshold 1.5
    setting 6
        prop $ConfigGroup MaxActiveLots 6
        prop $ConfigGroup CameraSpeedThreshold 24.0
end
";
        assert_eq!(parse_one_lot_speed(rules)?, Some(1.5));
        let speed = |options| parse_property::<f32>(rules, SPEED, options, "");
        assert_eq!(speed("[options]\nmaxactivelots = 1\n")?, Some(1.5));
        assert_eq!(speed("[options]\nmaxactivelots = 6\n")?, Some(24.));
        assert_eq!(speed("[options]\nmaxactivelots = 5\n")?, None);
        Ok(())
    }

    #[test]
    fn the_reflection_setting_selects_whether_mirrors_show_the_scene() -> Result<()> {
        let rules = "
seti Off 0
seti Low 1
option GeneralReflections
    setting $Off
        prop $ConfigGroup RenderReflectionsEnabled false
    setting $Low
        prop $ConfigGroup RenderReflectionsEnabled true
end
";
        let root = tempfile::tempdir()?;
        let bin = root.path().join("Game/Bin");
        fs::create_dir_all(&bin)?;
        fs::write(bin.join("GraphicsRules.sgr"), rules)?;
        let shown = |setting: u32| {
            let options = format!("[options]\ngeneralreflections = {setting}\n");
            fs::write(root.path().join("Options.ini"), options)?;
            render_reflections_enabled(root.path(), root.path())
        };
        assert_eq!(shown(0)?, Some(false));
        assert_eq!(shown(1)?, Some(true));
        Ok(())
    }

    #[test]
    fn texture_quality_selects_the_active_lot_high_lod_flag() -> Result<()> {
        let rules = r#"
seti Low 1
seti Medium 2
option TextureQuality
    setting $Low
        prop $ConfigGroup DropTexMipsOnLoad 1
        prop $ConfigGroup ForceActiveLotObjectsToHighLOD false
    setting $Medium
        prop $ConfigGroup ForceActiveLotObjectsToHighLOD true
end
"#;
        let flag = |options| parse_property(rules, "ForceActiveLotObjectsToHighLOD", options, "");
        assert_eq!(flag("TextureQuality=1")?, Some(false));
        assert_eq!(flag("texturequality = 2")?, Some(true));
        assert_eq!(flag("TextureQuality=7")?, None);
        assert_eq!(flag("")?, None);
        let root = tempfile::tempdir()?;
        let bin = root.path().join("Game/Bin");
        fs::create_dir_all(&bin)?;
        fs::write(bin.join("GraphicsRules.sgr"), rules)?;
        fs::write(
            root.path().join("Options.ini"),
            "[options]\ntexturequality = 2\n",
        )?;
        assert_eq!(
            active_lot_objects_high_lod(root.path(), root.path())?,
            Some(true)
        );
        Ok(())
    }

    #[test]
    fn incomplete_or_invalid_selected_property_is_diagnosed() {
        let setting = "AdvancedRendering=9";
        let bad_value = RULES.replace("Enabled false", "Enabled unknown");
        assert!(parse_shadows(&bad_value, setting, "").is_err());
        assert!(parse_shadows(RULES.trim_end().trim_end_matches("end"), setting, "").is_err());
    }
}
