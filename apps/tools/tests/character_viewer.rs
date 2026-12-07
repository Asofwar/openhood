use assert_cmd::cargo::cargo_bin_cmd;
use predicates::str::contains;

#[test]
fn viewer_exposes_character_presets_without_requiring_object_catalog_flags() {
    cargo_bin_cmd!("viewer")
        .arg("--help")
        .assert()
        .success()
        .stdout(contains("--character <PRESET>"));
}
