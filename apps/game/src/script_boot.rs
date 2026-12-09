use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use oh_formats::{s3sa, types};
use oh_scripthost::{ManagedValue, ScriptHost};
use oh_vfs::{GameInstall, Vfs};
use serde::Serialize;

use crate::process_memory::ProcessMemory;

#[derive(Serialize)]
struct StartupMemory {
    before_managed_entry: ProcessMemory,
    after_managed_return: ProcessMemory,
}

pub(crate) fn run() -> Result<()> {
    stage("read host configuration")?;
    let scratch = configured_path("OPENHOOD_BOOT_SCRATCH")?;
    let root = configured_path("OPENHOOD_GAME_DIR")?.canonicalize()?;
    let library = configured_path("OPENHOOD_NATIVE_LIBRARY")?;
    let cecil = fs::read(configured_path("OPENHOOD_MONO_CECIL")?).context("read Mono.Cecil")?;
    let compatibility =
        fs::read(configured_path("OPENHOOD_MONO_COMPAT")?).context("read oh-compat")?;
    let aliases =
        fs::read(configured_path("OPENHOOD_NATIVE_ALIASES")?).context("read native redirects")?;

    stage("mount installation VFS")?;
    let installation = GameInstall::discover(&root)?;
    let bin = root.join("Game").join("Bin");
    let sources = installation
        .sources()
        .iter()
        .filter(|source| source.path().parent() == Some(bin.as_path()))
        .cloned()
        .collect::<Vec<_>>();
    ensure!(
        !sources.is_empty(),
        "no package sources in {}",
        bin.display()
    );
    let vfs = Vfs::with_cache(sources, &scratch.join("scripts-index"))?;
    let images = vfs
        .iter_type(types::S3SA)
        .map(|resource| {
            let key = resource.tgi();
            let bytes = vfs
                .read(&resource)
                .with_context(|| format!("read S3SA {key}"))?;
            s3sa::parse(&bytes).with_context(|| format!("decode S3SA {key}"))
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        !images.is_empty(),
        "no S3SA resources found in {}",
        bin.display()
    );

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

    stage("enter managed boot")?;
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
    let result = host.invoke_static("OpenHood.Compat.BootTrace", "Run", &[]);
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
    let ManagedValue::Bytes(result) = result? else {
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
