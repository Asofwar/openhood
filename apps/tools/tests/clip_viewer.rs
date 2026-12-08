use assert_cmd::Command;
use predicates::str::contains;

#[test]
fn viewer_exposes_an_installed_clip_mode_by_name() {
    Command::new(env!("CARGO_BIN_EXE_viewer"))
        .arg("--help")
        .assert()
        .success()
        .stdout(contains("--clip <NAME>"));
}
