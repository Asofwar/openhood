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

/// Fixtures that call into the built `oh_scriptcore`, found as `OpenHoodTaskBridge`.
const NATIVE: [&str; 10] = [
    "BootTrace.Tests.cs",
    "LegacyTask.Tests.cs",
    "LiveSims.Tests.cs",
    "OriginalScriptImports.Tests.cs",
    "PlacementValidator.Tests.cs",
    "RouteLockBridge.Tests.cs",
    "RouteQueryBridge.Tests.cs",
    "SavedTaskResume.Tests.cs",
    "UiEventBridge.Tests.cs",
    "WorldEventBridge.Tests.cs",
];

/// Compiles the bridge and runs every fixture that needs `library`, or every other one.
fn run_fixtures(library: Option<&Path>) -> Result<()> {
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
    let (mut sources, mut fixtures) = (Vec::new(), Vec::new());
    for entry in fs::read_dir(&compat)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.ends_with("Tests.cs") {
            if NATIVE.contains(&&*name) == library.is_some() {
                fixtures.push(path);
            }
        } else if name.ends_with(".cs") {
            sources.push(path);
        }
    }
    sources.sort();
    fixtures.sort();

    let temp = tempfile::tempdir()?;
    fs::copy(&cecil, temp.path().join("Mono.Cecil.dll"))?;
    if let Some(library) = library {
        fs::copy(library, temp.path().join("OpenHoodTaskBridge.dll"))?;
    }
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
    let mut failures = Vec::new();
    for fixture in &fixtures {
        // Some fixtures name their own assembly, so the output keeps this name.
        let result = run(compile()
            .args(["-out:oh-compat-tests.exe", "-r:oh-compat.dll"])
            .arg(fixture))
        .and_then(|()| {
            run(Command::new(&mono)
                .arg("oh-compat-tests.exe")
                .current_dir(temp.path()))
        });
        if let Err(error) = result {
            failures.push(format!("{}: {error:#}", fixture.display()));
        }
    }
    println!("{} fixtures, {} failed", fixtures.len(), failures.len());
    ensure!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn managed_fixtures_pass() -> Result<()> {
    run_fixtures(None)
}

#[test]
#[ignore = "requires Mono, Mono.Cecil and the built oh_scriptcore under OPENHOOD_NATIVE_LIBRARY"]
fn managed_fixtures_pass_with_the_native_library() -> Result<()> {
    let library = std::env::var_os("OPENHOOD_NATIVE_LIBRARY")
        .context("set OPENHOOD_NATIVE_LIBRARY to the built oh_scriptcore")?;
    run_fixtures(Some(Path::new(&library)))
}
