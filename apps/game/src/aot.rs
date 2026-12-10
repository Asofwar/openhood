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
    path::PathBuf,
    process::Command,
    time::Instant,
};

use anyhow::{Context, Result};
use oh_scripthost::{
    aot::{AotCache, AotCompiler, AotLoadLog, AotPlan, Backend, Progress, RuntimeIdentity},
    ScriptHost,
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
    let (mut host, mut load, cache) = crate::script_boot::load_host(scratch.path(), true)?;
    let Some(cache) = cache else {
        println!("AOT cache disabled by OPENHOOD_AOT=off");
        return Ok(());
    };
    println!("AOT cache: {}", cache.root().display());
    println!(
        "Loaded {} images in {:.1} s",
        load.aot.images.len(),
        started.elapsed().as_secs_f64()
    );
    report_load(&mut host, &cache, &load.aot)?;
    let pending = load.aot.pending().count();
    if pending == 0 {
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
    Ok(())
}

/// Runs `openhood --precompile` in a child process before the first boot on a
/// new cache. Its output goes to the console so compilation progress is visible.
/// A failure leaves the JIT in charge and does not stop the caller.
pub(crate) fn precompile_in_child() {
    let configured = |name| env::var_os(name).is_some_and(|value| !value.is_empty());
    // Without a runtime or an installation the boot reports the missing setting.
    if env::var("OPENHOOD_AOT").is_ok_and(|value| value.eq_ignore_ascii_case("off"))
        || !configured("OPENHOOD_MONO_DIR")
        || !configured("OPENHOOD_GAME_DIR")
    {
        return;
    }
    let status = env::current_exe()
        .context("locate OpenHood executable")
        .and_then(|exe| {
            Command::new(exe)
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

fn mono_root() -> Result<PathBuf> {
    let root = env::var_os("OPENHOOD_MONO_DIR")
        .filter(|path| !path.is_empty())
        .context("set OPENHOOD_MONO_DIR to the Mono installation root")?;
    std::fs::canonicalize(root).context("locate the Mono installation")
}
