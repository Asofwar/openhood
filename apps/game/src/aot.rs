//! Local AOT cache of the installed managed assemblies.
//!
//! Configuration:
//! - `OPENHOOD_AOT=off` disables the cache: every method runs on the JIT.
//! - `OPENHOOD_AOT_DIR` replaces the default root `%LOCALAPPDATA%\openhood\aot`.
//! - `OPENHOOD_AOT_LLVM_PATH`, `OPENHOOD_AOT_COMPILER`, `OPENHOOD_AOT_CLANG`: see
//!   [`AotCompiler::discover`].

use std::{
    env,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

use anyhow::{Context, Result};
use oh_scripthost::{
    aot::{AotCache, AotCompiler, AotLoadLog, AotPlan, Backend, Progress, RuntimeIdentity},
    saved_task_continuations, ScriptHost, METHOD_REPLACEMENTS_ENV,
};

/// Opens the configured cache, or returns `None` when it is disabled.
pub(crate) fn cache() -> Result<Option<AotCache>> {
    if env::var("OPENHOOD_AOT").is_ok_and(|value| value.eq_ignore_ascii_case("off")) {
        return Ok(None);
    }
    let mono = mono_root()?;
    let backend = if env::var_os("OPENHOOD_AOT_LLVM_PATH").is_some_and(|path| !path.is_empty()) {
        Backend::Llvm
    } else {
        Backend::Mono
    };
    let runtime = RuntimeIdentity::from_runtime_library(
        &mono.join("bin").join("mono-2.0-sgen.dll"),
        backend,
    )?;
    let root = env::var_os("OPENHOOD_AOT_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(AotCache::default_root)
        .context("no local data directory for the AOT cache: set OPENHOOD_AOT_DIR")?;
    AotCache::open(root, runtime).map(Some)
}

/// `openhood --precompile`: loads the installed assemblies like the script boot,
/// then compiles every image without a cache entry.
pub(crate) fn precompile() -> Result<()> {
    let scratch = tempfile::Builder::new()
        .prefix("openhood-precompile-")
        .tempdir()?;
    let started = Instant::now();
    let root = crate::script_boot::configured_path("OPENHOOD_GAME_DIR")?;
    let library = crate::script_boot::configured_path("OPENHOOD_NATIVE_LIBRARY")?;
    let (mut host, mut load, cache) =
        crate::script_boot::load_host(scratch.path(), &root, &library, false)?;
    let Some(cache) = cache else {
        println!("AOT cache disabled by OPENHOOD_AOT=off");
        return Ok(());
    };
    println!("AOT cache: {}", cache.root().display());
    let fingerprint = input_fingerprint(&cache, env::var_os("OPENHOOD_BOOT_SAVE").is_some())?;
    println!(
        "Loaded {} images in {:.1} s",
        load.aot.images.len(),
        started.elapsed().as_secs_f64()
    );
    report_load(&mut host, &cache, &load.aot)?;
    let pending = load.aot.pending().count();
    if pending == 0 {
        cache.mark_complete(&fingerprint, &load.aot)?;
        println!("AOT cache is complete");
        return Ok(());
    }
    let compiler = AotCompiler::discover(&mono_root()?)?;
    println!(
        "Compiling {pending} of {} images ({} backend). Methods the compiler skips stay on the JIT.",
        load.aot.images.len(),
        match compiler.backend() {
            Backend::Mono => "Mono",
            Backend::Llvm => "LLVM",
        }
    );
    let summary = compiler.compile(&cache, &load.aot, print_progress)?;
    load.aot.release_images();
    println!(
        "AOT finished in {:.1} s: {} compiled, {} failed",
        summary.elapsed.as_secs_f64(),
        summary.compiled.len(),
        summary.failed.len()
    );
    anyhow::ensure!(
        summary.failed.is_empty(),
        "AOT failed for {}; they run on the JIT",
        summary.failed.join(", ")
    );
    for image in &mut load.aot.images {
        image.cached = cache.lookup(&image.key, &image.assembly);
    }
    cache.mark_complete(&fingerprint, &load.aot)?;
    Ok(())
}

/// Runs `openhood --precompile` in a child process before the first boot on a
/// new cache. Its output goes to the console so compilation progress is visible.
/// A failure leaves the JIT in charge and does not stop the caller.
pub(crate) fn precompile_in_child(save: Option<&Path>) {
    let configured = |name| env::var_os(name).is_some_and(|value| !value.is_empty());
    // Without a runtime or an installation the boot reports the missing setting.
    if env::var("OPENHOOD_AOT").is_ok_and(|value| value.eq_ignore_ascii_case("off"))
        || !configured("OPENHOOD_MONO_DIR")
        || !configured("OPENHOOD_GAME_DIR")
    {
        return;
    }
    // A complete cache for unchanged inputs needs no Mono start.
    if let Ok(Some(cache)) = cache() {
        if input_fingerprint(&cache, save.is_some())
            .is_ok_and(|fingerprint| cache.is_marked_complete(&fingerprint))
        {
            return;
        }
    }
    let status = env::current_exe()
        .context("locate OpenHood executable")
        .and_then(|exe| {
            let mut command = Command::new(exe);
            crate::script_boot_report::configure_save(&mut command, save);
            command
                .arg("--precompile")
                .status()
                .context("start AOT precompilation")
        });
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => eprintln!("AOT precompilation failed with {status}; using the JIT"),
        Err(error) => eprintln!("{error:#}; using the JIT"),
    }
}

/// Prints how many cache modules Mono accepted and why it rejected others.
pub(crate) fn report_load(host: &mut ScriptHost, cache: &AotCache, plan: &AotPlan) -> Result<()> {
    let messages = host.take_aot_messages()?;
    let log = AotLoadLog::from_messages(messages.iter().map(String::as_str));
    let cached = plan.images.len() - plan.pending().count();
    println!(
        "AOT\t{} of {} images cached, {} modules loaded by Mono",
        cached,
        plan.images.len(),
        log.loaded_from(cache, plan)
    );
    for image in &plan.images {
        if let Some(manifest) = &image.cached {
            println!(
                "AOT\t{}\t{}/{} methods precompiled, {} on the JIT",
                image.assembly,
                manifest.stats.compiled,
                manifest.stats.methods,
                manifest.stats.jit_methods.len()
            );
        }
    }
    for rejected in &log.rejected {
        eprintln!("{rejected}");
    }
    Ok(())
}

fn print_progress(event: Progress) {
    let mut output = io::stdout().lock();
    let _ = match event {
        Progress::Started {
            assembly,
            index,
            total,
        } => writeln!(output, "[{}/{total}] compiling {assembly}", index + 1),
        Progress::Finished {
            assembly,
            stats,
            elapsed,
        } => writeln!(
            output,
            "  {assembly}: {}/{} methods in {:.1} s{}, {} on the JIT",
            stats.compiled,
            stats.methods,
            elapsed.as_secs_f64(),
            stats
                .llvm
                .map(|count| format!(", {count} by LLVM"))
                .unwrap_or_default(),
            stats.jit_methods.len()
        ),
        Progress::Failed {
            assembly,
            error,
            log,
        } => writeln!(
            output,
            "  {assembly} failed: {error} (log: {})",
            log.display()
        ),
    };
    let _ = output.flush();
}

/// Fingerprint the installed packages, bridge inputs and effective rewrite settings.
fn input_fingerprint(cache: &AotCache, has_save: bool) -> Result<String> {
    let game = crate::script_boot::configured_path("OPENHOOD_GAME_DIR")?;
    let bin = game.join("Game").join("Bin");
    let mut packages = std::fs::read_dir(&bin)
        .with_context(|| format!("list {}", bin.display()))?
        .flatten()
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("package"))
        })
        .map(|entry| {
            let metadata = entry.metadata()?;
            let modified = metadata
                .modified()?
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            let mut part = entry
                .file_name()
                .to_string_lossy()
                .into_owned()
                .into_bytes();
            part.extend_from_slice(&metadata.len().to_le_bytes());
            part.extend_from_slice(&modified.as_nanos().to_le_bytes());
            Ok(part)
        })
        .collect::<io::Result<Vec<_>>>()?;
    packages.sort();
    let mut parts = packages;
    for name in [
        "OPENHOOD_MONO_CECIL",
        "OPENHOOD_MONO_COMPAT",
        "OPENHOOD_NATIVE_ALIASES",
    ] {
        let path = crate::script_boot::configured_path(name)?;
        parts.push(std::fs::read(&path).with_context(|| format!("read {}", path.display()))?);
    }
    let overlay = env::var_os("OPENHOOD_SCRIPT_OVERLAY")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    rewrite_fingerprint(
        cache,
        parts,
        &game,
        saved_task_continuations(has_save),
        env::var(METHOD_REPLACEMENTS_ENV).ok().as_deref(),
        overlay.as_deref(),
    )
}

fn rewrite_fingerprint(
    cache: &AotCache,
    mut parts: Vec<Vec<u8>>,
    game: &Path,
    restore_tasks: bool,
    replacements: Option<&str>,
    overlay: Option<&Path>,
) -> Result<String> {
    // VFS priority rules can change the winning script without touching any package.
    for directory in ["GameData/Shared", "GameData/Win32", "Game/Bin"] {
        let path = game.join(directory).join("Resource.cfg");
        match std::fs::read(&path) {
            Ok(bytes) => {
                parts.push(directory.as_bytes().to_vec());
                parts.push(bytes);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
        }
    }
    if let Some(path) = overlay {
        parts.push(b"overlay".to_vec());
        parts.push(std::fs::read(path).with_context(|| format!("read {}", path.display()))?);
    }
    if let Some(configuration) = replacements.filter(|value| !value.trim().is_empty()) {
        parts.push(b"replacements".to_vec());
        parts.push(configuration.as_bytes().to_vec());
    }
    if restore_tasks {
        parts.push(b"saved-task-continuations".to_vec());
    }
    Ok(cache.input_fingerprint(parts.iter().map(Vec::as_slice)))
}

fn mono_root() -> Result<PathBuf> {
    let root = env::var_os("OPENHOOD_MONO_DIR")
        .filter(|path| !path.is_empty())
        .context("set OPENHOOD_MONO_DIR to the Mono installation root")?;
    std::fs::canonicalize(root).context("locate the Mono installation")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_marker_tracks_inputs_that_change_the_loaded_images() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let cache = AotCache::open(
            temp.path().join("cache"),
            RuntimeIdentity::from_parts(b"runtime", Backend::Mono),
        )?;
        let fingerprint = |restore, replacements: Option<&str>, overlay: Option<&Path>| {
            rewrite_fingerprint(
                &cache,
                vec![b"aliases".to_vec()],
                temp.path(),
                restore,
                replacements,
                overlay,
            )
        };
        let plain = fingerprint(false, None, None)?;
        assert_eq!(plain, fingerprint(false, Some(" "), None)?);
        assert_ne!(plain, fingerprint(true, None, None)?);
        let replaced = fingerprint(false, Some("all=off"), None)?;
        assert_ne!(plain, replaced);
        assert_ne!(replaced, fingerprint(false, Some("all=shadow"), None)?);
        let overlay = temp.path().join("overlay.package");
        assert!(fingerprint(false, None, Some(&overlay)).is_err());
        std::fs::write(&overlay, b"first")?;
        let first = fingerprint(false, None, Some(&overlay))?;
        assert_ne!(plain, first);
        std::fs::write(&overlay, b"other")?;
        assert_ne!(first, fingerprint(false, None, Some(&overlay))?);
        let bin = temp.path().join("Game/Bin");
        std::fs::create_dir_all(&bin)?;
        std::fs::write(bin.join("Resource.cfg"), b"Priority 5")?;
        assert_ne!(plain, fingerprint(false, None, None)?);
        Ok(())
    }
}
