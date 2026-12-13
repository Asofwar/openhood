//! Local AOT cache on the installed assemblies. Mono initializes once per process,
//! so the test compiles in this process and checks the loader in a child process.

use std::{fs, path::PathBuf, process::Command};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::{s3sa, types};
use oh_scripthost::{
    aot::{AotCache, AotCompiler, AotLoadLog, Backend, RuntimeIdentity},
    LegacyLoadReport, ScriptHost,
};

const PHASE: &str = "OPENHOOD_AOT_TEST_PHASE";

#[test]
#[ignore = "requires the installed game, Mono with clang.exe and link.exe, and the locally built oh-compat"]
fn installed_assemblies_load_precompiled_modules() -> Result<()> {
    // A separate root: this test loads without native aliases, so its keys differ
    // from the game's and compiling them would replace the game's entries.
    let cache_root = match std::env::var_os("OPENHOOD_AOT_TEST_DIR") {
        Some(root) => PathBuf::from(root),
        None => std::env::temp_dir().join("openhood-aot-test"),
    };
    let (mut host, report, cache) = load(&cache_root)?;
    let messages = host.take_aot_messages()?;
    let log = AotLoadLog::from_messages(messages.iter().map(String::as_str));
    let images = report.aot.images.len();
    // oh-compat and seven application images.
    assert_eq!(images, 8);

    if std::env::var_os(PHASE).is_some() {
        ensure!(report.aot.is_complete(), "cache incomplete in the child");
        let loaded = log.loaded_from(&cache, &report.aot);
        println!("AOT modules loaded: {loaded} of {images}");
        for rejected in &log.rejected {
            println!("{rejected}");
        }
        ensure!(loaded == images, "Mono loaded {loaded} of {images} modules");
        return Ok(());
    }

    let mono =
        PathBuf::from(std::env::var_os("OPENHOOD_MONO_DIR").context("set OPENHOOD_MONO_DIR")?);
    let compiler = AotCompiler::discover(&fs::canonicalize(mono)?)?;
    let summary = compiler.compile(&cache, &report.aot, |event| println!("{event:?}"))?;
    println!(
        "compiled {} images in {:.1} s, failed: {:?}",
        summary.compiled.len(),
        summary.elapsed.as_secs_f64(),
        summary.failed
    );
    ensure!(summary.failed.is_empty(), "AOT failed");

    let status = Command::new(std::env::current_exe()?)
        .args([
            "--ignored",
            "--exact",
            "installed_assemblies_load_precompiled_modules",
            "--nocapture",
        ])
        .env(PHASE, "verify")
        .env("OPENHOOD_AOT_TEST_DIR", &cache_root)
        .status()?;
    ensure!(
        status.success(),
        "verification process failed with {status}"
    );
    Ok(())
}

fn load(cache_root: &std::path::Path) -> Result<(ScriptHost, LegacyLoadReport, AotCache)> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let mono =
        PathBuf::from(std::env::var_os("OPENHOOD_MONO_DIR").context("set OPENHOOD_MONO_DIR")?);
    let cecil = std::env::var_os("OPENHOOD_MONO_CECIL").context("set OPENHOOD_MONO_CECIL")?;
    let compat = std::env::var_os("OPENHOOD_MONO_COMPAT").context("set OPENHOOD_MONO_COMPAT")?;
    let bin = PathBuf::from(root).join("Game/Bin");
    let mut images = Vec::new();
    for file in ["gameplay.package", "scripts.package", "simcore.package"] {
        let package = Package::open(bin.join(file))?;
        for entry in package
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == types::S3SA)
        {
            let bytes = package.read(entry)?;
            images.push(s3sa::parse(&bytes).with_context(|| format!("{}", entry.tgi))?);
        }
    }
    let runtime = RuntimeIdentity::from_runtime_library(
        &mono.join("bin").join("mono-2.0-sgen.dll"),
        Backend::Mono,
    )?;
    let cache = AotCache::open(cache_root, runtime)?;
    let mut host = ScriptHost::new()?;
    let report = host.load_legacy_assemblies_cached(
        images,
        &fs::read(cecil)?,
        &fs::read(compat)?,
        None,
        &cache,
    )?;
    Ok((host, report, cache))
}
