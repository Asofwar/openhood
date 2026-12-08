use std::process::Command;

#[test]
fn game_executable_exposes_new_game_and_load_options() -> std::io::Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .arg("--help")
        .output()?;
    assert!(output.status.success());
    let help = String::from_utf8_lossy(&output.stdout);
    assert!(help.contains("--load"));
    assert!(help.contains("--tuning-install"));
    Ok(())
}

#[test]
fn game_rejects_incompatible_startup_options() -> std::io::Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_openhood"))
        .args(["--load", "household.ohs", "--tuning-install", "game"])
        .output()?;
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("--load") && error.contains("--tuning-install"));
    Ok(())
}
