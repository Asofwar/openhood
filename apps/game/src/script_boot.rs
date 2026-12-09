use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
};

use anyhow::{ensure, Context, Result};
use oh_formats::{s3sa, types};
use oh_scripthost::{ManagedValue, ScriptHost};
use oh_vfs::{GameInstall, Vfs};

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
        host.start_profile()?;
    }
    let result = host.invoke_static("OpenHood.Compat.BootTrace", "Run", &[]);
    if let Some(path) = profile_path {
        let directory = path.parent().context("locate the Mono profile directory")?;
        let mut profile = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut profile, &host.finish_profile()?)?;
        profile
            .persist_noclobber(&path)
            .with_context(|| format!("publish {}", path.display()))?;
    }
    let ManagedValue::Bytes(result) = result? else {
        anyhow::bail!("expected the managed boot result as UTF-8 bytes");
    };
    if !result.is_empty() {
        anyhow::bail!("{}", String::from_utf8_lossy(&result));
    }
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
