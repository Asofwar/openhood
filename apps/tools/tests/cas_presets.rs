use std::fs;

use assert_cmd::Command;
use oh_assets::preset_audit::{self, Issue};
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::types;
use oh_vfs::{GameInstall, Vfs};
use predicates::prelude::*;

#[test]
fn audits_complete_missing_and_unsupported_preset_graphs() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let packages = root.path().join("GameData/Shared/Packages");
    fs::create_dir_all(&packages)?;
    let complete = key(types::SIME, 1);
    let missing = key(types::SIME, 2);
    let bad_version = key(types::SIME, 3);
    let bad_outfit = key(types::SIME, 4);
    let outfits = [key(types::SIMO, 10), key(types::SIMO, 11)];
    let absent = key(types::SIMO, 12);
    let unknown = key(types::SIMO, 13);
    let part = key(types::CASP, 20);
    let mut writer = PackageWriter::new();
    writer.add(complete, &definition(4, &outfits), true)?;
    writer.add(missing, &definition(3, &[outfits[0], absent]), true)?;
    writer.add(bad_version, &definition(99, &outfits), true)?;
    writer.add(bad_outfit, &definition(4, &[unknown]), true)?;
    for outfit in outfits {
        writer.add(outfit, &legacy_outfit(part), true)?;
    }
    writer.add(unknown, &99u32.to_le_bytes(), true)?;
    writer.add(part, &self_referencing_part(part), true)?;
    fs::write(packages.join("FullBuild0.package"), writer.finish()?)?;

    let cache = root.path().join("presets.idx");
    let vfs = Vfs::with_cache(
        GameInstall::discover(root.path())?.sources().to_vec(),
        &cache,
    )?;
    let results: Vec<_> = preset_audit::presets(&vfs).collect();
    assert_eq!(results.len(), 7);
    let report = |key| results.iter().find(|item| item.key == key).unwrap();
    assert!(report(complete).is_complete());
    assert_eq!(report(complete).dependencies, 3);
    assert!(report(missing).read);
    assert_eq!(report(missing).missing_direct, 1);
    assert_eq!(report(missing).problems[0].key, absent);
    assert_eq!(report(missing).problems[0].issue, Issue::Missing);
    assert_eq!(report(missing).problems[0].referrers, [missing]);
    assert!(!report(bad_version).read);
    assert!(report(bad_outfit).read);
    assert!(matches!(
        report(bad_outfit).problems[0].issue,
        Issue::Structure(_)
    ));

    let result = Command::new(assert_cmd::cargo::cargo_bin!("s3inspect"))
        .env_remove("OPENHOOD_GAME_DIR")
        .env_remove("OPENHOOD_USER_DIR")
        .arg("cas-presets")
        .arg(root.path())
        .arg("--cache")
        .arg(&cache)
        .arg("--issues")
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "{complete}\tSIME\t0x4\ttrue\ttrue\t3\t0\t0\t0"
        )))
        .stdout(predicate::str::contains(format!(
            "{missing}\tSIME\t0x3\ttrue\tfalse\t3\t1\t0\t0"
        )))
        .stderr(predicate::str::contains(format!(
            "{missing}\t{absent}\tmissing key"
        )))
        .stderr(predicate::str::contains("unsupported SIMO version 0x63"));
    assert_eq!(
        String::from_utf8_lossy(&result.get_output().stdout)
            .lines()
            .count(),
        8
    );
    Ok(())
}

fn key(type_id: u32, instance: u64) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance,
    }
}

fn definition(version: u16, outfits: &[Tgi]) -> Vec<u8> {
    let mut bytes = version.to_le_bytes().to_vec();
    bytes.extend((outfits.len() as u16).to_le_bytes());
    for key in outfits {
        bytes.extend(key.instance.to_le_bytes());
        bytes.extend(key.group.to_le_bytes());
        bytes.extend(key.type_id.to_le_bytes());
    }
    bytes.extend([0; 6]);
    bytes
}

fn legacy_outfit(part: Tgi) -> Vec<u8> {
    let mut bytes = 7u32.to_le_bytes().to_vec();
    bytes.extend([0; 64]); // Prefix, two null tone keys, and trailer words.
    bytes.push(1);
    bytes.extend(part.type_id.to_le_bytes());
    bytes.extend(part.group.to_le_bytes());
    bytes.extend(part.instance.to_le_bytes());
    bytes.push(0); // No material pairs.
    let preset = "<preset/>";
    bytes.extend((preset.encode_utf16().count() as u32).to_le_bytes());
    bytes.extend(preset.encode_utf16().flat_map(u16::to_le_bytes));
    bytes.extend([0, 0]); // Separator and an empty blend list.
    bytes
}

fn self_referencing_part(part: Tgi) -> Vec<u8> {
    let mut body = vec![0; 10]; // Preset count, empty name, priority, reserved.
    body.extend(5u32.to_le_bytes());
    body.extend([0; 12]); // Applicability and metadata.
    body.extend([0, 255, 255, 255, 255, 255]); // The naked slot refers to this record.
    body.extend([0; 12]); // Overlay priority, empty lists, shoe material.
    let mut bytes = 18u32.to_le_bytes().to_vec();
    bytes.extend((body.len() as u32).to_le_bytes());
    bytes.extend(body);
    bytes.push(1);
    bytes.extend(part.instance.to_le_bytes());
    bytes.extend(part.group.to_le_bytes());
    bytes.extend(part.type_id.to_le_bytes());
    bytes
}
