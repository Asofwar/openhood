//! Read the saved options once. Saving writes the next startup profile.
//! Applying publishes a snapshot for runtime consumers independently of save.
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::PathBuf,
    sync::{Arc, OnceLock, RwLock},
};

pub(crate) mod telemetry;

pub(super) fn directory() -> Option<PathBuf> {
    oh_assets::camera_profile::device_folder()
}

fn load() -> Option<Arc<str>> {
    oh_assets::camera_profile::saved_options().map(Arc::from)
}

fn active() -> &'static RwLock<Option<Arc<str>>> {
    static CURRENT: OnceLock<RwLock<Option<Arc<str>>>> = OnceLock::new();
    CURRENT.get_or_init(|| RwLock::new(load()))
}

pub(crate) fn read() -> Option<Arc<str>> {
    active().read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn merged(profile: &str, updates: &BTreeMap<String, String>) -> String {
    let mut lines = Vec::new();
    let mut inside = false;
    let mut inserted = false;
    let append = |lines: &mut Vec<String>| {
        for (key, value) in updates {
            if !key.is_empty()
                && !key.contains(['\n', '\r', '[', ']', '=', '\0'])
                && !value.contains(['\n', '\r', '\0'])
            {
                lines.push(format!("{key} = {value}"));
            }
        }
    };
    for line in profile.trim_start_matches('\u{feff}').lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            inside = trimmed.eq_ignore_ascii_case("[Options]");
            lines.push(line.to_owned());
            if inside && !inserted {
                append(&mut lines);
                inserted = true;
            }
        } else if !(inside
            && trimmed
                .split_once('=')
                .is_some_and(|(key, _)| updates.contains_key(&key.trim().to_ascii_lowercase())))
        {
            lines.push(line.to_owned());
        }
    }
    if !inserted {
        lines.push("[Options]".into());
        append(&mut lines);
    }
    lines.push(String::new());
    lines.join("\r\n")
}

pub(super) fn write(name: &str, data: &[u8]) -> io::Result<()> {
    let dir = directory()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing scratch directory"))?;
    fs::create_dir_all(&dir)?;
    let temp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut output = fs::File::create_new(&temp)?;
    let result = (|| {
        output.write_all(data)?;
        output.sync_all()?;
        drop(output);
        fs::rename(&temp, dir.join(name))
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub(crate) fn commit(apply: bool) {
    {
        let mut state = super::state::state();
        let data = merged(
            read().as_deref().unwrap_or_default(),
            &state.profile_values(),
        );
        let name = if apply { "Applied.ini" } else { "Options.ini" };
        if let Err(e) = write(name, data.as_bytes()) {
            eprintln!("Cannot store OpenHood device profile {name}: {e}");
        }
        if !apply {
            return;
        }
        *active().write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::from(data));
        state.apply();
    }
    // Avoid holding the device lock when visiting scene services.
    crate::saved_native_reader::apply_device_profile();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replace_all_duplicates_in_options_and_keep_foreign_groups() {
        let input="\u{feff}[Other]\nmute = 5\n[OPTIONS]\nMute=0\nresolution=123 456 60\nmute=1\n[X]\nmute=3";
        let new = merged(
            input,
            &BTreeMap::from([
                ("mute".into(), "2".into()),
                ("extra\nunsafe".into(), "7".into()),
            ]),
        );
        assert_eq!(new,"[Other]\r\nmute = 5\r\n[OPTIONS]\r\nmute = 2\r\nresolution=123 456 60\r\n[X]\r\nmute=3\r\n");
        assert_eq!(merged("", &BTreeMap::new()), "[Options]\r\n");
    }

    const SESSION: &str = "OPENHOOD_TEST_SCENE_OPTION_SESSION";

    /// One run of the game: `first` is shown at the start, then the player
    /// chooses `next` in the options window. Does nothing in an ordinary run.
    #[test]
    fn a_session_changes_an_option_of_the_scene() {
        let Ok(session) = std::env::var(SESSION) else {
            return;
        };
        let (option, settings) = session.split_once(' ').expect("an option");
        let (first, next) = settings.split_once(' ').expect("two settings");
        let [first, next] = [first, next].map(|n| n.parse::<u8>().expect("a setting"));
        let shown = || {
            use super::super::state;
            let steps = [0, 2, 4, 8];
            let smoothing = steps
                .iter()
                .position(|&n| n == state::oh_scene_samples_v1());
            let smoothing = smoothing.expect("a step of the edge smoothing") as u8;
            if option == "EdgeSmoothing" {
                return smoothing;
            }
            assert_eq!(smoothing, 0, "no edge smoothing without its option");
            let [asked, other] = match option {
                "GeneralReflections" => [
                    state::oh_mirror_reflections_v1(),
                    state::oh_scene_shadows_v1(),
                ],
                "LightingQuality" => [
                    state::oh_scene_shadows_v1(),
                    state::oh_mirror_reflections_v1(),
                ],
                _ => panic!("unknown option {option}"),
            };
            assert_eq!(other, 1, "the options do not touch each other");
            u8::from(asked != 0)
        };
        assert_eq!(shown(), first);
        let name = Some(option.into());
        assert_eq!(super::super::state::set_option(name, next.into()), 1);
        assert_eq!(shown(), first, "the option is not applied yet");
        commit(true);
        assert_eq!(shown(), next, "the option is applied");
        commit(false);
        // The picture of the next start reads what was saved here.
        let saved = oh_assets::camera_profile::saved_options().expect("the saved options");
        let value = oh_assets::camera_profile::graphics_options(&saved, "")
            .filter(|(key, _)| key.eq_ignore_ascii_case(option))
            .last()
            .map(|(_, value)| value.to_owned());
        assert_eq!(value, Some(next.to_string()));
    }

    #[test]
    fn mirrors_follow_the_applied_option_now_and_after_a_restart() -> anyhow::Result<()> {
        let property = "RenderReflectionsEnabled";
        follows_the_applied_option("GeneralReflections", property, FLAG, ["0 1", "1 0", "0 0"])
    }

    #[test]
    fn shadows_follow_the_applied_option_now_and_after_a_restart() -> anyhow::Result<()> {
        let property = "RenderShadowsEnabled";
        follows_the_applied_option("LightingQuality", property, FLAG, ["0 1", "1 0", "0 0"])
    }

    /// Off, low, medium and high with the samples that the original gives them.
    #[test]
    fn edge_smoothing_has_the_samples_of_its_applied_step() -> anyhow::Result<()> {
        let samples = &["0", "2", "4", "8"];
        let sessions = ["0 1", "1 2", "2 3", "3 0", "0 0"];
        follows_the_applied_option("EdgeSmoothing", "FSAALevel", samples, sessions)
    }

    const DETAIL_SESSION: &str = "OPENHOOD_TEST_SCENE_DETAIL_SESSION";

    /// One run of the game with the options of `DETAIL_RULES`: what the lot gets
    /// at the start, then after each accepted choice. Does nothing in an ordinary run.
    #[test]
    fn a_session_changes_the_detail_of_the_open_lot() {
        use super::super::state::{oh_scene_detail_v1, set_option};
        let Ok(session) = std::env::var(DETAIL_SESSION) else {
            return;
        };
        let shown = || {
            let detail = oh_scene_detail_v1();
            [detail.shadow_map, detail.tree_quality, detail.post_process]
        };
        let choose = |lighting: u32, trees: u32, effects: u32| {
            let before = shown();
            for (name, n) in [
                ("LightingQuality", lighting),
                ("TreeQuality", trees),
                ("VisualEffects", effects),
            ] {
                assert_eq!(set_option(Some(name.into()), n), 1);
            }
            assert_eq!(shown(), before, "the options are not applied yet");
            commit(true);
            shown()
        };
        if session == "first" {
            assert_eq!(shown(), [2048, 4, 1]);
            assert_eq!(choose(2, 1, 1), [1024, 1, 0]);
            // Only the start of the game sets the property of the bloom again.
            assert_eq!(choose(3, 3, 3), [2048, 3, 0]);
            commit(false);
        } else {
            assert_eq!(shown(), [2048, 3, 1]);
        }
    }

    /// The options of the installed rules that an open lot takes over.
    const DETAIL_RULES: &str = "set ConfigGroup Config
setProp $ConfigGroup RenderPostProcessEnabled true
option LightingQuality
setting 2
prop $ConfigGroup ShadowMapSize 1024
setting 3
prop $ConfigGroup ShadowMapSize 2048
end
option VisualEffects
setting 1
prop $ConfigGroup RenderPostProcessEnabled false
setting 3
prop $ConfigGroup SwarmQuality 3
end
option TreeQuality
setting 1
prop $ConfigGroup RenderTreeAlphaEdges false
setting 3
prop $ConfigGroup RenderTreeAlphaEdges true
setting 4
prop $ConfigGroup RenderTreeAlphaEdges true
end
setOption LightingQuality 3
setOption VisualEffects 3
setOption TreeQuality 4
";

    #[test]
    fn the_open_lot_gets_its_detail_when_the_options_are_applied() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let bin = root.path().join("Game/Bin");
        fs::create_dir_all(&bin)?;
        fs::write(bin.join("GraphicsRules.sgr"), DETAIL_RULES)?;
        for session in ["first", "second"] {
            let run = std::process::Command::new(std::env::current_exe()?)
                .args(["--exact", "--nocapture"])
                .arg("device_config::profile::tests::a_session_changes_the_detail_of_the_open_lot")
                .env(DETAIL_SESSION, session)
                .env("OPENHOOD_GAME_DIR", root.path())
                .env("OPENHOOD_USER_DIR", root.path())
                .env("OPENHOOD_BOOT_SCRATCH", root.path().join("scratch"))
                .env_remove("OPENHOOD_BOOT_SAVE")
                .output()?;
            let text = String::from_utf8_lossy(&run.stdout);
            anyhow::ensure!(
                run.status.success() && text.contains("1 passed"),
                "session {session}: {text}{}",
                String::from_utf8_lossy(&run.stderr)
            );
        }
        Ok(())
    }

    const DISPLAY_SESSION: &str = "OPENHOOD_TEST_DISPLAY_SESSION";

    /// One run of the game that starts full screen or not, saves, chooses the
    /// other mode and saves again. Does nothing in an ordinary run.
    #[test]
    fn a_session_changes_the_display_mode() -> anyhow::Result<()> {
        let Ok(session) = std::env::var(DISPLAY_SESSION) else {
            return Ok(());
        };
        let full = session == "full";
        let start = super::super::oh_start_display_v1();
        let script = session == "script";
        assert_eq!(
            (start.width != 0, start.fullscreen != 0),
            (!script, full),
            "{session}"
        );
        if script {
            return Ok(());
        }
        let file = directory().expect("a scratch folder").join("Options.ini");
        let display = || -> anyhow::Result<Vec<String>> {
            let text = fs::read_to_string(&file)?;
            let lines = text
                .lines()
                .filter(|line| line.starts_with("resolution") || line.starts_with("fullscreen"));
            let mut lines: Vec<_> = lines.map(str::to_owned).collect();
            lines.sort();
            Ok(lines)
        };
        let before = if full {
            ["fullscreen = 1", "resolution = 1280 720 60"]
        } else {
            ["fullscreen = 0", "resolution = 1024 768 0"]
        };
        commit(false);
        assert_eq!(display()?, before, "nobody chose a mode");
        crate::windows::services::set_resolution(1280, 720, 60, !full);
        commit(false);
        let after = format!("fullscreen = {}", u8::from(!full));
        assert_eq!(display()?, [after.as_str(), "resolution = 1280 720 60"]);
        Ok(())
    }

    #[test]
    fn a_saved_display_mode_is_the_first_one_of_the_next_run() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(
            root.path().join("Options.ini"),
            "[options]\nresolution = 1024 768 0\nfullscreen = 0\n",
        )?;
        for session in ["script", "window", "full"] {
            let run = std::process::Command::new(std::env::current_exe()?)
                .args(["--exact", "--nocapture"])
                .arg("device_config::profile::tests::a_session_changes_the_display_mode")
                .env(DISPLAY_SESSION, session)
                .env(
                    "OPENHOOD_LIVE_INPUT",
                    if session == "script" { "input.txt" } else { "" },
                )
                .env("OPENHOOD_GAME_DIR", root.path())
                .env("OPENHOOD_USER_DIR", root.path())
                .env("OPENHOOD_BOOT_SCRATCH", root.path().join("scratch"))
                .env_remove("OPENHOOD_BOOT_SAVE")
                .output()?;
            let text = String::from_utf8_lossy(&run.stdout);
            anyhow::ensure!(
                run.status.success() && text.contains("1 passed"),
                "session {session}: {text}{}",
                String::from_utf8_lossy(&run.stderr)
            );
        }
        Ok(())
    }

    const FLAG: &[&str] = &["false", "true"];

    /// `values` are those of the property for the settings of the option.
    fn follows_the_applied_option<const N: usize>(
        option: &str,
        property: &str,
        values: &[&str],
        sessions: [&str; N],
    ) -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let bin = root.path().join("Game/Bin");
        fs::create_dir_all(&bin)?;
        let settings = (values.iter().enumerate())
            .map(|(n, value)| format!("setting {n}\nprop $ConfigGroup {property} {value}\n"));
        let settings: String = settings.collect();
        fs::write(
            bin.join("GraphicsRules.sgr"),
            format!(
                "set ConfigGroup Config\noption {option}\n{settings}end\nsetOption {option} 1\n"
            ),
        )?;
        let options = format!("[options]\n{} = 0\n", option.to_ascii_lowercase());
        fs::write(root.path().join("Options.ini"), &options)?;
        for session in sessions {
            let run = std::process::Command::new(std::env::current_exe()?)
                .args(["--exact", "--nocapture"])
                .arg("device_config::profile::tests::a_session_changes_an_option_of_the_scene")
                .env(SESSION, format!("{option} {session}"))
                .env("OPENHOOD_GAME_DIR", root.path())
                .env("OPENHOOD_USER_DIR", root.path())
                .env("OPENHOOD_BOOT_SCRATCH", root.path().join("scratch"))
                .env_remove("OPENHOOD_BOOT_SAVE")
                .output()?;
            let text = String::from_utf8_lossy(&run.stdout);
            anyhow::ensure!(
                run.status.success() && text.contains("1 passed"),
                "session {session}: {text}{}",
                String::from_utf8_lossy(&run.stderr)
            );
        }
        // The profile of the player stays as it was.
        assert_eq!(
            fs::read_to_string(root.path().join("Options.ini"))?,
            options
        );
        Ok(())
    }
}
