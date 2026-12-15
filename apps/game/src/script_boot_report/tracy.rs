//! Bind an optional local Tracy collector to a single activated saved session.

use std::{
    fs::File,
    io::{BufRead, BufReader},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

use anyhow::{ensure, Context, Result};

use super::wait_for_child;

fn tool_command(path: &Path) -> Command {
    let mut command = Command::new(path);
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

pub(super) struct Recorder {
    ready: PathBuf,
    directory: PathBuf,
    capture: PathBuf,
    export: PathBuf,
    port: u16,
    process: Option<Child>,
}

impl Recorder {
    pub(super) fn configure(
        tools: &Path,
        directory: &Path,
        scratch: &Path,
        child: &mut Command,
    ) -> Result<Self> {
        let tool = |name: &str| -> Result<PathBuf> {
            let path = tools.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            ensure!(path.is_file(), "missing Tracy tool {}", path.display());
            path.canonicalize()
                .with_context(|| format!("resolve {}", path.display()))
        };
        let ready = scratch.join("tracy-ready");
        let port = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
        child
            .env("TRACY_PORT", port.to_string())
            .env("OPENHOOD_BOOT_TRACY_READY", &ready);
        Ok(Self {
            ready,
            directory: directory.to_owned(),
            capture: tool("tracy-capture")?,
            export: tool("tracy-csvexport")?,
            port,
            process: None,
        })
    }

    pub(super) fn start_if_ready(&mut self) -> Result<()> {
        if self.process.is_some() || !self.ready.try_exists()? {
            return Ok(());
        }
        // The client starts on the Mono thread only after save activation.
        // Without a fixed -s cap, the collector saves when that process exits.
        let log = File::create_new(self.directory.join("tracy.log"))?;
        self.process = Some(
            tool_command(&self.capture)
                .current_dir(&self.directory)
                .args([
                    "-a",
                    "127.0.0.1",
                    "-p",
                    &self.port.to_string(),
                    "-o",
                    "profile.tracy",
                ])
                .stdout(log.try_clone()?)
                .stderr(log)
                .spawn()
                .context("start tracy-capture")?,
        );
        Ok(())
    }

    pub(super) fn started(&self) -> bool {
        self.process.is_some()
    }

    pub(super) fn finish(&mut self, profile: Option<&Path>) -> Result<()> {
        let process = self
            .process
            .as_mut()
            .context("Tracy collector never started")?;
        let stop = wait_for_child(process, Duration::from_secs(120), None)?;
        self.process.take();
        ensure!(stop.succeeded(), "tracy-capture failed, see tracy.log");
        let Some(profile) = profile else {
            // Keep interrupted data out of the files used by profile-summary.
            return self.export("partial-cpu.csv", false);
        };
        let saved: serde_json::Value = serde_json::from_reader(File::open(profile)?)?;
        let frames = saved["frames"].as_u64().context("saved frame count")?;
        ensure!(frames > 0, "empty live profile");
        self.export("cpu.csv", false)?;
        verify(
            BufReader::new(File::open(self.directory.join("cpu.csv"))?),
            frames,
        )?;
        self.export("cpu-timeline.csv", true)
    }

    fn export(&self, name: &str, timeline: bool) -> Result<()> {
        let path = self.directory.join(name);
        let mut command = tool_command(&self.export);
        if timeline {
            command.arg("--unwrap");
        }
        let status = command
            .current_dir(&self.directory)
            .args(["--sep", "|", "profile.tracy"])
            .stdout(File::create_new(&path)?)
            .status()
            .context("run tracy-csvexport")?;
        ensure!(
            status.success() && path.metadata()?.len() > 0,
            "failed to export {name}"
        );
        Ok(())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if let Some(process) = self.process.as_mut() {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

fn verify(mut csv: impl BufRead, frames: u64) -> Result<()> {
    let mut header = String::new();
    csv.read_line(&mut header)?;
    let columns: Vec<_> = header.trim().split('|').collect();
    let column = |name| {
        columns
            .iter()
            .position(|&field| field == name)
            .with_context(|| format!("missing Tracy column {name}"))
    };
    let (name, count, duration) = (column("name")?, column("counts")?, column("total_ns")?);
    let mut workloads = 0;
    let mut submissions = 0;
    for line in csv.lines() {
        let line = line?;
        let field = |index| line.split('|').nth(index).context("incomplete Tracy row");
        let total = match field(name)? {
            "oh-scriptcore::profile_workload" => &mut workloads,
            "oh-scriptcore::saved_lot_submission" => &mut submissions,
            _ => continue,
        };
        ensure!(field(duration)?.parse::<u64>()? > 0, "empty Tracy interval");
        *total = u64::checked_add(*total, field(count)?.parse()?)
            .context("Tracy zone count overflow")?;
    }
    ensure!(
        workloads == 1,
        "expected one completed Tracy workload, got {workloads}"
    );
    ensure!(
        submissions >= frames,
        "Tracy captured {submissions} submissions for {frames} live frames"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{finish_recording, Stop};
    use super::*;

    #[test]
    fn export_requires_a_complete_window_and_every_render_submission() {
        let header = "name|total_ns|counts\n";
        let window = "oh-scriptcore::profile_workload|6000|1\n";
        let submit = "oh-scriptcore::saved_lot_submission|4500|15\n";
        let data = format!("{header}{window}{submit}");
        verify(data.as_bytes(), 15).unwrap();
        assert!(verify(data.as_bytes(), 16).is_err());
        assert!(verify(format!("{header}{submit}").as_bytes(), 1).is_err());
        assert!(verify(format!("{header}{window}{submit}{window}").as_bytes(), 1).is_err());
        assert!(verify(b"invalid\n".as_slice(), 1).is_err());
    }

    #[test]
    fn timeout_before_capture_does_not_start_an_export() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let recorder = Recorder {
            ready: directory.path().join("ready"),
            directory: directory.path().to_owned(),
            capture: PathBuf::new(),
            export: PathBuf::new(),
            port: 0,
            process: None,
        };
        assert!(finish_recording(
            Some(recorder),
            Stop::TimedOut,
            &directory.path().join("absent.json"),
        )?
        .is_none());
        assert_eq!(directory.path().read_dir()?.count(), 0);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires local Tracy tools, the Mono bridge and the generated DLL with tracy"]
    fn captures_a_synthetic_session_in_the_isolated_mono_host() -> Result<()> {
        use oh_scripthost::ScriptHost;
        use std::{env, fs};
        let path = |key| {
            env::var_os(key)
                .map(PathBuf::from)
                .with_context(|| format!("set {key}"))
        };
        if env::var_os("OPENHOOD_TEST_TRACY_CHILD").is_some() {
            let library = path("OPENHOOD_NATIVE_LIBRARY")?;
            let mut host = ScriptHost::new_profiled()?;
            host.map_native_library("OpenHoodTaskBridge", &library)?;
            host.load_assembly_from_memory(&fs::read(path("OPENHOOD_MONO_CECIL")?)?)?;
            host.load_assembly_from_memory(&fs::read(path("OPENHOOD_MONO_COMPAT")?)?)?;
            let boot = "OpenHood.Compat.BootTrace";
            host.invoke_static(boot, "WaitForProfile", &[])?;
            host.attach_managed_profile_bridge(&library)?;
            host.start_profile()?;
            host.invoke_static(boot, "BeginSavedFrames", &[])?;
            crate::saved_scene::synthetic_submissions(&library, 512)?;
            host.invoke_static(boot, "FinishSavedTrace", &[])?;
            host.finish_profile()?;
            return Ok(());
        }
        let capture = |dir: &Path| -> Result<_> {
            let mut command = Command::new(env::current_exe()?);
            let test = "script_boot_report::tracy::tests::captures_a_synthetic_session_in_the_isolated_mono_host";
            command
                .args(["--ignored", "--exact", test])
                .env("OPENHOOD_TEST_TRACY_CHILD", "1")
                .env("OPENHOOD_BOOT_PROFILE", "1")
                .env("OPENHOOD_PROFILE_EVENT_CAPACITY", "16384");
            let mut recorder =
                Recorder::configure(&path("OPENHOOD_TEST_TRACY_TOOLS")?, dir, dir, &mut command)?;
            let mut child = command.spawn()?;
            let stop = wait_for_child(&mut child, Duration::from_secs(45), Some(&mut recorder))?;
            ensure!(stop.succeeded(), "synthetic Mono host failed");
            Ok((recorder, stop))
        };

        // Exercise the timeout path after the producer has been reaped.
        // There is no completed save window to verify.
        let interrupted = tempfile::tempdir()?;
        let dir = interrupted.path();
        let (recorder, _) = capture(dir)?;
        finish_recording(Some(recorder), Stop::TimedOut, &dir.join("absent.json"))?;
        let partial = fs::read_to_string(dir.join("partial-cpu.csv"))?;
        assert!(partial.contains("oh-scriptcore::saved_lot_submission|"));
        assert!(!dir.join("cpu.csv").exists());
        assert!(!dir.join("cpu-timeline.csv").exists());

        let directory = tempfile::tempdir()?;
        let (recorder, stop) = capture(directory.path())?;
        let profile = directory.path().join("test.json");
        fs::write(&profile, br#"{"frames":512}"#)?;
        finish_recording(Some(recorder), stop, &profile)?;
        let timeline = fs::read_to_string(directory.path().join("cpu-timeline.csv"))?;
        assert_eq!(
            timeline.matches("oh-scriptcore::profile_workload|").count(),
            1
        );
        assert_eq!(
            timeline
                .matches("oh-scriptcore::saved_lot_submission|")
                .count(),
            512
        );
        Ok(())
    }
}
