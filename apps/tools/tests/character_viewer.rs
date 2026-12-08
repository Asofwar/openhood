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

#[test]
fn viewer_character_requires_an_installed_preset_key() {
    for argument in ["demo:workshop", "00B2D882:00000000:0000000000000001"] {
        cargo_bin_cmd!("viewer")
            .args(["--character", argument])
            .assert()
            .code(2)
            .stderr(contains("TGI"));
    }
}
