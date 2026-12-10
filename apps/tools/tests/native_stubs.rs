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
        .stdout(contains("UTFConnector was silent"));
    cargo_bin_cmd!("s3inspect")
        .arg("trace-stats")
        .arg(trace_file)
        .assert()
        .success()
        .stdout(contains("Calls: 4"))
        .stdout(contains("StreamHost_WriteStringUTF8"));
    Ok(())
}

fn path(name: &str) -> Result<OsString> {
    std::env::var_os(name).with_context(|| format!("set {name} for the installed test"))
}
