use std::ffi::OsString;

use anyhow::{Context, Result};
use assert_cmd::cargo::cargo_bin_cmd;
use predicates::str::contains;

#[test]
#[ignore = "requires an installed game, Mono, oh-compat and generated Rust stubs"]
fn installed_imports_bind_to_rust_and_emit_a_trace() -> Result<()> {
    let trace = tempfile::tempdir()?;
    let trace_file = trace.path().join("native.jsonl");
    cargo_bin_cmd!("s3inspect")
        .arg("native-probe")
        .arg(path("OPENHOOD_GAME_DIR")?)
        .arg("--cecil")
        .arg(path("OPENHOOD_MONO_CECIL")?)
        .arg("--compat")
        .arg(path("OPENHOOD_MONO_COMPAT")?)
        .arg("--library")
        .arg(path("OPENHOOD_NATIVE_LIBRARY")?)
        .arg("--aliases")
        .arg(path("OPENHOOD_NATIVE_ALIASES")?)
        .env("OPENHOOD_NATIVE_TRACE", &trace_file)
        .env_remove("OPENHOOD_NATIVE_TRACE_CLASS")
        .env_remove("OPENHOOD_NATIVE_TRACE_FUNCTION")
        .assert()
        .success()
        .stdout(contains("Mono resolved 1934 native import declarations"))
        .stdout(contains("the managed facade reported a stopped recorder"))
        .stdout(contains("UTFConnector was silent"));
    cargo_bin_cmd!("s3inspect")
        .arg("trace-stats")
        .arg(trace_file)
        .assert()
        .success()
        .stdout(contains("Calls: 10"))
        .stdout(contains("World_SetUpdateLightRigsImpl"))
        .stdout(contains("StreamHost_WriteStringUTF8"))
        .stdout(contains("VideoRecorder_GetSettings"))
        .stdout(contains("VideoRecorder_GetStatus"));
    Ok(())
}

fn path(name: &str) -> Result<OsString> {
    std::env::var_os(name).with_context(|| format!("set {name} for the managed probe"))
}

#[test]
#[ignore = "requires Mono, oh-compat and the native task bridge"]
fn managed_tasks_follow_clock_speed_and_pause() -> Result<()> {
    cargo_bin_cmd!("s3inspect")
        .arg("task-probe")
        .arg("--compat")
        .arg(path("OPENHOOD_MONO_COMPAT")?)
        .arg("--library")
        .arg(path("OPENHOOD_NATIVE_LIBRARY")?)
        .assert()
        .success()
        .stdout(contains("normal speed, pause, and fast speed"));
    Ok(())
}

#[test]
#[ignore = "requires an installed game, Mono, oh-compat and generated Rust stubs"]
fn installed_task_sleeps_and_resumes_on_its_worker() -> Result<()> {
    let trace = tempfile::tempdir()?;
    cargo_bin_cmd!("s3inspect")
        .arg("task-probe")
        .arg("--game-dir")
        .arg(path("OPENHOOD_GAME_DIR")?)
        .arg("--cecil")
        .arg(path("OPENHOOD_MONO_CECIL")?)
        .arg("--compat")
        .arg(path("OPENHOOD_MONO_COMPAT")?)
        .arg("--library")
        .arg(path("OPENHOOD_NATIVE_LIBRARY")?)
        .arg("--aliases")
        .arg(path("OPENHOOD_NATIVE_ALIASES")?)
        .env("OPENHOOD_NATIVE_TRACE", trace.path().join("tasks.jsonl"))
        .env_remove("OPENHOOD_NATIVE_TRACE_CLASS")
        .env_remove("OPENHOOD_NATIVE_TRACE_FUNCTION")
        .assert()
        .success()
        .stdout(contains("resumed on its original worker at tick 30"));
    Ok(())
}
