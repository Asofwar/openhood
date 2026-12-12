use std::{fs, path::Path};

use assert_cmd::Command;
use oh_assets::cas_catalog;
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::{casp, types};
use oh_vfs::{GameInstall, Vfs};

fn key(type_id: u32) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance: 1,
    }
}

#[test]
fn lists_winning_casp_and_distinguishes_unavailable_references() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let base = root.path().join("GameData/Shared/Packages");
    let expansion = root.path().join("EP1/GameData/Shared/Packages");
    fs::create_dir_all(&base)?;
    fs::create_dir_all(&expansion)?;
    let part = key(types::CASP);
    let mesh = key(types::GEOM);
    let missing_mesh = Tgi {
        instance: 2,
        ..mesh
    };
    let proxy = key(types::VPXY);
    write_package(&base.join("FullBuild0.package"), &[(part, part_bytes(1))])?;
    write_package(
        &expansion.join("FullBuild0.package"),
        &[
            (part, part_bytes(5)),
            (proxy, proxy_bytes(&[mesh, missing_mesh])),
            (mesh, b"fixture".to_vec()),
        ],
    )?;

    let install = GameInstall::discover(root.path())?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &root.path().join("parts.idx"))?;
    let mut parts = cas_catalog::parts(&vfs);
    let entry = parts.next().unwrap();
    assert_eq!(entry.key, part);
    assert_eq!(entry.version, Some(18));
    assert!(parts.next().is_none());
    let summary = entry.result?;
    assert_eq!(summary.category, casp::Category(5));
    assert_eq!(summary.links.absent, 5);
    assert_eq!(summary.links.available, 1);
    assert_eq!(summary.links.missing, 1);
    assert_eq!(summary.links.unknown_type, 1);
    assert_eq!(
        summary.geometry,
        [
            cas_catalog::GeometryLink {
                level: Some(2),
                key: mesh,
                available: true
            },
            cas_catalog::GeometryLink {
                level: Some(2),
                key: missing_mesh,
                available: false
            },
        ]
    );

    Command::new(assert_cmd::cargo::cargo_bin!("s3inspect"))
        .env_remove("OPENHOOD_GAME_DIR")
        .env_remove("OPENHOOD_USER_DIR")
        .arg("cas-parts")
        .arg(root.path())
        .arg("--cache")
        .arg(root.path().join("parts.idx"))
        .assert()
        .success()
        .stdout(format!(
            "CASP\tCategory\tLODs\tLinks\tMissing\tUnknown\tGEOM\tMissing GEOM\tBad VPXY\n{part}\tTop\t0\t3\t1\t1\t2\t1\t0\n"
        ));
    Ok(())
}

fn write_package(path: &Path, resources: &[(Tgi, Vec<u8>)]) -> anyhow::Result<()> {
    let mut writer = PackageWriter::new();
    for (key, bytes) in resources {
        writer.add(*key, bytes, true)?;
    }
    fs::write(path, writer.finish()?)?;
    Ok(())
}

fn part_bytes(category: u32) -> Vec<u8> {
    let mut body = vec![0; 10]; // Preset count, empty name, priority, reserved.
    body.extend(category.to_le_bytes());
    body.extend([0; 12]);
    body.extend([255, 255, 2, 255, 255, 255]);
    body.extend([0; 4]);
    body.extend([1, 0, 0]); // One visual proxy and no CASP LOD info.
    body.extend([1, 1, 0, 0, 0, 0, 0]); // One diffuse reference and empty shoe material.
    let keys = [key(types::VPXY), key(types::TXTC), key(0x1234_5678)];
    let mut part = 18u32.to_le_bytes().to_vec();
    part.extend((body.len() as u32).to_le_bytes());
    part.extend(body);
    part.push(keys.len() as u8);
    for key in keys {
        part.extend(key.instance.to_le_bytes());
        part.extend(key.group.to_le_bytes());
        part.extend(key.type_id.to_le_bytes());
    }
    part
}

fn proxy_bytes(keys: &[Tgi]) -> Vec<u8> {
    let mut body = vec![1, 0, 2, keys.len() as u8]; // One type-zero entry at LOD 2.
    for index in 0..keys.len() as u32 {
        body.extend(index.to_le_bytes());
    }
    body.extend([0; 30]); // Bounds and footprint flag.
    let mut proxy = b"VPXY".to_vec();
    proxy.extend(4u32.to_le_bytes());
    proxy.extend((body.len() as u32 + 4).to_le_bytes());
    proxy.extend((4 + keys.len() as u32 * 16).to_le_bytes());
    proxy.extend(body);
    proxy.extend((keys.len() as u32).to_le_bytes());
    for key in keys {
        proxy.extend(key.type_id.to_le_bytes());
        proxy.extend(key.group.to_le_bytes());
        proxy.extend(key.instance.to_le_bytes());
    }
    proxy
}
