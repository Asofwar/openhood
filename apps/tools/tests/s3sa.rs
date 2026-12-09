use std::{fs, path::PathBuf};

use assert_cmd::Command;
use oh_dbpf::{Package, PackageWriter, Tgi};
use oh_formats::{clr, s3sa, types};
use predicates::{prelude::*, str::contains};
use proptest::prelude::*;

const KEY: Tgi = Tgi {
    type_id: 0x073f_aa07,
    group: 0,
    instance: 4,
};
const MODULE: &str = "Fixture.dll";
const VERSION: &str = "v2.0.50727";

#[test]
fn decodes_both_headers_and_reads_the_module_table() {
    for version in [1, 2] {
        let image = pe_image(false);
        let parsed = s3sa::parse(&wrap(version, &image)).unwrap();
        assert_eq!(parsed.version, version);
        assert_eq!(
            parsed.game_version.as_deref(),
            (version == 2).then_some("fixture")
        );
        assert_eq!(parsed.reserved, 0x1234_5678);
        assert_eq!(parsed.checksum, [0x5a; 64]);
        assert_eq!(parsed.blocks.len(), 3);
        assert_eq!(parsed.image, image);
        assert_eq!(parsed.metadata.module_name, MODULE);
        assert_eq!(parsed.metadata.version, VERSION);
    }
    let image = pe_image(true);
    assert_eq!(
        s3sa::parse(&wrap(2, &image)).unwrap().metadata.module_name,
        MODULE
    );
}

#[test]
fn rejects_missing_pe_cli_and_module_fields() {
    let image = pe_image(false);
    let packed = wrap(2, &image);
    for end in 0..packed.len() {
        assert!(s3sa::parse(&packed[..end]).is_err(), "truncation at {end}");
    }
    for offset in [
        0,
        0x80,
        0x98 + 96 + 14 * 8 + 2,
        0x200,
        0x200 + 8,
        0x260,
        0x2b0 + 30,
    ] {
        let mut invalid = image.clone();
        invalid[offset] ^= 0x80;
        assert!(
            s3sa::parse(&wrap(1, &invalid)).is_err(),
            "corruption at {offset:#x}"
        );
    }
}

#[test]
fn inventories_in_memory_and_extracts_only_when_requested() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let bin = dir.path().join("Game/Bin");
    fs::create_dir_all(&bin)?;
    let image = pe_image(false);
    let mut writer = PackageWriter::new();
    writer.add(KEY, &wrap(2, &image), true)?;
    fs::write(bin.join("sample.package"), writer.finish()?)?;
    let output = dir.path().join("output");
    command()
        .arg("assemblies")
        .arg(dir.path())
        .current_dir(dir.path())
        .assert()
        .success()
        .stdout(
            contains(KEY.to_string())
                .and(contains("sample.package"))
                .and(contains(MODULE))
                .and(contains(VERSION)),
        );
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);

    command()
        .args(["assemblies", "--extract"])
        .arg(&output)
        .arg(dir.path())
        .assert()
        .success();
    let extracted = output.join("073FAA07_00000000_0000000000000004.dll");
    assert_eq!(fs::read(&extracted)?, image);
    command()
        .args(["assemblies", "--extract"])
        .arg(&output)
        .arg(dir.path())
        .assert()
        .failure();
    assert_eq!(fs::read(&extracted)?, image);
    command()
        .args(["assemblies", "--help"])
        .assert()
        .success()
        .stdout(contains("Never commit"));
    Ok(())
}

#[test]
fn native_api_reports_both_import_kinds_marshaling_and_library_references() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let bin = dir.path().join("Game/Bin");
    fs::create_dir_all(&bin)?;
    let image = native_fixture();
    let parsed = clr::inventory(&image)?;
    assert_eq!(parsed.declared_types, ["Fixture.Native"]);
    assert_eq!(parsed.references, ["mscorlib"]);
    assert_eq!(parsed.native_methods.len(), 2);
    assert_eq!(
        parsed.native_methods[0].module.as_deref(),
        Some("test_native")
    );
    assert_eq!(
        parsed.native_methods[0].entry_point.as_deref(),
        Some("native_fn")
    );
    assert_eq!(parsed.native_methods[0].signature, "int32(string)");
    assert_eq!(parsed.native_methods[0].metadata_token, 0x0600_0001);
    assert_eq!(
        parsed.native_methods[0].shape.result,
        clr::TypeShape::Primitive(clr::PrimitiveType::I32)
    );
    assert_eq!(
        parsed.native_methods[0].shape.parameters,
        [clr::TypeShape::Primitive(clr::PrimitiveType::String)]
    );
    assert_eq!(parsed.native_methods[1].metadata_token, 0x0600_0002);
    assert_eq!(parsed.native_methods[0].pinvoke_flags, Some(0x0202));
    assert_eq!(
        parsed.native_methods[0].parameters[0].marshal.as_deref(),
        Some(&[0x14][..])
    );
    assert!(parsed.native_methods[1].internal_call);
    assert_eq!(parsed.library_references.len(), 2);
    assert_eq!(parsed.library_references[1].class, "System.Object");
    assert_eq!(
        parsed.library_references[1].member.as_deref(),
        Some(".ctor")
    );
    let mut writer = PackageWriter::new();
    writer.add(KEY, &wrap(2, &image), true)?;
    fs::write(bin.join("fixture.package"), writer.finish()?)?;
    let templates = dir.path().join("templates");
    let output = command()
        .arg("native-api")
        .arg(dir.path())
        .args(["--format", "json", "--templates"])
        .arg(&templates)
        .assert()
        .success();
    let json: serde_json::Value = serde_json::from_slice(&output.get_output().stdout)?;
    assert_eq!(json["assemblies"][0]["counts"]["pinvoke"], 1);
    assert_eq!(json["assemblies"][0]["counts"]["internal_call"], 1);
    assert_eq!(
        json["assemblies"][0]["native_methods"][0]["parameters"][0]["marshal"],
        "14"
    );
    assert!(fs::read_to_string(templates.join("Fixture.Native.md"))?.contains("## Назначение"));
    command()
        .arg("native-api")
        .arg(dir.path())
        .arg("--templates")
        .arg(&templates)
        .assert()
        .failure();
    command()
        .arg("native-api")
        .arg(dir.path())
        .assert()
        .success()
        .stdout(contains("Base-library references").and(contains("native_fn")));
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn installed_native_api_matches_known_counts() -> anyhow::Result<()> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR")
        .ok_or_else(|| anyhow::anyhow!("set OPENHOOD_GAME_DIR"))?;
    let output = command()
        .arg("native-api")
        .arg(root)
        .args(["--format", "json"])
        .assert()
        .success();
    let report: serde_json::Value = serde_json::from_slice(&output.get_output().stdout)?;
    let assemblies = report["assemblies"].as_array().unwrap();
    assert_eq!(assemblies.len(), 10);
    let scriptcore = assemblies
        .iter()
        .find(|assembly| assembly["name"] == "ScriptCore")
        .unwrap();
    let counts = &scriptcore["counts"];
    let engine: u64 = counts["by_module"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(name, _)| matches!(name.as_str(), "Sims3Common" | "Sims3Common.dll"))
        .map(|(_, count)| count.as_u64().unwrap())
        .sum();
    assert_eq!(counts["pinvoke"], 1930);
    assert_eq!(engine, 1786);
    assert_eq!(counts["internal_call"], 2);
    assert!(scriptcore["library_references"].as_array().unwrap().len() > 100);
    println!(
        "Scanned {} assemblies. ScriptCore P/Invoke: 1930; Sims3Common: {engine}.",
        assemblies.len()
    );
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn installed_game_bin_contains_ten_managed_assemblies() -> anyhow::Result<()> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR")
        .ok_or_else(|| anyhow::anyhow!("set OPENHOOD_GAME_DIR"))?;
    let bin = PathBuf::from(root).join("Game/Bin");
    let mut count = 0;
    let mut modules = std::collections::BTreeSet::new();
    let mut versions = std::collections::BTreeMap::new();
    let mut implicit = 0;
    for path in ["gameplay.package", "scripts.package", "simcore.package"] {
        let package = Package::open(bin.join(path))?;
        for entry in package
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == types::S3SA)
        {
            let bytes = package.read(entry)?;
            let assembly = s3sa::parse(&bytes)
                .map_err(|error| anyhow::anyhow!("{path} {}: {error}", entry.tgi))?;
            assert_eq!(assembly.metadata.version, VERSION);
            modules.insert(assembly.metadata.module_name);
            *versions.entry(assembly.version).or_insert(0usize) += 1;
            implicit += assembly
                .blocks
                .iter()
                .filter(|&&block| block & 1 != 0)
                .count();
            count += 1;
        }
    }
    println!("decoded {count} assemblies in 3 packages; wrapper versions: {versions:?}; implicit blocks: {implicit}");
    assert_eq!(count, 10);
    assert_eq!(modules.len(), count);
    Ok(())
}

fn command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_s3inspect"))
}

fn pe_image(wide: bool) -> Vec<u8> {
    let mut pe = vec![0; 3 * 512];
    pe[..2].copy_from_slice(b"MZ");
    word(&mut pe, 0x3c, 0x80);
    pe[0x80..0x84].copy_from_slice(b"PE\0\0");
    half(&mut pe, 0x86, 1); // Number of sections.
    let (optional_size, dirs) = if wide { (240, 112) } else { (224, 96) };
    half(&mut pe, 0x94, optional_size);
    let opt = 0x98;
    half(&mut pe, opt, if wide { 0x20b } else { 0x10b });
    word(&mut pe, opt + dirs - 4, 16);
    word(&mut pe, opt + dirs + 14 * 8, 0x2000);
    word(&mut pe, opt + dirs + 14 * 8 + 4, 72);
    let section = opt + usize::from(optional_size);
    word(&mut pe, section + 8, 512); // Virtual size.
    word(&mut pe, section + 12, 0x2000); // Virtual address.
    word(&mut pe, section + 16, 512); // Raw size.
    word(&mut pe, section + 20, 0x200); // Raw file offset.
    word(&mut pe, 0x200, 72); // CLI header.
    word(&mut pe, 0x200 + 8, 0x2060); // Metadata RVA.
    word(&mut pe, 0x200 + 12, 0xb0);

    let root = 0x260;
    pe[root..root + 4].copy_from_slice(b"BSJB");
    half(&mut pe, root + 4, 1);
    half(&mut pe, root + 6, 1);
    word(&mut pe, root + 12, 12);
    pe[root + 16..root + 16 + VERSION.len()].copy_from_slice(VERSION.as_bytes());
    half(&mut pe, root + 30, 2);
    word(&mut pe, root + 32, 0x50);
    word(&mut pe, root + 36, 38);
    pe[root + 40..root + 43].copy_from_slice(b"#~\0");
    word(&mut pe, root + 44, 0x90);
    word(&mut pe, root + 48, 16);
    pe[root + 52..root + 61].copy_from_slice(b"#Strings\0");
    let tables = root + 0x50;
    pe[tables + 4] = 2;
    pe[tables + 7] = 1;
    pe[tables + 8] = 1; // Only table zero, Module.
    word(&mut pe, tables + 24, 1);
    half(&mut pe, tables + 30, 1); // Name index in #Strings.
    pe[root + 0x91..root + 0x91 + MODULE.len()].copy_from_slice(MODULE.as_bytes());
    pe
}

fn native_fixture() -> Vec<u8> {
    let mut image = pe_image(false);
    let mut strings = vec![0];
    let mut add = |s: &str| {
        let index = strings.len() as u16;
        strings.extend(s.bytes());
        strings.push(0);
        index
    };
    let module = add("Fixture.dll");
    let class = add("Native");
    let namespace = add("Fixture");
    let assembly = add("ScriptCore");
    let pinvoke = add("Invoke");
    let internal = add("Internal");
    let argument = add("text");
    let entry = add("native_fn");
    let library = add("test_native");
    let mscorlib = add("mscorlib");
    let system = add("System");
    let object = add("Object");
    let ctor = add(".ctor");
    let blobs = [0, 4, 0, 1, 8, 0x0e, 3, 0, 0, 1, 3, 0x20, 0, 1, 1, 0x14];
    let valid_ids = [0, 1, 2, 6, 8, 10, 13, 26, 28, 32, 35];
    let valid: u64 = valid_ids.iter().map(|id| 1u64 << id).sum();
    let mut tables = vec![0; 24];
    tables[4] = 2;
    tables[7] = 1;
    tables[8..16].copy_from_slice(&valid.to_le_bytes());
    for id in valid_ids {
        tables.extend((if id == 6 { 2u32 } else { 1u32 }).to_le_bytes());
    }
    // A pair of u16s also encodes a four-byte column when its value fits.
    for row in [
        &[0, module, 0, 0, 0][..],
        &[6, object, system],
        &[0, 0, class, namespace, 5, 1, 1],
        &[0, 0, 0x80, 0x2016, pinvoke, 1, 1],
        &[0, 0, 0x1000, 0x16, internal, 6, 2],
        &[0x2000, 1, argument],
        &[9, ctor, 10],
        &[3, 14],
        &[library],
        &[0x0202, 3, entry, 1],
        &[0, 0, 1, 0, 0, 0, 0, 0, 0, assembly, 0],
        &[2, 0, 0, 0, 0, 0, 0, mscorlib, 0, 0],
    ] {
        tables.extend(row.iter().flat_map(|value| value.to_le_bytes()));
    }
    let root = 0x260;
    image[root + 32..].fill(0);
    half(&mut image, root + 30, 3);
    let mut header = root + 32;
    let mut offset = 80;
    for (name, bytes) in [
        (b"#~\0".as_slice(), tables.as_slice()),
        (b"#Strings\0", strings.as_slice()),
        (b"#Blob\0", &blobs),
    ] {
        word(&mut image, header, offset as u32);
        word(&mut image, header + 4, bytes.len() as u32);
        image[header + 8..header + 8 + name.len()].copy_from_slice(name);
        image[root + offset..root + offset + bytes.len()].copy_from_slice(bytes);
        header += 8 + name.len().next_multiple_of(4);
        offset += bytes.len().next_multiple_of(4);
    }
    word(&mut image, 0x200 + 12, offset as u32);
    image
}

fn wrap(version: u8, image: &[u8]) -> Vec<u8> {
    let mut resource = vec![version];
    if version > 1 {
        resource.extend(7u32.to_le_bytes());
        resource.extend("fixture".encode_utf16().flat_map(u16::to_le_bytes));
    }
    let table = [
        0x0123_4567_89ab_cde0u64,
        0x0fed_cba9_8765_4320,
        0x0371_84a2_0b26_1301, // The final block is implicit zeroes.
    ];
    let key: Vec<_> = table.into_iter().flat_map(u64::to_le_bytes).collect();
    resource.extend(0x1234_5678u32.to_le_bytes());
    resource.extend([0x5a; 64]);
    resource.extend(3u16.to_le_bytes());
    resource.extend_from_slice(&key);
    let mut cursor = (table.into_iter().sum::<u64>() as usize) & (key.len() - 1);
    for &plain in &image[..1024] {
        let encrypted = plain ^ key[cursor];
        resource.push(encrypted);
        cursor = (cursor + usize::from(encrypted)) % key.len();
    }
    resource
}

fn half(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn word(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

proptest! {
    #[test]
    fn malformed_assemblies_do_not_panic(
        input in prop::collection::vec(any::<u8>(), 0..2048),
        edits in prop::collection::vec((any::<usize>(), any::<u8>()), 0..20),
    ) {
        let _ = s3sa::parse(&input);
        let _ = clr::inventory(&input);
        let mut image = native_fixture();
        let len = image.len();
        for (offset, value) in edits {
            image[offset % len] = value;
        }
        let _ = s3sa::parse(&wrap(2, &image));
        let _ = clr::inventory(&image);
    }
}
