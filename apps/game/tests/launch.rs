use std::{fs, process::Command};

#[test]
fn game_executable_exposes_new_game_and_load_options() -> std::io::Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .arg("--help")
        .output()?;
    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(help.contains("--load"));
    assert!(help.contains("--tuning-install"));
    Ok(())
}

#[test]
fn game_rejects_incompatible_startup_options() -> std::io::Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .args(["--load", "household.ohs", "--tuning-install", "game"])
        .output()?;
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("--load") && error.contains("--tuning-install"));
    Ok(())
}

#[test]
fn render_profiling_rejects_the_managed_boot_mode() -> std::io::Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .args(["--render-profile", "--script-boot-trace"])
        .output()?;
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("--render-profile") && error.contains("--script-boot-trace"));
    Ok(())
}

#[cfg(not(feature = "render-tracy"))]
#[test]
fn render_profiling_reports_the_required_build_feature() -> std::io::Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .arg("--render-profile")
        .output()?;
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--features render-tracy"));
    Ok(())
}

#[test]
fn game_exposes_the_authored_neighborhood_and_checks_edit_arguments() -> std::io::Result<()> {
    let game = env!("CARGO_BIN_EXE_openhood");
    let help = Command::new(game).arg("--help").output()?;
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("--city"));
    let invalid = Command::new(game)
        .args(["--city-edits", "edits"])
        .output()?;
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("--city"));
    Ok(())
}

#[test]
fn a_start_without_arguments_opens_the_main_menu_of_a_known_installation() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let scratch = temp.path().join("scratch");
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .env("OPENHOOD_GAME_DIR", temp.path())
        .env("OPENHOOD_BOOT_SCRATCH", &scratch)
        // A world in the environment is for the starts with an argument.
        .env("OPENHOOD_BOOT_WORLD", "Sunset Valley.world")
        .env_remove("OPENHOOD_NATIVE_LIBRARY")
        .output()?;
    assert!(!output.status.success(), "{output:?}");
    let started = String::from_utf8_lossy(&output.stdout);
    assert!(started.contains("GAME_PROCESS\t1\tMenu"), "{started}");
    assert!(!started.contains("GAME_PROCESS\t2"), "{started}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("set OPENHOOD_NATIVE_LIBRARY"), "{error}");
    assert!(error.contains("the game process ended with"), "{error}");
    assert!(scratch.is_dir());
    Ok(())
}

#[test]
fn script_boot_reports_configuration_failure_without_opening_the_game() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let directory = temp.path().join("boot");
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .args(["--script-boot-trace", "--script-boot-output"])
        .arg(&directory)
        .env_remove("OPENHOOD_GAME_DIR")
        .output()?;
    assert!(output.status.success(), "{output:?}");
    let report = fs::read_to_string(directory.join("report.md"))?;
    assert!(report.contains("read host configuration"));
    assert!(report.contains("set OPENHOOD_GAME_DIR"));
    assert!(report.contains("Native calls recorded: 0."));
    assert_eq!(fs::metadata(directory.join("native.jsonl"))?.len(), 0);
    assert_eq!(fs::read_dir(directory)?.count(), 2);
    Ok(())
}

#[test]
fn requested_mono_profile_fails_when_the_child_writes_no_snapshot() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let directory = temp.path().join("boot");
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .args([
            "--script-boot-trace",
            "--script-boot-mono-profile",
            "--script-boot-output",
        ])
        .arg(&directory)
        .env_remove("OPENHOOD_GAME_DIR")
        .output()?;
    assert!(!output.status.success());
    let report = fs::read_to_string(directory.join("report.md"))?;
    assert!(report.contains("set OPENHOOD_GAME_DIR"));
    assert!(report.contains("Native argument tracing disabled for profiling."));
    assert!(!directory.join("native.jsonl").exists());
    assert!(!directory.join("mono-profile.json").exists());
    assert!(!directory.join("process-memory.json").exists());
    Ok(())
}

#[test]
fn script_boot_rejects_a_save_path_as_a_world_selection() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let directory = temp.path().join("boot");
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .args([
            "--script-boot-trace",
            "--script-boot-world",
            "Family.sims3",
            "--script-boot-output",
        ])
        .arg(&directory)
        .output()?;
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("expected a .world selection"));
    assert!(!directory.exists());
    Ok(())
}

#[test]
fn script_boot_save_requires_trace_and_an_absolute_slot_path() -> anyhow::Result<()> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_openhood"));
    command.args(["--script-boot-save", "Family.sims3"]);
    let without_trace = command.output()?;
    assert!(!without_trace.status.success());
    assert!(String::from_utf8_lossy(&without_trace.stderr).contains("--script-boot-trace"));

    let relative = command.arg("--script-boot-trace").output()?;
    assert!(!relative.status.success());
    assert!(String::from_utf8_lossy(&relative.stderr).contains("absolute path"));

    let with_world = command
        .args(["--script-boot-world", "Sunset Valley.world"])
        .output()?;
    assert!(!with_world.status.success());
    let error = String::from_utf8_lossy(&with_world.stderr);
    assert!(error.contains("--script-boot-save") && error.contains("--script-boot-world"));
    Ok(())
}

#[test]
fn script_boot_save_returns_child_failure_and_keeps_the_report() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let directory = temp.path().join("boot");
    let slot = temp.path().join("Family.sims3");
    fs::create_dir(&slot)?;
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .args(["--script-boot-trace", "--script-boot-save"])
        .arg(slot)
        .arg("--script-boot-output")
        .arg(&directory)
        .env_remove("OPENHOOD_GAME_DIR")
        .output()?;
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("managed save boot failed"));
    let report = fs::read_to_string(directory.join("report.md"))?;
    assert!(report.contains("Child failed") && report.contains("read host configuration"));
    Ok(())
}

#[test]
fn live_window_cannot_bypass_failed_save_activation() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let slot = temp.path().join("Family.sims3");
    fs::create_dir(&slot)?;
    for profile in [false, true] {
        let directory = temp.path().join(if profile { "profile" } else { "live" });
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_openhood"));
        if profile {
            cmd.arg("--script-boot-saved-profile");
        }
        let output = cmd
            .args([
                "--script-boot-live",
                "--script-boot-trace",
                "--script-boot-save",
            ])
            .arg(&slot)
            .arg("--script-boot-output")
            .arg(&directory)
            .env_remove("OPENHOOD_GAME_DIR")
            .env("OPENHOOD_LIVE_NO_DIALOGS", if profile { "1" } else { "" })
            .output()?;
        assert!(!output.status.success());
        let report = fs::read_to_string(directory.join("report.md"))?;
        assert!(report.contains("set OPENHOOD_GAME_DIR"));
        let stages = fs::read_to_string(directory.join("live-stages.log"))?;
        assert!(stages.contains("read host configuration"));
        for text in [&report, &stages] {
            assert_eq!(text.contains("OPENHOOD_LIVE_NO_DIALOGS=1: "), profile);
        }
        assert!(!stages.contains("Live simulation"));
        assert!(!report.contains("live frame"));
        assert_eq!(
            report.contains("No completed 50-hour profiling window."),
            profile
        );
        assert!(!directory.join("saved-profile.json").exists());
        assert!(!directory.join("mono-profile.json").exists());
    }
    Ok(())
}

#[test]
fn saved_profile_keeps_the_load_error_and_writes_no_capture() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let directory = temp.path().join("profile");
    let slot = temp.path().join("Family.sims3");
    fs::create_dir(&slot)?;
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .args(["--script-boot-trace", "--script-boot-save"])
        .arg(slot)
        .arg("--script-boot-saved-profile")
        .arg("--script-boot-output")
        .arg(&directory)
        .env_remove("OPENHOOD_GAME_DIR")
        .output()?;
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("set OPENHOOD_GAME_DIR"));
    let report = fs::read_to_string(directory.join("report.md"))?;
    assert!(report.contains("No completed 50-hour profiling window."));
    assert!(report.contains("SimulatorRandomSeed: 1"));
    assert!(!directory.join("saved-profile.json").exists());
    assert!(!directory.join("mono-profile.json").exists());
    assert!(!directory.join("native.jsonl").exists());
    Ok(())
}

#[test]
#[ignore = "requires an installed game, Mono, oh-compat and generated Rust stubs"]
fn installed_boot_reaches_original_gameflow_and_post_init() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let directory = temp.path().join("boot");
    let inherited_memory = temp.path().join("inherited-memory.json");
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .args(["--script-boot-trace", "--script-boot-output"])
        .arg(&directory)
        .env("OPENHOOD_BOOT_MEMORY_PROFILE", &inherited_memory)
        .output()?;
    assert!(output.status.success(), "{output:?}");
    let trace = fs::read_to_string(directory.join("native.jsonl"))?;
    let calls = trace
        .lines()
        .map(serde_json::from_str::<oh_scriptcore::TraceEvent>)
        .collect::<Result<Vec<_>, _>>()?;
    let index = |class: &str, function: &str| {
        calls
            .iter()
            .position(|event| event.class == class && event.function == function)
            .unwrap_or_else(|| panic!("{class}.{function} was not in the boot trace"))
    };
    let gameflow = index(
        "ScriptCore.CameraController",
        "Camera_RegisterCallbackMethod",
    );
    let post_init = index("ScriptCore.UIManager", "UIManager_InitUIHierarchyImpl");
    assert!(gameflow < post_init);
    let report = fs::read_to_string(directory.join("report.md"))?;
    assert!(report.contains("## Most frequent native calls"));
    assert!(report.contains("## First native calls"));
    assert!(!directory.join("process-memory.json").exists());
    assert!(!inherited_memory.exists());
    Ok(())
}

#[test]
#[ignore = "requires the Steam installation, Mono, oh-compat and generated Rust stubs"]
fn installed_boot_indexes_the_world_requested_by_original_scripts() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let directory = temp.path().join("boot");
    let world = "Sunset Valley.world";
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .args([
            "--script-boot-trace",
            "--script-boot-world",
            world,
            "--script-boot-output",
        ])
        .arg(&directory)
        .output()?;
    assert!(output.status.success(), "{output:?}");
    let report = fs::read_to_string(directory.join("report.md"))?;
    assert!(report.contains("Child completed."), "{report}");
    assert!(report.contains("Indexed installed world Sunset Valley.world"));
    assert!(report.contains("6766 resources, 92 lot locations, 92 lot descriptions"));

    let trace = fs::read_to_string(directory.join("native.jsonl"))?;
    let events = trace
        .lines()
        .map(serde_json::from_str::<oh_scriptcore::TraceEvent>)
        .collect::<Result<Vec<_>, _>>()?;
    let transition = events
        .iter()
        .find(|event| {
            event.class == "ScriptCore.GameUtils"
                && event.function == "GameUtils_TransitionToLoadWorldImpl"
        })
        .expect("expected the original code to request world loading");
    assert_eq!(transition.arguments, [serde_json::Value::from(world)]);
    Ok(())
}

#[test]
#[ignore = "requires the Steam installation, Mono, oh-compat and generated Rust stubs"]
fn installed_boot_exports_mono_profile() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let directory = temp.path().join("boot");
    let inherited_trace = temp.path().join("inherited-native.jsonl");
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .args([
            "--script-boot-trace",
            "--script-boot-mono-profile",
            "--script-boot-world",
            "Sunset Valley.world",
            "--script-boot-output",
        ])
        .arg(&directory)
        .env("OPENHOOD_NATIVE_TRACE", &inherited_trace)
        .output()?;
    assert!(output.status.success(), "{output:?}");
    let report = fs::read_to_string(directory.join("report.md"))?;
    assert!(report.contains("Child completed."));
    assert!(report.contains("Indexed installed world Sunset Valley.world"));
    assert!(!directory.join("native.jsonl").exists());
    assert!(!inherited_trace.exists());
    let memory: serde_json::Value =
        serde_json::from_reader(fs::File::open(directory.join("process-memory.json"))?)?;
    let peaks = ["before_managed_entry", "after_managed_return"].map(|key| {
        let sample = &memory[key];
        let resident = sample["working_set_bytes"].as_u64().unwrap_or_default();
        let peak = sample["peak_working_set_bytes"]
            .as_u64()
            .unwrap_or_default();
        assert!(resident > 0 && peak >= resident, "{sample}");
        assert!(sample["private_commit_bytes"].as_u64().unwrap_or_default() > 0);
        peak
    });
    assert!(peaks[1] >= peaks[0]);

    let snapshot: serde_json::Value =
        serde_json::from_reader(fs::File::open(directory.join("mono-profile.json"))?)?;
    let methods = snapshot["methods"].as_array().expect("profile method rows");
    assert!(methods.iter().any(|row| {
        row["assembly"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case("ScriptCore"))
            && row["completed_calls"].as_u64().unwrap_or_default() > 0
            && row["inclusive_elapsed_ns"].as_u64().unwrap_or_default() > 0
    }));
    assert!(
        snapshot["allocations"]["bytes"]
            .as_u64()
            .unwrap_or_default()
            > 0
    );
    assert_eq!(
        snapshot["capture"]["discarded_events_after_capacity"].as_u64(),
        Some(0),
        "startup profile exceeded its capture capacity"
    );
    assert!(snapshot["gc_by_generation"]
        .as_object()
        .expect("profile GC rows")
        .values()
        .any(|row| row["completed_pauses"].as_u64().unwrap_or_default() > 0));
    assert_eq!(
        snapshot["capture"]["discarded_gc_events_after_capacity"].as_u64(),
        Some(0),
        "startup profile exceeded its GC capture capacity"
    );
    Ok(())
}
