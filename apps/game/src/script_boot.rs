use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use oh_formats::{s3sa, types};
use oh_scripthost::{aot::AotCache, LegacyLoadReport, ManagedValue, ScriptHost};
use oh_vfs::{GameInstall, Vfs};

pub(crate) fn run() -> Result<()> {
    stage("read host configuration")?;
    let scratch = configured_path("OPENHOOD_BOOT_SCRATCH")?;
    let (mut host, load, cache) = load_host(&scratch, true)?;
    if let Some(cache) = &cache {
        crate::aot::report_load(&mut host, cache, &load.aot)?;
    }

    stage("enter managed boot")?;
    let result = host.invoke_static("OpenHood.Compat.BootTrace", "Run", &[])?;
    let ManagedValue::Bytes(result) = result else {
        anyhow::bail!("expected the managed boot result as UTF-8 bytes");
    };
    if !result.is_empty() {
        anyhow::bail!("{}", String::from_utf8_lossy(&result));
    }
    Ok(())
}

/// Reads the installed assemblies and registers them with Mono, naming them after
/// their entries in the local AOT cache when `aot` is set and the cache is enabled.
pub(crate) fn load_host(
    scratch: &Path,
    aot: bool,
) -> Result<(ScriptHost, LegacyLoadReport, Option<AotCache>)> {
    let root = configured_path("OPENHOOD_GAME_DIR")?.canonicalize()?;
    let library = configured_path("OPENHOOD_NATIVE_LIBRARY")?;
    let cecil = fs::read(configured_path("OPENHOOD_MONO_CECIL")?).context("read Mono.Cecil")?;
    let compatibility =
        fs::read(configured_path("OPENHOOD_MONO_COMPAT")?).context("read oh-compat")?;
    let aliases =
        fs::read(configured_path("OPENHOOD_NATIVE_ALIASES")?).context("read native redirects")?;
    let cache = if aot { crate::aot::cache()? } else { None };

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
    let mut host = ScriptHost::new()?;
    for module in [
        "Sims3Common",
        "Sims3Common.dll",
        "UTFConnector",
        "UTFConnector.dll",
        "OpenHoodTaskBridge",
    ] {
        host.map_native_library(module, &library)?;
    }
    let load = match &cache {
        Some(cache) => host.load_legacy_assemblies_cached(
            images,
            &cecil,
            &compatibility,
            Some(aliases),
            cache,
        )?,
        None => host.load_legacy_assemblies_with_native_aliases(
            images,
            &cecil,
            &compatibility,
            aliases,
        )?,
    };
    let imports = host.resolve_mapped_native_imports()?;
    println!(
        "Loaded {} application images and resolved {imports} native imports",
        load.application_images
    );
    Ok((host, load, cache))
}

pub(crate) fn stage(name: &str) -> Result<()> {
    let mut output = io::stdout().lock();
    writeln!(output, "BOOT_STAGE\t{name}")?;
    output.flush().context("flush boot stage")
}

pub(crate) fn configured_path(name: &str) -> Result<PathBuf> {
    std::env::var_os(name)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .with_context(|| format!("set {name}"))
}
