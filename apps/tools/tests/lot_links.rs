use std::fs;

use assert_cmd::cargo::cargo_bin_cmd;
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::{lot, types};
use predicates::prelude::*;

#[test]
fn audits_every_descriptor_without_printing_lot_payloads() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let packages = root.path().join("GameData/Shared/Packages");
    fs::create_dir_all(&packages)?;
    let good = Tgi {
        type_id: types::LDES,
        group: 3,
        instance: 11,
    };
    let bad = Tgi {
        instance: 12,
        ..good
    };
    let unsupported = Tgi {
        instance: 13,
        ..good
    };
    let mut description = 32u16.to_le_bytes().to_vec();
    description.extend([0; 24]);
    let text = "Test name that must stay private";
    description.extend((text.len() as u32).to_le_bytes());
    description.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    description.extend([0; 24]);
    description.extend(20u32.to_le_bytes());
    description.extend(15u32.to_le_bytes());
    description.extend([0; 52]);
    let mut writer = PackageWriter::new();
    writer.add(good, &description, true)?;
    writer.add(bad, &32u16.to_le_bytes(), true)?;
    writer.add(unsupported, &99u16.to_le_bytes(), true)?;
    writer.add(
        lot::companion_key(good, types::LOT_ROOF),
        &4u32.to_le_bytes(),
        false,
    )?;
    writer.add(
        Tgi {
            group: 6,
            ..lot::companion_key(good, types::LOT_LOCATION)
        },
        &5u32.to_le_bytes(),
        false,
    )?;
    fs::write(packages.join("FullBuild0.package"), writer.finish()?)?;
    let mut sibling = PackageWriter::new();
    sibling.add(good, &description, false)?;
    fs::write(packages.join("FullBuild1.package"), sibling.finish()?)?;
    cargo_bin_cmd!("s3inspect")
        .arg("lot-links")
        .arg(root.path())
        .arg("--issues")
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "{good}\t32\tparsed\tmissing\tmissing\tmissing\tmissing"
        )))
        .stdout(predicate::str::contains(format!(
            "{good}	32	parsed	missing	present	missing	missing"
        )))
        .stdout(predicate::str::contains(format!("{bad}	32	malformed")))
        .stdout(predicate::str::contains(format!(
            "{unsupported}	99	unsupported"
        )))
        .stdout(predicate::str::contains(text).not())
        .stderr(predicate::str::contains("truncated LDES common fields"))
        .stderr(predicate::str::contains("unsupported LDES version 99"));
    Ok(())
}
