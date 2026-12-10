//! Differential check of method replacements against the user's installation.
//!
//! Record inputs first: run the game boot or the P01 scenario with
//! `OPENHOOD_REPLACEMENTS=all=record` and `OPENHOOD_REPLACEMENT_LOG=<file>`.
//! This test then loads the installed assemblies with every replacement switched off,
//! replays the recorded calls through each original body and its replacement, and
//! times both sides. The log stays on the user's computer.

use std::{fs, path::PathBuf};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::{s3sa, types};
use oh_scripthost::ScriptHost;

#[test]
#[ignore = "requires the installed game, Mono, the locally built oh-compat and a record-mode log"]
fn replacements_match_original_methods_on_recorded_inputs() -> Result<()> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let bin = PathBuf::from(root).join("Game/Bin");
    let cecil = std::env::var_os("OPENHOOD_MONO_CECIL").context("set OPENHOOD_MONO_CECIL")?;
    let compat = std::env::var_os("OPENHOOD_MONO_COMPAT").context("set OPENHOOD_MONO_COMPAT")?;
    let log = PathBuf::from(
        std::env::var_os("OPENHOOD_REPLACEMENT_LOG").context("set OPENHOOD_REPLACEMENT_LOG")?,
    );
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
    host.set_method_replacements(Some("all=off".to_owned()));
    let report = host.load_legacy_assemblies(images, &fs::read(cecil)?, &fs::read(compat)?)?;
    println!("Installed {} method replacements.", report.replaced_methods);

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
