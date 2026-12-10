//! Differential check of method replacements against the user's installation.
//!
//! Loads the installed assemblies with every replacement switched off and compares the
//! scoring function registry built by the original and the replacement. With
//! `OPENHOOD_REPLACEMENT_LOG` pointing at a log recorded by a game run with
//! `OPENHOOD_REPLACEMENTS=all=record`, it also replays each recorded call through the
//! original body and the replacement and times both sides. The log stays on the
//! user's computer.

use std::{fs, path::PathBuf};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::{s3sa, types};
use oh_scripthost::{ManagedValue, ScriptHost};

/// Mono lives once per process, so one test loads the installation and runs every check.
/// Set `OPENHOOD_NATIVE_LIBRARY` and `OPENHOOD_NATIVE_ALIASES` when the game's static
/// initializers need the native bridge.
#[test]
#[ignore = "requires the installed game, Mono and the locally built oh-compat"]
fn replacements_match_original_methods() -> Result<()> {
    let (mut host, report) = load_installed("all=off")?;
    println!(
        "Installed {} method replacements; rewriting took {:?}.",
        report.replaced_methods, report.replacement_rewrite
    );

    let result = host.invoke_static(
        "OpenHood.Compat.Replacements.ScoringFunctionsCheck",
        "Run",
        &[],
    )?;
    let ManagedValue::Bytes(result) = result else {
        anyhow::bail!("expected a UTF-8 report");
    };
    let scoring = String::from_utf8(result)?;
    println!("scoring-functions\n{scoring}");
    println!("{}", host.method_replacement_diagnostics()?);
    ensure!(
        scoring.starts_with("match\n"),
        "scoring function registries differ"
    );

    let Some(log) = std::env::var_os("OPENHOOD_REPLACEMENT_LOG") else {
        println!("OPENHOOD_REPLACEMENT_LOG is not set: recorded calls were not replayed.");
        return Ok(());
    };
    let log = PathBuf::from(log);
    let replay = host.replay_method_replacements(&log)?;
    println!("id\treplayed\tmismatches\tskipped\n{replay}");
    let mut replayed = 0;
    for line in replay.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        ensure!(
            fields[2] == "0",
            "replacement differs from the original: {line}"
        );
        replayed += fields[1].parse::<u64>()?;
    }
    ensure!(replayed > 0, "the log has no replayable calls");

    let bench = host.bench_method_replacements(&log)?;
    println!("id\tcalls\trounds\toriginal ns\treplacement ns\tspeedup\n{bench}");
    Ok(())
}

fn load_installed(configuration: &str) -> Result<(ScriptHost, oh_scripthost::LegacyLoadReport)> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let bin = PathBuf::from(root).join("Game/Bin");
    let cecil = std::env::var_os("OPENHOOD_MONO_CECIL").context("set OPENHOOD_MONO_CECIL")?;
    let compat = std::env::var_os("OPENHOOD_MONO_COMPAT").context("set OPENHOOD_MONO_COMPAT")?;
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

    let mut host = ScriptHost::new()?;
    host.set_method_replacements(Some(configuration.to_owned()));
    let native = std::env::var_os("OPENHOOD_NATIVE_LIBRARY");
    let aliases = std::env::var_os("OPENHOOD_NATIVE_ALIASES");
    let report = match (native, aliases) {
        (Some(library), Some(aliases)) => {
            for module in [
                "Sims3Common",
                "Sims3Common.dll",
                "UTFConnector",
                "UTFConnector.dll",
                "OpenHoodTaskBridge",
            ] {
                host.map_native_library(module, std::path::Path::new(&library))?;
            }
            let report = host.load_legacy_assemblies_with_native_aliases(
                images,
                &fs::read(cecil)?,
                &fs::read(compat)?,
                fs::read(aliases)?,
            )?;
            host.resolve_mapped_native_imports()?;
            report
        }
        _ => host.load_legacy_assemblies(images, &fs::read(cecil)?, &fs::read(compat)?)?,
    };
    Ok((host, report))
}
