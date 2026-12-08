use std::{fs, path::Path};

use assert_cmd::Command;
use oh_dbpf::{PackageWriter, Tgi};
use predicates::prelude::*;

const FIRST: &str = "0000000A:00000000:0000000000000001";
const SECOND: &str = "0000000B:00000000:0000000000000002";
const STORED: &[u8] = b"original";
const COMPRESSED: &[u8] = &[25; 80];

fn fixture(path: &Path) {
    let mut writer = PackageWriter::new();
    for (type_id, instance, data, compressed) in [(10, 1, STORED, false), (11, 2, COMPRESSED, true)]
    {
        writer
            .add(
                Tgi {
                    type_id,
                    group: 0,
                    instance,
                },
                data,
                compressed,
            )
            .unwrap();
    }
    let mut bytes = writer.finish().unwrap();
    let index = u32::from_le_bytes(bytes[64..68].try_into().unwrap()) as usize;
    // The first record omits the shared group and uses the observed stored-entry marker.
    bytes[index + 28..index + 32].copy_from_slice(&u32::MAX.to_le_bytes());
    fs::write(path, bytes).unwrap();
}

fn inspect() -> Command {
    Command::new(assert_cmd::cargo::cargo_bin!("s3inspect"))
}

#[test]
fn exports_a_texture_as_png_without_clobbering_output() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("game");
    let packages = root.join("GameData/Shared/Packages");
    fs::create_dir_all(&packages).unwrap();
    let mut dds = vec![0; 128];
    dds[..4].copy_from_slice(b"DDS ");
    for (offset, value) in [
        (4, 124u32),
        (8, 0x1007),
        (12, 2),
        (16, 2),
        (76, 32),
        (80, 4),
    ] {
        dds[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    dds[84..88].copy_from_slice(b"DXT1");
    dds.extend([0, 0xf8, 0xe0, 7, 0, 0, 0, 0]);

    let key = Tgi {
        type_id: oh_formats::types::DDS,
        group: 0,
        instance: 1,
    };
    let mut writer = PackageWriter::new();
    writer.add(key, &dds, true).unwrap();
    fs::write(
        packages.join("FullBuild0.package"),
        writer.finish().unwrap(),
    )
    .unwrap();
    let output = temp.path().join("preview.png");
    let cache = temp.path().join("textures.idx");
    let run = || {
        let mut cli = inspect();
        cli.arg("texture")
            .arg(&root)
            .arg(key.to_string())
            .arg("--cache")
            .arg(&cache)
            .arg("-o")
            .arg(&output);
        cli
    };
    run().assert().success();
    let bytes = fs::read(&output).unwrap();
    let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .unwrap()
        .to_rgba8();
    assert_eq!(decoded.dimensions(), (2, 2));
    assert_eq!(decoded.as_raw(), &[255, 0, 0, 255].repeat(4));
    run().assert().failure();
    assert_eq!(fs::read(&output).unwrap(), bytes);
}

#[test]
fn named_types_and_localized_string_search() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("game");
    let packs = root.join("GameData/Shared/Packages");
    fs::create_dir_all(&packs).unwrap();
    let file = packs.join("strings.package");
    let mut writer = PackageWriter::new();
    for (instance, text) in [
        (0x1200_1020_0000_0001, "СТРОКА\nс продолжением"),
        (0x1200_0000_0000_0010, "строка с меньшим приоритетом"),
        (0x0000_0000_0000_0001, "строка другого языка"),
    ] {
        let mut bytes = b"STBL\x02\0\0\x01\0\0\0\0\0\0\0\0\0".to_vec();
        bytes.extend(7u64.to_le_bytes());
        bytes.extend((text.encode_utf16().count() as u32).to_le_bytes());
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        writer
            .add(
                Tgi {
                    type_id: 0x2205_57da,
                    group: 0,
                    instance,
                },
                &bytes,
                true,
            )
            .unwrap();
    }
    fs::write(&file, writer.finish().unwrap()).unwrap();
    inspect()
        .arg("list")
        .arg(&file)
        .assert()
        .success()
        .stdout(predicate::str::contains("220557DA:").and(predicate::str::contains("STBL")));
    inspect()
        .arg("stats")
        .arg(&file)
        .assert()
        .success()
        .stdout(predicate::str::contains("220557DA  STBL"));
    let result = inspect()
        .arg("strings")
        .arg(&root)
        .args(["--lang", "ru", "--find", "строка", "--cache"])
        .arg(temp.path().join("test.idx"))
        .assert()
        .success();
    let text = std::str::from_utf8(&result.get_output().stdout).unwrap();
    assert_eq!(text.lines().count(), 1);
    assert!(text.contains("0000000000000007"));
    assert!(text.contains("СТРОКА\\n"));
}

#[test]
fn vfs_stats_reports_installed_packages_and_uses_a_cache() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("game");
    let base = root.join("GameData/Shared/Packages");
    let expansion = root.join("EP1/GameData/Shared/Packages");
    fs::create_dir_all(&base).unwrap();
    fs::create_dir_all(&expansion).unwrap();
    fixture(&base.join("FullBuild0.package"));
    fixture(&expansion.join("FullBuild1.package"));
    let cache = temp.path().join("test.idx");
    inspect()
        .arg("vfs-stats")
        .env("OPENHOOD_GAME_DIR", &root)
        .env_remove("OPENHOOD_USER_DIR")
        .arg("--cache")
        .arg(&cache)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Packages: 2")
                .and(predicate::str::contains("Unique TGI: 2"))
                .and(predicate::str::contains("Overrides: 2"))
                .and(predicate::str::contains("Cached index:")),
        );
    assert!(cache.is_file());
}

#[test]
fn vfs_stats_uses_the_configured_user_data_and_prefers_the_flag() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("game");
    let base = root.join("GameData");
    let from_env = temp.path().join("environment");
    let store = from_env.join("DCCache");
    let from_flag = temp.path().join("explicit");
    let library = from_flag.join("Library");
    for folder in [&base, &store, &library] {
        fs::create_dir_all(folder).unwrap();
    }
    fixture(&base.join("FullBuild0.package"));
    fixture(&store.join("custom.dbc"));
    fixture(&library.join("lot.package"));
    inspect()
        .args(["vfs-stats", "--cache"])
        .arg(temp.path().join("index"))
        .env("OPENHOOD_GAME_DIR", &root)
        .env("OPENHOOD_USER_DIR", &from_env)
        .assert()
        .success()
        .stdout(predicate::str::contains("DCCache: 1"));
    inspect()
        .args(["vfs-stats", "--cache"])
        .arg(temp.path().join("index"))
        .arg("--user-dir")
        .arg(&from_flag)
        .env("OPENHOOD_GAME_DIR", &root)
        .env("OPENHOOD_USER_DIR", &from_env)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Library: 1").and(predicate::str::contains("DCCache").not()),
        );
}

fn entry_name(tgi: &str) -> String {
    if cfg!(windows) {
        tgi.replace(':', "_")
    } else {
        tgi.to_owned()
    }
}

#[test]
fn lists_entries_and_filters_json_lines() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("source.package");
    fixture(&file);
    inspect()
        .arg("list")
        .arg(&file)
        .assert()
        .success()
        .stdout(predicate::str::contains(FIRST).and(predicate::str::contains(SECOND)));
    let result = inspect()
        .arg("list")
        .arg(&file)
        .args(["--type", "0x0b", "--json"])
        .assert()
        .success();
    let text = std::str::from_utf8(&result.get_output().stdout).unwrap();
    assert_eq!(text.lines().count(), 1);
    let entry: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(entry["tgi"], SECOND);
    assert_eq!(entry["mem_size"], 80);
    assert_eq!(entry["compressed"], true);
    assert!(entry["file_size"].as_u64().unwrap() < 80);
}

#[test]
fn extracts_a_single_decoded_resource() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("source.package");
    let output = temp.path().join("output.bin");
    fixture(&file);
    inspect()
        .arg("extract")
        .arg(&file)
        .arg(SECOND.to_ascii_lowercase())
        .arg("-o")
        .arg(&output)
        .assert()
        .success();
    assert_eq!(fs::read(&output).unwrap(), COMPRESSED);
    inspect()
        .arg("extract")
        .arg(&file)
        .arg(FIRST)
        .arg("-o")
        .arg(&output)
        .assert()
        .failure();
    assert_eq!(fs::read(&output).unwrap(), COMPRESSED);
}

#[test]
fn extracts_all_or_only_the_selected_type() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("source.package");
    let all = temp.path().join("all");
    let filtered = temp.path().join("filtered");
    fixture(&file);
    inspect()
        .arg("extract-all")
        .arg(&file)
        .arg("-o")
        .arg(&all)
        .assert()
        .success();
    assert_eq!(fs::read(all.join(entry_name(FIRST))).unwrap(), STORED);
    assert_eq!(fs::read(all.join(entry_name(SECOND))).unwrap(), COMPRESSED);
    inspect()
        .arg("extract-all")
        .arg(&file)
        .arg("-o")
        .arg(&filtered)
        .args(["--type", "a"])
        .assert()
        .success();
    assert_eq!(fs::read(filtered.join(entry_name(FIRST))).unwrap(), STORED);
    assert!(!filtered.join(entry_name(SECOND)).exists());
}

#[test]
fn stats_aggregates_recursive_packages_and_counts_failures() {
    let temp = tempfile::tempdir().unwrap();
    let nested = temp.path().join("nested");
    fs::create_dir(&nested).unwrap();
    let single = temp.path().join("first.package");
    fixture(&single);
    fixture(&nested.join("second.PACKAGE"));
    fs::write(nested.join("skipped.txt"), b"ignored").unwrap();
    inspect()
        .arg("stats")
        .arg(&single)
        .assert()
        .success()
        .stdout(predicate::str::contains("Files: 1").and(predicate::str::contains("Entries: 2")));
    inspect()
        .arg("stats")
        .arg(temp.path())
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Files: 2")
                .and(predicate::str::contains("Entries: 4"))
                .and(predicate::str::contains("Memory bytes: 176"))
                .and(predicate::str::contains("Errors: 0")),
        );
    fs::write(nested.join("broken.package"), b"invalid").unwrap();
    inspect()
        .arg("stats")
        .arg(temp.path())
        .assert()
        .failure()
        .stdout(predicate::str::contains("Files: 3").and(predicate::str::contains("Errors: 1")))
        .stderr(predicate::str::contains("broken.package"));
}

#[test]
fn reports_bad_keys_and_missing_resources() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("source.package");
    let output = temp.path().join("missing.bin");
    fixture(&file);
    inspect()
        .arg("extract")
        .arg(&file)
        .arg("1:2:3")
        .arg("-o")
        .arg(&output)
        .assert()
        .failure();
    inspect()
        .arg("extract")
        .arg(&file)
        .arg("FFFFFFFF:00000000:0000000000000000")
        .arg("-o")
        .arg(&output)
        .assert()
        .failure()
        .stderr(predicate::str::contains("not found"));
    assert!(!output.exists());
    inspect()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("repository"));
}
