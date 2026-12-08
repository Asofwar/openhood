use std::{path::Path, process::Command};

use anyhow::{ensure, Context, Result};

#[test]
fn three_days_match_after_resuming_in_a_new_process() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let checkpoint = directory.path().join("checkpoint.ohs");
    let uninterrupted = directory.path().join("uninterrupted.ohs");
    let resumed = directory.path().join("resumed.ohs");

    let complete = replay("run", &checkpoint, &uninterrupted)?;
    let tail = replay("resume", &checkpoint, &resumed)?;
    let reference = include_str!("../../../docs/behavior/courtyard-replay.txt");
    assert_eq!(complete, reference.replace("\r\n", "\n"));
    let (_, expected_tail) = complete
        .split_once("checkpoint minute=2475\n")
        .context("the checkpoint must be recorded between the two segments")?;
    assert!(!expected_tail.is_empty());
    assert_eq!(tail, expected_tail);
    assert_eq!(std::fs::read(resumed)?, std::fs::read(uninterrupted)?);
    Ok(())
}

fn replay(mode: &str, checkpoint: &Path, final_save: &Path) -> Result<String> {
    let executable = env!("CARGO_BIN_EXE_household-replay");
    let output = Command::new(executable)
        .arg(mode)
        .arg("--checkpoint")
        .arg(checkpoint)
        .arg("--final-save")
        .arg(final_save)
        .output()?;
    ensure!(
        output.status.success(),
        "{mode} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?.replace("\r\n", "\n"))
}
