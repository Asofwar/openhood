use std::fs;

use assert_cmd::Command;
use oh_assets::catalog::{resolve_object, Catalog};
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::types;
use oh_render::preview::PixelLayout;
use oh_tools::viewer_data::{catalog_items, load_preview, parse_key, TextureOptions};
use oh_vfs::{GameInstall, Vfs};
use predicates::prelude::*;

#[test]
fn resolves_catalog_entry_and_finds_its_localized_name() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let packages = root.path().join("GameData/Shared/Packages");
    fs::create_dir_all(&packages)?;
    let object = key(types::OBJD);
    let mesh = key(types::MLOD);
    let texture = key(types::DDS);
    let objk = key(types::OBJK);
    let proxy = key(types::VPXY);

    let mut writer = PackageWriter::new();
    writer.add(object, &catalog_entry(objk, texture), true)?;
    let mut object_key = vec![0, 1];
    push(&mut object_key, &[8]);
    object_key.extend(b"modelKey\x01");
    push(&mut object_key, &[0]);
    object_key.push(0);
    writer.add(objk, &keyed(7, object_key, &[proxy]), true)?;
    let mut proxy_body = vec![1, 1];
    push(&mut proxy_body, &[0]);
    proxy_body.extend([0; 30]);
    let mut proxy_bytes = b"VPXY".to_vec();
    proxy_bytes.extend(keyed(4, proxy_body, &[mesh]));
    writer.add(proxy, &proxy_bytes, true)?;
    writer.add(mesh, &triangle(), true)?;
    writer.add(texture, &diffuse_image(), true)?;
    let localized = "Handmade fixture";
    let mut table = b"STBL\x02\0\0\x01\0\0\0\0\0\0\0\0\0".to_vec();
    table.extend(7u64.to_le_bytes());
    push(&mut table, &[localized.len() as u32]);
    table.extend(localized.encode_utf16().flat_map(u16::to_le_bytes));
    writer.add(key(types::STBL), &table, true)?;
    fs::write(packages.join("test.package"), writer.finish()?)?;

    let install = GameInstall::discover(root.path())?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let resolved = resolve_object(&vfs, object)?;
    assert!(resolved.in_buy_catalog());
    assert_eq!(resolved.name, localized);
    assert_eq!(resolved.mesh_tgi, Some(mesh));
    assert_eq!(resolved.lods.into_iter().collect::<Vec<_>>(), [mesh]);
    assert_eq!(resolved.diffuse.into_iter().collect::<Vec<_>>(), [texture]);
    let catalog = Catalog::new(&vfs, 0)?;
    assert_eq!(catalog_items(&vfs, &catalog)?[0].name, localized);

    // A patch removes an object: one byte with the size of a removed entry.
    let mut writer = PackageWriter::new();
    writer.add(
        Tgi {
            instance: 2,
            ..object
        },
        &[0],
        false,
    )?;
    let mut patch = writer.finish()?;
    let size = patch.len() - 8;
    patch[size..size + 4].fill(0xff);
    let patch_path = root.path().join("patch.package");
    fs::write(&patch_path, patch)?;
    let mut sources = install.sources().to_vec();
    sources.push(oh_vfs::Source::new(patch_path, 1000));
    let patched = Vfs::new(sources)?;
    assert_eq!(patched.iter_type(types::OBJD).count(), 2);
    let names = catalog_items(&patched, &Catalog::new(&patched, 0)?)?;
    assert_eq!(names.len(), 1);

    let key = parse_key(&object.to_string()).unwrap();
    let preview = load_preview(
        &vfs,
        &catalog,
        key,
        TextureOptions {
            bc: true,
            max_dimension: 8192,
        },
    )?;
    assert_eq!(preview.model, mesh);
    assert_eq!(preview.lods[0].materials, [Some(0)]);
    assert_eq!(preview.lods[0].mesh.triangles, [0, 1, 2]);
    assert_eq!(preview.texture_keys, [texture]);
    assert_eq!(preview.images[0].layout, PixelLayout::Bc1);

    let out = Command::new(assert_cmd::cargo::cargo_bin!("s3inspect"))
        .arg("objects")
        .arg(root.path())
        .args(["--find", "hANDmADE"])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!(
            "{object}\t{mesh}\t42\tComfort\t\"{localized}\""
        )));
    assert_eq!(
        String::from_utf8_lossy(&out.get_output().stdout)
            .lines()
            .count(),
        2
    );
    Command::new(assert_cmd::cargo::cargo_bin!("s3inspect"))
        .arg("objects")
        .arg(root.path())
        .args(["--find", "absent"])
        .assert()
        .success()
        .stdout("OBJD\tModel\tPrice\tCategory\tName\n");
    Ok(())
}

fn catalog_entry(objk: Tgi, diffuse: Tgi) -> Vec<u8> {
    let mut material = vec![255, 0, 0];
    push(&mut material, &[1]);
    material.extend([0x14, 3, 0]); // Multiplier, local key index 0.
    push(&mut material, &[0]);

    let mut body = 1u32.to_le_bytes().to_vec();
    body.push(1);
    push(&mut body, &[10 + material.len() as u32 + 20]);
    body.extend(0x42u16.to_le_bytes()); // Binary Complate tag.
    push(&mut body, &[4 + material.len() as u32, 20]);
    body.extend(material);
    push(&mut body, &[1]);
    body.extend(tgi(diffuse));
    push(&mut body, &[0]); // Material trailer.

    body.push(0); // Instance name.
    push(&mut body, &[0x0f]);
    body.extend(7u64.to_le_bytes());
    body.extend([0; 10]); // Description key, internal name, description.
    push(&mut body, &[42f32.to_bits(), 0, 0]);
    body.push(1); // ShowInCatalog.
    body.extend([0; 29]);
    push(&mut body, &[0]); // OBJK key index.
    body.extend([0; 38]);
    push(&mut body, &[0x800]);
    body.extend([0; 28]);
    keyed(0x21, body, &[objk])
}

fn triangle() -> Vec<u8> {
    let chunks = [
        (
            types::MLOD,
            tagged(
                b"MLOD",
                &[
                    0x201,
                    1,
                    88,
                    0,
                    0,
                    0x1000_0001,
                    0x1000_0002,
                    0x1000_0003,
                    3,
                    0,
                    0,
                    0,
                    0,
                    3,
                    1,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                ],
            ),
        ),
        (0x01d0_e723, tagged(b"VRTF", &[2, 12, 1, 0, 2 << 16])),
        (
            0x01d0_e6fb,
            tagged(
                b"VBUF",
                &[
                    0x101,
                    0,
                    0,
                    0,
                    0,
                    0,
                    1f32.to_bits(),
                    0,
                    0,
                    0,
                    1f32.to_bits(),
                    0,
                ],
            ),
        ),
        (0x01d0_e70f, tagged(b"IBUF", &[0x101, 1, 0, 1 << 16, 1])),
    ];
    let mut bytes = Vec::new();
    push(&mut bytes, &[3, 1, 0, 0, chunks.len() as u32]);
    for (kind, _) in &chunks {
        bytes.extend(1u64.to_le_bytes());
        push(&mut bytes, &[*kind, 0]);
    }
    let mut offset = bytes.len() + chunks.len() * 8;
    for (_, chunk) in &chunks {
        push(&mut bytes, &[offset as u32, chunk.len() as u32]);
        offset += chunk.len();
    }
    for (_, chunk) in chunks {
        bytes.extend(chunk);
    }
    bytes
}

fn diffuse_image() -> Vec<u8> {
    let mut bytes = vec![0; 136];
    bytes[..4].copy_from_slice(b"DDS ");
    bytes[84..88].copy_from_slice(b"DXT1");
    for (offset, value) in [
        (4, 124u32),
        (8, 0x1007),
        (12, 4),
        (16, 4),
        (76, 32),
        (80, 4),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

fn key(type_id: u32) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance: 1,
    }
}

fn tgi(key: Tgi) -> [u8; 16] {
    let mut bytes = [0; 16];
    bytes[..4].copy_from_slice(&key.type_id.to_le_bytes());
    bytes[4..8].copy_from_slice(&key.group.to_le_bytes());
    bytes[8..].copy_from_slice(&key.instance.to_le_bytes());
    bytes
}

fn keyed(version: u32, body: Vec<u8>, keys: &[Tgi]) -> Vec<u8> {
    let mut bytes = Vec::new();
    push(
        &mut bytes,
        &[version, 4 + body.len() as u32, 4 + keys.len() as u32 * 16],
    );
    bytes.extend(body);
    push(&mut bytes, &[keys.len() as u32]);
    bytes.extend(keys.iter().flat_map(|key| tgi(*key)));
    bytes
}

fn tagged(tag: &[u8; 4], words: &[u32]) -> Vec<u8> {
    let mut bytes = tag.to_vec();
    push(&mut bytes, words);
    bytes
}

fn push(bytes: &mut Vec<u8>, words: &[u32]) {
    bytes.extend(words.iter().flat_map(|word| word.to_le_bytes()));
}
