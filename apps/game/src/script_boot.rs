use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::{ensure, Context, Result};
use oh_scripthost::{read_legacy_install, ManagedValue, ScriptHost};
use serde::Serialize;

use crate::process_memory::ProcessMemory;
use crate::saved_scene::SavedSceneBinding;

const BOOT_TRACE: &str = "OpenHood.Compat.BootTrace";

#[derive(Serialize)]
struct StartupMemory {
    before_managed_entry: ProcessMemory,
    after_managed_return: ProcessMemory,
}

#[derive(Serialize)]
struct SavedProfileWindow {
    target_ticks: i64,
    elapsed_ticks: i64,
    elapsed_wall_ns: u128,
    before_workload: Option<ProcessMemory>,
    after_workload: Option<ProcessMemory>,
}

pub(crate) fn run() -> Result<()> {
    stage("read host configuration")?;
    let scratch = configured_path("OPENHOOD_BOOT_SCRATCH")?;
    let root = configured_path("OPENHOOD_GAME_DIR")?;
    let library = configured_path("OPENHOOD_NATIVE_LIBRARY")?;
    let cecil = fs::read(configured_path("OPENHOOD_MONO_CECIL")?).context("read Mono.Cecil")?;
    let compatibility =
        fs::read(configured_path("OPENHOOD_MONO_COMPAT")?).context("read oh-compat")?;
    let aliases =
        fs::read(configured_path("OPENHOOD_NATIVE_ALIASES")?).context("read native redirects")?;

    stage("mount installation VFS")?;
    let images = read_legacy_install(&root, Some(&scratch.join("scripts-index")))?;

    stage("load installed assemblies into Mono")?;
    let profile_path = std::env::var_os("OPENHOOD_BOOT_MONO_PROFILE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let mut host = if profile_path.is_some() {
        ScriptHost::new_profiled()?
    } else {
        ScriptHost::new()?
    };
    for module in [
        "Sims3Common",
        "Sims3Common.dll",
        "UTFConnector",
        "UTFConnector.dll",
        "OpenHoodTaskBridge",
    ] {
        host.map_native_library(module, &library)?;
    }
    let load =
        host.load_legacy_assemblies_with_native_aliases(images, &cecil, &compatibility, aliases)?;
    let imports = host.resolve_mapped_native_imports()?;
    println!(
        "Loaded {} application images and resolved {imports} native imports",
        load.application_images
    );

    let save = std::env::var_os("OPENHOOD_BOOT_SAVE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let _saved_scene = save
        .as_deref()
        .map(|save| SavedSceneBinding::attach(&library, &root, save))
        .transpose()
        .context("attach the offscreen saved-lot frame producer")?;

    stage("enter managed boot")?;
    if let Some(path) =
        std::env::var_os("OPENHOOD_BOOT_SAVED_PROFILE").filter(|value| !value.is_empty())
    {
        let mono_path =
            profile_path.context("saved profiling requires a Mono profile destination")?;
        let _save = configured_path("OPENHOOD_BOOT_SAVE")?;
        return run_saved_profile(&mut host, &library, &PathBuf::from(path), &mono_path);
    }
    if profile_path.is_some() {
        if std::env::var_os("OPENHOOD_BOOT_PROFILE").is_some_and(|value| value == "1") {
            host.attach_managed_profile_bridge(&library)?;
        }
        host.start_profile()?;
    }
    let memory = std::env::var_os("OPENHOOD_BOOT_MEMORY_PROFILE")
        .map(PathBuf::from)
        .map(|path| {
            ProcessMemory::sample()
                .context("sample process memory before managed entry")
                .map(|before| (path, before))
        })
        .transpose()?;
    let result = host.invoke_static(BOOT_TRACE, "Run", &[]);
    let memory = memory
        .map(|(path, before_managed_entry)| -> Result<_> {
            let after_managed_return =
                ProcessMemory::sample().context("sample process memory after managed return")?;
            Ok((
                path,
                StartupMemory {
                    before_managed_entry,
                    after_managed_return,
                },
            ))
        })
        .transpose();
    if let Some(path) = profile_path {
        write_profile(&path, &host.finish_profile()?)?;
    }
    if let Some((path, memory)) = memory? {
        write_profile(&path, &memory)?;
    }
    boot_result(result?)
}

fn run_saved_profile(
    host: &mut ScriptHost,
    library: &Path,
    output: &Path,
    mono: &Path,
) -> Result<()> {
    boot_result(host.invoke_static(BOOT_TRACE, "Run", &[])?)?;
    stage("verify the selected save is active and ready for live simulation")?;
    let ManagedValue::I64(target_ticks) = host
        .invoke_static(BOOT_TRACE, "PrepareSavedProfile", &[])
        .context("prepare the live saved-world profiling window")?
    else {
        anyhow::bail!("expected the 50-hour target as signed simulation ticks");
    };
    ensure!(
        target_ticks > 0,
        "saved world returned an invalid profiling target"
    );
    if std::env::var_os("OPENHOOD_BOOT_PROFILE").is_some_and(|value| value == "1") {
        host.attach_managed_profile_bridge(library)?;
    }
    let before_workload = cfg!(windows).then(ProcessMemory::sample).transpose()?;
    stage("measure 50 game hours after save activation")?;
    host.start_profile()?;
    let started = Instant::now();
    let workload = host.invoke_static(BOOT_TRACE, "RunSavedProfile", &[]);
    let elapsed_wall_ns = started.elapsed().as_nanos();
    let after_workload = cfg!(windows).then(ProcessMemory::sample).transpose();
    let profile = host.finish_profile();
    let finish = host.invoke_static(BOOT_TRACE, "FinishSavedProfile", &[]);
    let ManagedValue::I64(elapsed_ticks) = workload? else {
        anyhow::bail!("expected elapsed simulation ticks from the active save");
    };
    finish?;
    ensure!(
        elapsed_ticks >= target_ticks,
        "saved simulation ended before 50 game hours"
    );
    let window = SavedProfileWindow {
        target_ticks,
        elapsed_ticks,
        elapsed_wall_ns,
        before_workload,
        after_workload: after_workload?,
    };
    write_profile(mono, &profile?)?;
    write_profile(output, &window)?;
    Ok(())
}

fn boot_result(result: ManagedValue) -> Result<()> {
    let ManagedValue::Bytes(result) = result else {
        anyhow::bail!("expected the managed boot result as UTF-8 bytes");
    };
    if !result.is_empty() {
        anyhow::bail!("{}", String::from_utf8_lossy(&result));
    }
    Ok(())
}

fn write_profile(path: &Path, value: &impl Serialize) -> Result<()> {
    let directory = path.parent().context("locate the profile directory")?;
    let mut profile = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut profile, value)?;
    profile
        .persist_noclobber(path)
        .with_context(|| format!("publish {}", path.display()))?;
    Ok(())
}

fn stage(name: &str) -> Result<()> {
    let mut output = io::stdout().lock();
    writeln!(output, "BOOT_STAGE\t{name}")?;
    output.flush().context("flush boot stage")
}

fn configured_path(name: &str) -> Result<PathBuf> {
    std::env::var_os(name)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .with_context(|| format!("set {name}"))
}
