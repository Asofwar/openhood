//! Managed tests of `compat/oh-compat` that nothing on the native side can
//! replace. They need Mono and Mono.Cecil, so they skip without them.

use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{ensure, Context, Result};

fn reference(path: &Path) -> OsString {
    let mut argument = OsString::from("-r:");
    argument.push(path);
    argument
}

fn run(command: &mut Command) -> Result<()> {
    let output = command
        .output()
        .with_context(|| format!("run {command:?}"))?;
    ensure!(
        output.status.success(),
        "{command:?} failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

/// Fails when the bridge roots a script's queue again: an abandoned state
/// machine would then keep its driver for the whole session.
#[test]
fn the_sacs_event_bridge_lets_abandoned_queues_be_collected() -> Result<()> {
    let [Some(root), Some(cecil)] = ["OPENHOOD_MONO_DIR", "OPENHOOD_MONO_CECIL"]
        .map(|name| std::env::var_os(name).map(PathBuf::from))
    else {
        eprintln!("OPENHOOD_MONO_DIR or OPENHOOD_MONO_CECIL is unset; skipping the bridge tests");
        return Ok(());
    };
    let mono = root.join(if cfg!(windows) {
        "bin/mono.exe"
    } else {
        "bin/mono"
    });
    let mcs = root.join("lib/mono/4.5/mcs.exe");
    let compat = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../compat/oh-compat");
    let mut sources = Vec::new();
    for entry in fs::read_dir(&compat)? {
        let path = entry?.path();
        let name = path.to_string_lossy();
        if name.ends_with(".cs") && !name.ends_with("Tests.cs") {
            sources.push(path);
        }
    }
    sources.sort();

    let temp = tempfile::tempdir()?;
    fs::copy(&cecil, temp.path().join("Mono.Cecil.dll"))?;
    let library = temp.path().join("oh-compat.dll");
    let test = temp.path().join("bridge-tests.exe");
    let compile = || {
        let mut command = Command::new(&mono);
        command
            .arg(&mcs)
            .args(["-sdk:4.5", "-langversion:5", "-warnaserror"])
            .arg(reference(&cecil))
            .current_dir(temp.path());
        command
    };
    run(compile()
        .args(["-target:library", "-out:oh-compat.dll"])
        .args(&sources))?;
    run(compile()
        .arg("-out:bridge-tests.exe")
        .arg(reference(&library))
        .arg(compat.join("SacsEventBridge.Tests.cs")))?;
    run(Command::new(&mono).arg(&test))
}
