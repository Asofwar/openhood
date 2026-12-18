use std::{
    fs::{self, FileTimes, OpenOptions},
    path::Path,
    time::Duration,
};

use oh_dbpf::{PackageWriter, Tgi};
use oh_vfs::{GameInstall, Source, Vfs};

const KEY: Tgi = Tgi {
    type_id: 0x1234,
    group: 1,
    instance: 7,
};
const OTHER: Tgi = Tgi {
    type_id: 0x5678,
    group: 1,
    instance: 7,
};

fn package(path: &Path, entries: &[(Tgi, &[u8], bool)]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut writer = PackageWriter::new();
    for &(key, data, compressed) in entries {
        writer.add(key, data, compressed).unwrap();
    }
    fs::write(path, writer.finish().unwrap()).unwrap();
}

#[test]
fn higher_priority_wins_and_types_are_indexed() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("a.package");
    let mods = temp.path().join("mods");
    package(&base, &[(KEY, b"base", false), (OTHER, b"other", false)]);
    package(&mods.join("nested/b.package"), &[(KEY, b"mod", true)]);
    let vfs = Vfs::with_cache(
        vec![Source::new(mods, 500), Source::new(base, 0)],
        &temp.path().join("index"),
    )
    .unwrap();
    assert_eq!(vfs.len(), 2);
    assert_eq!(vfs.overrides(), 1);
    assert!(vfs.package_wins_all(&KEY).unwrap());
    assert!(!vfs.package_wins_all(&OTHER).unwrap());
    assert_eq!(
        vfs.iter_type(KEY.type_id)
            .map(|entry| entry.tgi())
            .collect::<Vec<_>>(),
        [KEY]
    );
    let resource = vfs.get(&KEY).unwrap();
    assert_eq!(vfs.read(&resource).unwrap().as_ref(), b"mod");
    assert!(matches!(
        vfs.read(&vfs.get(&OTHER).unwrap()).unwrap(),
        std::borrow::Cow::Borrowed(_)
    ));
}

#[test]
fn physical_copies_survive_a_cache_hit_and_exclude_other_groups() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("index");
    let other = Tgi { group: 2, ..KEY };
    let mut sources = Vec::new();
    for (priority, bytes) in [(0, b"base"), (9, b"high"), (1, b"next")] {
        let path = dir.path().join(format!("{priority}.package"));
        package(
            &path,
            &[(KEY, bytes, priority == 1), (other, b"other", false)],
        );
        sources.push(Source::new(path, priority));
    }
    for hit in [false, true] {
        let vfs = Vfs::with_cache(sources.clone(), &cache).unwrap();
        assert_eq!(vfs.cache_hit(), hit);
        assert_eq!(vfs.copy_count(&KEY).unwrap(), 3);
        assert_eq!(vfs.copy_count(&OTHER).unwrap(), 0);
        for (index, bytes) in [b"high", b"next", b"base"].into_iter().enumerate() {
            assert_eq!(vfs.read_copy(&KEY, index).unwrap().unwrap().as_ref(), bytes);
        }
        assert!(vfs.read_copy(&KEY, 3).unwrap().is_none());
        assert_eq!(vfs.read(&vfs.get(&KEY).unwrap()).unwrap().as_ref(), b"high");
    }
}

#[test]
fn cache_uses_size_time_and_source_order() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("a.package");
    let alternate = temp.path().join("b.package");
    let cache = temp.path().join("index");
    package(&file, &[(KEY, b"old", false)]);
    package(&alternate, &[(KEY, b"alternate", false)]);
    let initial = vec![Source::new(&file, 10), Source::new(&alternate, 0)];
    assert!(!Vfs::with_cache(initial.clone(), &cache)
        .unwrap()
        .cache_hit());
    assert!(Vfs::with_cache(initial.clone(), &cache)
        .unwrap()
        .cache_hit());

    let stamp = file.metadata().unwrap().modified().unwrap();
    let original_size = file.metadata().unwrap().len();
    package(&file, &[(OTHER, b"new", false)]);
    OpenOptions::new()
        .write(true)
        .open(&file)
        .unwrap()
        .set_times(FileTimes::new().set_modified(stamp + Duration::from_secs(2)))
        .unwrap();
    assert_eq!(file.metadata().unwrap().len(), original_size);
    let vfs = Vfs::with_cache(initial.clone(), &cache).unwrap();
    assert!(!vfs.cache_hit());
    assert_eq!(
        vfs.read(&vfs.get(&KEY).unwrap()).unwrap().as_ref(),
        b"alternate"
    );
    assert_eq!(
        vfs.read(&vfs.get(&OTHER).unwrap()).unwrap().as_ref(),
        b"new"
    );
    drop(vfs);

    let changed = vec![Source::new(&file, 10), Source::new(&alternate, 20)];
    assert!(!Vfs::with_cache(changed, &cache).unwrap().cache_hit());
    let prior_time = file.metadata().unwrap().modified().unwrap();
    let initial_size = file.metadata().unwrap().len();
    assert!(!Vfs::with_cache(initial.clone(), &cache)
        .unwrap()
        .cache_hit());
    package(&file, &[(OTHER, b"longer", false)]);
    OpenOptions::new()
        .write(true)
        .open(&file)
        .unwrap()
        .set_times(FileTimes::new().set_modified(prior_time))
        .unwrap();
    assert_ne!(file.metadata().unwrap().len(), initial_size);
    assert_eq!(file.metadata().unwrap().modified().unwrap(), prior_time);
    assert!(!Vfs::with_cache(initial, &cache).unwrap().cache_hit());
}

#[test]
fn discovers_addons_and_applies_mod_config_priorities() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("game");
    let user = temp.path().join("profile");
    package(
        &root.join("GameData/Shared/Packages/FullBuild0.package"),
        &[(KEY, b"base", false)],
    );
    package(
        &root.join("EP2/GameData/Shared/Packages/FullBuild.package"),
        &[(KEY, b"ep2", false)],
    );
    package(
        &root.join("EP10/GameData/Shared/Packages/FullBuild.package"),
        &[(KEY, b"ep10", false)],
    );
    package(
        &root.join("Mods/Overrides/not-user-content.package"),
        &[(KEY, b"wrong root", false)],
    );
    package(
        &user.join("Mods/Packages/normal.package"),
        &[(KEY, b"normal", false)],
    );
    package(
        &user.join("Mods/Packages/nested/ignored.package"),
        &[(OTHER, b"ignored", false)],
    );
    package(
        &user.join("Mods/Overrides/high.package"),
        &[(KEY, b"override", false)],
    );
    package(
        &user.join("DCCache/custom.dbc"),
        &[(OTHER, b"store", false)],
    );
    fs::write(user.join("Mods/Resource.cfg"), "Priority 500\nPackedFile Packages/*.package\nPriority 1000\nPackedFile \"Overrides/*.package\"\n").unwrap();

    let base = GameInstall::discover(&root).unwrap();
    let vfs = Vfs::with_cache(base.sources().to_vec(), &temp.path().join("base-index")).unwrap();
    assert_eq!(vfs.read(&vfs.get(&KEY).unwrap()).unwrap().as_ref(), b"ep10");
    let install = base.with_user_content(&user).unwrap();
    let vfs = Vfs::with_cache(install.sources().to_vec(), &temp.path().join("full-index")).unwrap();
    assert_eq!(vfs.package_counts().values().sum::<usize>(), 6);
    let store = vfs.get(&OTHER).unwrap();
    assert_eq!(vfs.read(&store).unwrap().as_ref(), b"store");
    let (path, product) = vfs.source(&store).unwrap();
    assert!(path.ends_with("DCCache/custom.dbc"));
    assert_eq!(product, "DCCache");
    assert!(vfs.has_source(&KEY, |s| s == "EP10").unwrap());
    assert!(vfs.has_source(&KEY, |s| s == "Mods").unwrap());
    assert!(!vfs.has_source(&KEY, |s| s == "DCCache").unwrap());
    assert!(vfs.has_source(&OTHER, |s| s == "DCCache").unwrap());
    assert_eq!(
        vfs.read(&vfs.get(&KEY).unwrap()).unwrap().as_ref(),
        b"override"
    );
}

#[test]
fn mounts_only_the_named_profile_preset_package_at_priority_zero() {
    let temp = tempfile::tempdir().unwrap();
    let game = temp.path().join("game");
    let profile = temp.path().join("profile");
    let cache = temp.path().join("index");
    package(
        &game.join("GameData/base.package"),
        &[(KEY, b"base", false)],
    );
    package(
        &profile.join("unrelated.package"),
        &[(OTHER, b"wrong", false)],
    );
    package(
        &profile.join("nested/userPresets.package"),
        &[(OTHER, b"nested", false)],
    );
    let discover = || GameInstall::discover_with_user_content(&game, Some(&profile)).unwrap();
    let without = discover();
    assert_eq!(without.sources().len(), 1);
    assert!(!profile.join("userPresets.package").exists());
    let path = profile.join("UserPresets.PACKAGE");
    package(&path, &[(KEY, b"profile", true), (OTHER, b"preset", false)]);
    let before = fs::read(&path).unwrap();
    package(
        &profile.join("Mods/Overrides/override.package"),
        &[(OTHER, b"mod", false)],
    );
    let install = discover();
    assert_eq!(install.sources().len(), 3);
    let source = install
        .sources()
        .iter()
        .find(|s| s.path().ends_with("UserPresets.PACKAGE"))
        .unwrap();
    assert_eq!(source.priority(), 0);
    let vfs = Vfs::with_cache(install.sources().to_vec(), &cache).unwrap();
    let resource = vfs.get(&KEY).unwrap();
    assert_eq!(vfs.source(&resource).unwrap().1, "userPresets.package");
    assert_eq!(vfs.read(&resource).unwrap().as_ref(), b"profile");
    assert_eq!(
        vfs.read(&vfs.get(&OTHER).unwrap()).unwrap().as_ref(),
        b"mod"
    );
    drop(vfs);
    assert_eq!(fs::read(&path).unwrap(), before);

    let exact = profile.join("userPresets.package");
    if !exact.exists() {
        package(&exact, &[(KEY, b"exact", false)]);
        let install = discover();
        assert_eq!(install.sources().len(), 3);
        let vfs = Vfs::with_cache(install.sources().to_vec(), &cache).unwrap();
        assert_eq!(
            vfs.read(&vfs.get(&KEY).unwrap()).unwrap().as_ref(),
            b"exact"
        );
    }
}

#[test]
fn rebuilds_invalid_cache() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("main.package");
    let cache = temp.path().join("index");
    package(&source, &[(KEY, b"valid", false)]);
    let sources = vec![Source::new(source, 0)];
    assert!(!Vfs::with_cache(sources.clone(), &cache)
        .unwrap()
        .cache_hit());
    let file = OpenOptions::new().write(true).open(&cache).unwrap();
    let length = file.metadata().unwrap().len();
    file.set_len(length - 24).unwrap();
    drop(file);
    assert!(!Vfs::with_cache(sources.clone(), &cache)
        .unwrap()
        .cache_hit());
    assert!(Vfs::with_cache(sources, &cache).unwrap().cache_hit());
}

#[test]
fn never_overwrites_a_package_at_the_cache_path() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("game.package");
    package(&file, &[(KEY, b"keep", false)]);
    let original = fs::read(&file).unwrap();
    let result = Vfs::rebuild_with_cache(vec![Source::new(&file, 0)], &file);
    assert!(result.is_err());
    assert_eq!(fs::read(&file).unwrap(), original);
}

#[test]
fn instance_matches_follow_package_priority_across_groups() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("base.package");
    let addon = temp.path().join("addon.package");
    let pack = Tgi {
        group: 0x7801,
        ..KEY
    };
    let shadowed = Tgi {
        group: 0x0801,
        ..KEY
    };
    let unrelated = Tgi { instance: 8, ..KEY };
    package(
        &base,
        &[
            (KEY, b"base", false),
            (shadowed, b"old", false),
            (unrelated, b"x", false),
        ],
    );
    package(&addon, &[(shadowed, b"new", false), (pack, b"pack", false)]);
    let vfs = Vfs::new(vec![Source::new(base, 0), Source::new(addon, 10)]).unwrap();
    let matches: Vec<_> = vfs
        .instance_matches(KEY.type_id, KEY.instance)
        .iter()
        .map(|entry| (entry.tgi(), vfs.read(entry).unwrap().into_owned()))
        .collect();
    assert_eq!(
        matches,
        [
            (shadowed, b"new".to_vec()),
            (pack, b"pack".to_vec()),
            (KEY, b"base".to_vec()),
        ]
    );
    assert!(vfs.instance_matches(OTHER.type_id, 9).is_empty());
}

#[test]
fn type_by_precedence_meets_higher_packages_first_in_index_order() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("base.package");
    let addon = temp.path().join("addon.package");
    let low = Tgi { instance: 1, ..KEY };
    let shared = Tgi { instance: 2, ..KEY };
    let late = Tgi { instance: 9, ..KEY };
    let early = Tgi { instance: 3, ..KEY };
    package(
        &base,
        &[
            (low, b"low", false),
            (shared, b"old", false),
            (OTHER, b"x", false),
        ],
    );
    package(
        &addon,
        &[
            (late, b"late", false),
            (shared, b"new", false),
            (early, b"early", false),
        ],
    );
    let vfs = Vfs::with_cache(
        vec![Source::new(base, 0), Source::new(addon, 10)],
        &temp.path().join("index"),
    )
    .unwrap();
    let order: Vec<_> = vfs
        .type_by_precedence(KEY.type_id)
        .iter()
        .map(|entry| (entry.tgi(), vfs.read(entry).unwrap().into_owned()))
        .collect();
    assert_eq!(
        order,
        [
            (late, b"late".to_vec()),
            (shared, b"new".to_vec()),
            (early, b"early".to_vec()),
            (low, b"low".to_vec()),
        ]
    );
}

#[test]
fn a_lookup_opens_the_paired_key_only_when_the_exact_one_is_absent() {
    const CLIP: u32 = 0x6b20_c4f3;
    const MODL: u32 = 0x0166_1233;
    let key = |type_id, group, instance| Tgi {
        type_id,
        group,
        instance,
    };
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("a.package");
    package(
        &base,
        &[
            (key(CLIP, 0x0800_0000, 1), b"paired", false),
            (key(CLIP, 0, 2), b"exact", false),
            (key(CLIP, 0x0800_0000, 2), b"twin", false),
            (key(CLIP, 0x0200_0000, 3), b"other", false),
            (key(CLIP, 0x4800_0000, 4), b"upper", false),
            (key(MODL, 0x0800_0000, 0x0800_0005), b"model", false),
        ],
    );
    let vfs = Vfs::new(vec![Source::new(base, 0)]).unwrap();
    let read = |asked: Tgi| {
        vfs.find(&asked)
            .map(|found| (found.tgi(), vfs.read(&found).unwrap().into_owned()))
    };
    // The exact lookup still misses a resource kept only under its pair.
    assert!(vfs.get(&key(CLIP, 0, 1)).is_none());
    assert_eq!(
        read(key(CLIP, 0, 1)),
        Some((key(CLIP, 0x0800_0000, 1), b"paired".to_vec()))
    );
    assert_eq!(
        read(key(CLIP, 0, 2)),
        Some((key(CLIP, 0, 2), b"exact".to_vec()))
    );
    assert_eq!(read(key(CLIP, 0, 3)), None);
    assert_eq!(read(key(CLIP, 0x4000_0000, 4)), None);
    // A model type pairs a small instance together with the group.
    assert_eq!(
        read(key(MODL, 0, 5)).map(|found| found.1),
        Some(b"model".to_vec())
    );
    assert_eq!(read(key(CLIP, 0, 0x0800_0005)), None);
    assert_eq!(vfs.iter().count(), vfs.len());
}
