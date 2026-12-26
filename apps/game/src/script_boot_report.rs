//! Supervise the isolated script host and summarize its native call trace.

use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use oh_scriptcore::TraceEvent;

mod tracy;

const FIRST_CALLS: usize = 200;
const TOP_FUNCTIONS: usize = 50;
const DIAGNOSTIC_BYTES: u64 = 8192;

pub(crate) struct Capture {
    pub(crate) tracy: bool,
    pub(crate) tracy_tools: Option<PathBuf>,
    pub(crate) mono: bool,
    pub(crate) saved: bool,
    pub(crate) live: bool,
    pub(crate) seed: Option<u32>,
    pub(crate) generate_thumbnails: Option<String>,
}

pub(crate) fn run(
    output: Option<&Path>,
    timeout: Duration,
    world: Option<&Path>,
    save: Option<&Path>,
    capture: Capture,
) -> Result<()> {
    ensure!(!timeout.is_zero(), "script boot timeout must be positive");
    let save = save.map(resolve_save_directory).transpose()?;
    let directory = if let Some(path) = output {
        fs::create_dir(path).with_context(|| format!("create {}", path.display()))?;
        path.to_path_buf()
    } else {
        tempfile::Builder::new()
            .prefix("openhood-script-boot-")
            .tempdir()?
            .keep()
    };
    let trace_path = directory.join("native.jsonl");
    let mono_profile = capture.mono || capture.saved;
    let seed = capture.seed.or(capture.saved.then_some(1));
    let trace_enabled = !capture.tracy && !mono_profile;

    let scratch = tempfile::Builder::new()
        .prefix("openhood-script-boot-scratch-")
        .tempdir()?;
    let mut stdout = if capture.saved || capture.live {
        File::create_new(directory.join("live-stages.log"))?
    } else {
        tempfile::tempfile_in(scratch.path())?
    };
    let mut stderr = tempfile::tempfile_in(scratch.path())?;
    let mut command = Command::new(env::current_exe().context("locate OpenHood executable")?);
    command
        .arg("--script-boot-child")
        .env("OPENHOOD_BOOT_SCRATCH", scratch.path())
        .env(
            "OPENHOOD_BOOT_TIMEOUT_MS",
            timeout.as_millis().clamp(1, i32::MAX as u128).to_string(),
        )
        .env_remove("OPENHOOD_NATIVE_TRACE_CLASS")
        .env_remove("OPENHOOD_NATIVE_TRACE_FUNCTION")
        .stdin(Stdio::null())
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?);
    if trace_enabled {
        File::create_new(&trace_path)
            .with_context(|| format!("create {}", trace_path.display()))?;
        command.env("OPENHOOD_NATIVE_TRACE", &trace_path);
    } else {
        command.env_remove("OPENHOOD_NATIVE_TRACE");
    }
    if let Some(seed) = seed {
        command.env("OPENHOOD_BOOT_RANDOM_SEED", seed.to_string());
    } else {
        command.env_remove("OPENHOOD_BOOT_RANDOM_SEED");
    }
    if let Some(selection) = capture.generate_thumbnails.as_deref() {
        command.env("OPENHOOD_BOOT_GENERATE_THUMBNAILS", selection);
    } else {
        command.env_remove("OPENHOOD_BOOT_GENERATE_THUMBNAILS");
    }
    if let Some(world) = world {
        command.env("OPENHOOD_BOOT_WORLD", world);
    } else {
        command.env_remove("OPENHOOD_BOOT_WORLD");
    }
    if let Some(save) = &save {
        command.env("OPENHOOD_BOOT_SAVE", save);
    } else {
        command.env_remove("OPENHOOD_BOOT_SAVE");
    }
    if capture.tracy {
        command.env("OPENHOOD_BOOT_PROFILE", "1");
    } else {
        command.env_remove("OPENHOOD_BOOT_PROFILE");
    }
    command.env_remove("OPENHOOD_BOOT_TRACY_READY");
    let mut recorder = capture
        .tracy_tools
        .as_deref()
        .map(|tools| tracy::Recorder::configure(tools, &directory, scratch.path(), &mut command))
        .transpose()?;
    if capture.live {
        command.env("OPENHOOD_BOOT_LIVE", "1");
    } else {
        command.env_remove("OPENHOOD_BOOT_LIVE");
    }
    let saved_profile_path = directory.join("saved-profile.json");
    if capture.saved {
        command.env("OPENHOOD_BOOT_SAVED_PROFILE", &saved_profile_path);
    } else {
        command.env_remove("OPENHOOD_BOOT_SAVED_PROFILE");
    }
    let mono_profile_path = directory.join("mono-profile.json");
    if mono_profile {
        command.env("OPENHOOD_BOOT_MONO_PROFILE", &mono_profile_path);
    } else {
        command.env_remove("OPENHOOD_BOOT_MONO_PROFILE");
    }
    let memory_path = directory.join("process-memory.json");
    let memory_profile = cfg!(windows) && !trace_enabled && !capture.live && !capture.saved;
    if memory_profile {
        command.env("OPENHOOD_BOOT_MEMORY_PROFILE", &memory_path);
    } else {
        command.env_remove("OPENHOOD_BOOT_MEMORY_PROFILE");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().context("start script boot child")?;
    let stopped = wait_for_child(&mut child, timeout, recorder.as_mut());
    if stopped.is_err() && child.kill().is_ok() {
        let _ = child.wait();
    }
    let stop = stopped?;
    let recording = finish_recording(recorder, stop, &saved_profile_path);

    let stage = last_stage(&mut stdout)?;
    let diagnostic = diagnostic_tail(&mut stderr)?;
    let report_path = directory.join("report.md");
    let mut report = tempfile::NamedTempFile::new_in(&directory)?;
    let outcome = match stop {
        Stop::Exited(status) if status.success() => "Child completed".to_owned(),
        Stop::Exited(status) => format!("Child failed with {status}"),
        Stop::TimedOut => format!("Child timed out after {:.3} seconds", timeout.as_secs_f64()),
    };
    let title = if capture.saved {
        "Saved game profile"
    } else if capture.live && world.is_some() {
        "Live new game"
    } else if capture.live {
        "Live saved game"
    } else {
        "Script boot trace"
    };
    writeln!(report, "# {title}\n\n{outcome}.")?;
    if capture.live {
        let requests = crate::saved_scene::interventions(|name| env::var_os(name));
        write_interventions(&mut report, &requests)?;
    }
    if capture.saved && !saved_profile_path.is_file() {
        writeln!(report, "\nNo completed 50-hour profiling window.")?;
    }
    match &recording {
        Ok(Some(())) if !stop.succeeded() => writeln!(
            report,
            "\nTracy saved an incomplete session (profile.tracy, partial-cpu.csv). This is diagnostic data only."
        )?,
        Ok(Some(())) => writeln!(
            report,
            "\nTracy capture and exports verified (profile.tracy, cpu.csv, cpu-timeline.csv)."
        )?,
        Ok(None) => (),
        Err(error) => writeln!(report, "\nTracy capture failed\n\n    {error:#}")?,
    }
    if let Some(seed) = seed {
        writeln!(report, "\nSimulatorRandomSeed: {seed}")?;
    }
    // The child inherits this process's environment.
    let dialogs = env::var_os(crate::script_boot::NO_DIALOGS);
    if let (_, Some(line)) = crate::script_boot::dialogs_off(dialogs.as_deref()) {
        writeln!(report, "\n{line}")?;
    }
    if let Some(stage) = &stage {
        writeln!(report, "\nLast stage\n\n    {}", stage.escape_debug())?;
    }
    if !diagnostic.is_empty() {
        writeln!(report, "\nChild diagnostics\n")?;
        for line in diagnostic.lines() {
            writeln!(report, "    {}", line.escape_debug())?;
        }
    }
    let summary = if trace_enabled {
        summarize(
            BufReader::new(File::open(&trace_path)?),
            &mut report,
            matches!(stop, Stop::TimedOut),
        )
        .with_context(|| format!("summarize {}", trace_path.display()))
    } else {
        writeln!(report, "\nNative argument tracing disabled for profiling.")?;
        Ok(())
    };
    if let Err(error) = &summary {
        writeln!(report, "\nTrace summary failed\n\n    {error:#}")?;
    }
    report
        .persist_noclobber(&report_path)
        .with_context(|| format!("publish {}", report_path.display()))?;
    println!("{outcome}.");
    println!("Report: {}", report_path.display());
    if trace_enabled {
        println!("Native trace: {}", trace_path.display());
    }
    summary?;
    if let Stop::Exited(status) = stop {
        if let Some(code) = crate::automation_exit::requested(stage.as_deref(), status.code()) {
            return Err(code.into());
        }
    }
    if (capture.saved || capture.live) && !stop.succeeded() {
        let detail = diagnostic
            .lines()
            .find(|line| line.starts_with("Could not restore the selected save: "))
            .or_else(|| diagnostic.lines().find(|line| line.starts_with("Error: ")))
            .unwrap_or(&outcome);
        anyhow::bail!("{detail}\nReport: {}", report_path.display());
    }
    recording.with_context(|| format!("verify Tracy recording, see {}", report_path.display()))?;
    if capture.saved {
        ensure!(
            saved_profile_path.is_file(),
            "50-hour saved profile was not written. See {}",
            report_path.display()
        );
        println!("Saved profile: {}", saved_profile_path.display());
    }
    if mono_profile {
        ensure!(
            mono_profile_path.is_file(),
            "Mono profile was not written. See {}",
            report_path.display()
        );
        println!("Mono profile: {}", mono_profile_path.display());
    }
    if memory_profile && memory_path.is_file() {
        println!("Process memory: {}", memory_path.display());
    }
    ensure!(
        save.is_none() || stop.succeeded(),
        "managed save boot failed. See {}",
        report_path.display()
    );
    Ok(())
}

fn resolve_save_directory(path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_absolute()
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("sims3")),
        "pass an absolute path to a .sims3 directory"
    );
    let path = path
        .canonicalize()
        .context("resolve selected save directory")?;
    ensure!(path.is_dir(), "selected save path is not a directory");
    ensure!(
        path.extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("sims3")),
        "selected save path resolves outside a .sims3 directory"
    );
    ensure!(
        path.to_str().is_some(),
        "selected save directory is not valid Unicode"
    );
    Ok(path)
}

fn finish_recording(
    recorder: Option<tracy::Recorder>,
    stop: Stop,
    saved_profile_path: &Path,
) -> Result<Option<()>> {
    // A stopped producer can still have a collector writing the trace.
    // Let it finish before Drop reaps the process, even on a timeout.
    let profile = stop.succeeded().then_some(saved_profile_path);
    recorder
        .filter(|recorder| profile.is_some() || recorder.started())
        .map(|mut recorder| recorder.finish(profile))
        .transpose()
}

#[derive(Clone, Copy)]
enum Stop {
    Exited(ExitStatus),
    TimedOut,
}

impl Stop {
    fn succeeded(self) -> bool {
        matches!(self, Self::Exited(status) if status.success())
    }
}

fn wait_for_child(
    child: &mut Child,
    timeout: Duration,
    mut recorder: Option<&mut tracy::Recorder>,
) -> Result<Stop> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().context("poll script boot child")? {
            return Ok(Stop::Exited(status));
        }
        if let Some(recorder) = recorder.as_mut() {
            recorder.start_if_ready()?;
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            if let Err(error) = child.kill() {
                if let Some(status) = child.try_wait().context("poll script boot child")? {
                    return Ok(Stop::Exited(status));
                }
                return Err(error).context("stop timed out script boot child");
            }
            child.wait().context("reap script boot child")?;
            return Ok(Stop::TimedOut);
        }
        thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

fn last_stage(file: &mut File) -> Result<Option<String>> {
    file.rewind()?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut stage = None;
    while reader.read_until(b'\n', &mut line)? != 0 {
        if line.ends_with(b"\n") {
            if let Some(name) = line.strip_prefix(b"BOOT_STAGE\t") {
                stage = Some(String::from_utf8_lossy(name).trim_end().to_owned());
            }
        }
        line.clear();
    }
    Ok(stage)
}

fn diagnostic_tail(file: &mut File) -> Result<String> {
    let start = file.metadata()?.len().saturating_sub(DIAGNOSTIC_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(DIAGNOSTIC_BYTES).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

fn summarize(
    mut trace: impl BufRead,
    mut output: impl Write,
    allow_truncated_tail: bool,
) -> Result<()> {
    let mut initial = Vec::new();
    let mut frequencies = BTreeMap::new();
    let mut line = Vec::new();
    let mut count = 0_u64;
    let mut truncated = false;
    while trace.read_until(b'\n', &mut line)? != 0 {
        if !line.ends_with(b"\n") && allow_truncated_tail {
            truncated = true;
            break;
        }
        let event: TraceEvent = serde_json::from_slice(&line)
            .with_context(|| format!("invalid JSONL event at line {}", count + 1))?;
        *frequencies
            .entry((event.class.clone(), event.function.clone()))
            .or_insert(0_u64) += 1;
        if initial.len() < FIRST_CALLS {
            initial.push(event);
        }
        count += 1;
        line.clear();
    }
    let mut frequencies: Vec<_> = frequencies.into_iter().collect();
    frequencies.sort_unstable_by(|(left, left_count), (right, right_count)| {
        right_count.cmp(left_count).then_with(|| left.cmp(right))
    });

    writeln!(output, "\nNative calls recorded: {count}.")?;
    if truncated {
        writeln!(
            output,
            "\nSkipped an incomplete final trace line after timeout."
        )?;
    }
    let top = frequencies.len().min(TOP_FUNCTIONS);
    writeln!(output, "\n## Most frequent native calls ({top})\n")?;
    writeln!(output, "    Count\tClass\tFunction")?;
    for ((class, function), count) in frequencies.into_iter().take(top) {
        writeln!(
            output,
            "    {count}\t{}\t{}",
            class.escape_debug(),
            function.escape_debug()
        )?;
    }
    writeln!(output, "\n## First native calls ({})\n", initial.len())?;
    writeln!(
        output,
        "    #\tElapsed ns\tThread\tClass\tFunction\tArguments"
    )?;
    for (index, event) in initial.into_iter().enumerate() {
        writeln!(
            output,
            "    {}\t{}\t{}\t{}\t{}\t{}",
            index + 1,
            event.elapsed_ns,
            event.thread.escape_debug(),
            event.class.escape_debug(),
            event.function.escape_debug(),
            serde_json::to_string(&event.arguments)?,
        )?;
    }
    Ok(())
}

/// Says that the session did not run undisturbed. The parent writes it, so it
/// is there after a crash as well.
fn write_interventions(report: &mut impl Write, requests: &[String]) -> std::io::Result<()> {
    if !requests.is_empty() {
        writeln!(report, "\nChanged by developer requests, not a clean run\n")?;
    }
    for request in requests {
        writeln!(report, "    {request}")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{summarize, write_interventions};

    #[test]
    fn the_report_names_a_requested_death() -> anyhow::Result<()> {
        let written = |requests: &[String]| {
            let mut report = Vec::new();
            write_interventions(&mut report, requests).map(|()| report)
        };
        assert!(written(&[])?.is_empty());
        let report = String::from_utf8(written(&["OPENHOOD_LIVE_METEOR=kill:5".into()])?)?;
        assert!(
            report.contains("not a clean run")
                && report.contains("    OPENHOOD_LIVE_METEOR=kill:5\n")
        );
        Ok(())
    }

    #[test]
    fn handles_only_truncated_timeout_tail_and_keeps_file_order() -> anyhow::Result<()> {
        let first =
            br#"{"elapsed_ns":1,"thread":"T","class":"Z","function":"Start","arguments":[]}"#;
        let second =
            br#"{"elapsed_ns":2,"thread":"T","class":"A","function":"Read","arguments":[]}"#;
        let data = [first.as_slice(), second.as_slice(), b"{"].join(&b'\n');
        let mut output = Vec::new();
        summarize(data.as_slice(), &mut output, true)?;
        let report = String::from_utf8(output)?;
        assert!(report.contains("Native calls recorded: 2."));
        assert!(report.contains("Skipped an incomplete final trace line"));
        assert!(report.contains("    1\tA\tRead\n    1\tZ\tStart"));
        assert!(report.contains("    1\t1\tT\tZ\tStart\t[]\n    2\t2\tT\tA\tRead"));
        assert!(summarize(data.as_slice(), Vec::new(), false).is_err());
        assert!(summarize(b"{\n".as_slice(), Vec::new(), true).is_err());
        Ok(())
    }
}
