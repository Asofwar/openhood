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

/// An installation with a full build of the base game and of three packs, and
/// the patches of four levels under the base game.
fn patched_install(root: &Path) {
    let full = |path: &str, priority: i32| {
        package(
            &root
                .join(path)
                .join("GameData/Shared/Packages/FullBuild.package"),
            &[(KEY, path.as_bytes(), false), (OTHER, b"full", false)],
        );
        fs::write(
            root.join(path).join("GameData/Shared/Resource.cfg"),
            format!("Priority {priority}\nPackedFile Packages/FullBuild*.package\n"),
        )
        .unwrap();
    };
    for (path, priority) in [("", -798), ("EP1", -792), ("EP3", -768)] {
        full(path, priority);
    }
    for (level, priority) in [(2, -791), (4, -779), (6, -767)] {
        patch(
            &root.join("GameData/Shared/DeltaPackages"),
            level,
            priority,
            b"base",
        );
    }
}

fn patch(directory: &Path, level: u32, priority: i32, tag: &[u8]) {
    let name = format!("p{level:02}/DeltaBuild_p{level:02}.package");
    let own = Tgi {
        instance: level.into(),
        ..OTHER
    };
    package(
        &directory.join(&name),
        &[(own, tag, false), (KEY, tag, false)],
    );
    let config = format!("# patch\nPriority {priority}\nPackedFile {name}\nGroup 0x1 Audio\n");
    fs::write(directory.join(format!("p{level:02}.cfg")), config).unwrap();
}

fn mounted(root: &Path, index: &Path) -> Vfs {
    let install = GameInstall::discover(root).unwrap();
    Vfs::with_cache(install.sources().to_vec(), index).unwrap()
}

#[test]
fn a_patch_lies_above_the_full_build_of_its_pack_only() {
    let temp = tempfile::tempdir().unwrap();
    patched_install(temp.path());
    let vfs = mounted(temp.path(), &temp.path().join("index"));
    let level = |level| {
        vfs.get(&Tgi {
            instance: level,
            ..OTHER
        })
    };
    // No patch of a pack that is not installed.
    assert!(level(2).is_some() && level(4).is_none() && level(6).is_some());
    let owner = |key| vfs.source(&vfs.get(&key).unwrap()).unwrap();
    assert!(owner(KEY).0.ends_with("p06/DeltaBuild_p06.package"));
    // The patch belongs to its pack, whose other resources stay.
    assert_eq!(owner(KEY).1, "EP3");
    assert_eq!(owner(OTHER).1, "EP3");
}

#[test]
fn a_patch_below_another_pack_does_not_reach_its_resources() {
    let temp = tempfile::tempdir().unwrap();
    patched_install(temp.path());
    fs::remove_file(temp.path().join("GameData/Shared/DeltaPackages/p06.cfg")).unwrap();
    let vfs = mounted(temp.path(), &temp.path().join("index"));
    assert_eq!(vfs.read(&vfs.get(&KEY).unwrap()).unwrap().as_ref(), b"EP3");
}

#[test]
fn the_latest_pack_replaces_single_patches_of_the_base_game() {
    let temp = tempfile::tempdir().unwrap();
    patched_install(temp.path());
    let tag = |vfs: &Vfs, instance| {
        let row = vfs.get(&Tgi { instance, ..OTHER }).unwrap();
        vfs.read(&row).unwrap().into_owned()
    };
    // A copy in an earlier pack is never mounted.
    patch(
        &temp.path().join("EP1/GameData/Shared/DeltaPackages"),
        2,
        -791,
        b"ep1",
    );
    let vfs = mounted(temp.path(), &temp.path().join("earlier"));
    assert_eq!(tag(&vfs, 2), b"base");
    patch(
        &temp.path().join("EP3/GameData/Shared/DeltaPackages"),
        2,
        -791,
        b"ep3",
    );
    let vfs = mounted(temp.path(), &temp.path().join("latest"));
    assert_eq!(
        (tag(&vfs, 2), tag(&vfs, 6)),
        (b"ep3".to_vec(), b"base".to_vec())
    );
}

#[test]
fn an_unknown_line_of_a_patch_config_mounts_nothing_and_stops_nothing() {
    let temp = tempfile::tempdir().unwrap();
    patched_install(temp.path());
    let config = temp.path().join("GameData/Shared/DeltaPackages/p06.cfg");
    let file = "PackedFile p06/DeltaBuild_p06.package\n";
    let top = |text: String| {
        fs::write(&config, text).unwrap();
        let vfs = mounted(temp.path(), &temp.path().join("index"));
        vfs.read(&vfs.get(&KEY).unwrap()).unwrap().into_owned()
    };
    // Without a known priority the package has no place.
    for lost in ["", "Priority high\n", "Priority -767\nSelect Language\n"] {
        assert_eq!(top(format!("{lost}{file}")), b"EP3", "{lost}");
    }
    let odd = format!("Scan ../x\nSelect Language\nPriority 9\nEnd\nPriority -767\n{file}");
    assert_eq!(top(odd), b"base");
}

#[test]
fn among_equal_priorities_the_package_mounted_first_wins() {
    let temp = tempfile::tempdir().unwrap();
    let packages = temp.path().join("GameData/Shared/Packages");
    // By name without regard to case, as the directory lists them.
    for (name, bytes) in [
        ("FullBuild0", b"0"),
        ("Fullbuild1", b"1"),
        ("FullBuild2", b"2"),
    ] {
        package(
            &packages.join(name).with_extension("package"),
            &[(KEY, bytes, false)],
        );
    }
    fs::write(
        temp.path().join("GameData/Shared/Resource.cfg"),
        "Priority 1\nPackedFile Packages/FullBuild*.package\n",
    )
    .unwrap();
    let top = |vfs: &Vfs| vfs.read(&vfs.get(&KEY).unwrap()).unwrap().into_owned();
    assert_eq!(top(&mounted(temp.path(), &temp.path().join("index"))), b"0");

    // A mod: the earlier line first, whatever the names. Mods lie above the
    // store content of the same priority.
    let user = temp.path().join("user");
    for (path, bytes) in [
        ("Mods/Packages/z.package", b"z"),
        ("Mods/Packages/a/a.package", b"a"),
        ("DCCache/dcdb0.dbc", b"d"),
    ] {
        package(&user.join(path), &[(KEY, bytes, false)]);
    }
    let config = "Priority 500\nPackedFile Packages/*.package\nPackedFile Packages/*/*.package\n";
    fs::write(user.join("Mods/Resource.cfg"), config).unwrap();
    let install = GameInstall::discover(temp.path()).unwrap();
    let install = install.with_user_content(&user).unwrap();
    let vfs = Vfs::with_cache(install.sources().to_vec(), &temp.path().join("user-index"));
    assert_eq!(top(&vfs.unwrap()), b"z");
}

/// The game mounts the whole store as one database below its own data.
#[test]
fn a_store_copy_loses_to_the_game_and_to_every_mod_above_it() {
    let temp = tempfile::tempdir().unwrap();
    let only_store = Tgi {
        instance: KEY.instance + 100,
        ..KEY
    };
    let top = |name: &str, path: &str, config: Option<(&str, &str)>| {
        let game = temp.path().join(name);
        let user = game.join("user");
        fs::create_dir_all(game.join("GameData")).unwrap();
        package(&game.join(path), &[(KEY, b"other", false)]);
        for (file, bytes) in [("dcdb0", b"0"), ("dcdb1", b"1")] {
            let path = user.join("DCCache").join(file).with_extension("dbc");
            package(&path, &[(KEY, bytes, false), (only_store, bytes, false)]);
        }
        if let Some((path, text)) = config {
            fs::create_dir_all(game.join(path).parent().unwrap()).unwrap();
            fs::write(game.join(path), text).unwrap();
        }
        let install = GameInstall::discover(&game).unwrap();
        let install = install.with_user_content(&user).unwrap();
        let vfs = Vfs::with_cache(install.sources().to_vec(), &game.join("index")).unwrap();
        let store = vfs.read(&vfs.get(&only_store).unwrap()).unwrap();
        // Which store file wins is not known; the last one stays.
        assert_eq!(store.as_ref(), b"1", "{name}");
        vfs.read(&vfs.get(&KEY).unwrap()).unwrap().into_owned()
    };
    let shared = "GameData/Shared/Packages/FullBuild0.package";
    let config = "GameData/Shared/Resource.cfg";
    let rule = "Priority -799\nPackedFile Packages/*.package\n";
    assert_eq!(top("game", shared, Some((config, rule))), b"other");
    let gameplay = "Game/Bin/Gameplay/GameplayData.package";
    assert_eq!(top("gameplay", gameplay, None), b"other");
    let [path, config] = [shared, config].map(|path| format!("EP1/{path}"));
    let rule = rule.replace("799", "792");
    assert_eq!(top("pack", &path, Some((&config, &rule))), b"other");
    let patches = "GameData/Shared/DeltaPackages";
    let path = format!("{patches}/p01/DeltaBuild0_p01.package");
    let config = format!("{patches}/p01.cfg");
    let rule = "Priority -795\nPackedFile p01/*.package\n";
    assert_eq!(top("patch", &path, Some((&config, rule))), b"other");

    let path = "user/Mods/Packages/mod.package";
    for (priority, bytes) in [
        (1000, &b"other"[..]),
        (0, b"other"),
        (-1100, b"other"),
        // Mods are mounted before the store.
        (-1200, b"other"),
        (-1201, b"1"),
        (i32::MIN, b"1"),
    ] {
        let rule = format!("Priority {priority}\nPackedFile Packages/*.package\n");
        let config = Some(("user/Mods/Resource.cfg", rule.as_str()));
        assert_eq!(top(&format!("mod {priority}"), path, config), bytes);
    }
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

#[test]
fn a_damaged_user_package_is_left_out_and_a_damaged_game_package_is_an_error() {
    let temp = tempfile::tempdir().unwrap();
    let game = temp.path().join("game");
    let user = temp.path().join("user");
    package(&game.join("GameData/a.package"), &[(KEY, b"game", false)]);
    for (file, bytes) in [("Mods/Packages/b", b"b"), ("Mods/Packages/d", b"d")] {
        let key = Tgi {
            instance: u64::from(bytes[0]),
            ..KEY
        };
        package(
            &user.join(file).with_extension("package"),
            &[(key, bytes, false), (OTHER, bytes, false)],
        );
    }
    package(&user.join("DCCache/b.dbc"), &[(OTHER, b"store", false)]);
    let mount = |game: &Path| {
        let install = GameInstall::discover(game).unwrap();
        let install = install.with_user_content(&user).unwrap();
        Vfs::with_cache(install.sources().to_vec(), &temp.path().join("index"))
    };
    assert_eq!(mount(&game).unwrap().len(), 4);

    let damaged = [
        user.join("Mods/Packages/a.package"),
        user.join("Mods/Packages/c.package"),
        user.join("DCCache/a.dbc"),
    ];
    for path in &damaged {
        fs::write(path, b"not a package").unwrap();
    }
    // The second mount cannot take the index of the first for a complete one.
    for _ in 0..2 {
        let vfs = mount(&game).unwrap();
        assert_eq!(vfs.len(), 4);
        assert_eq!(vfs.package_counts()["Mods"], 2);
        assert_eq!(vfs.package_counts()["DCCache"], 1);
        assert_eq!(vfs.copy_count(&OTHER).unwrap(), 3);
        assert_eq!(
            vfs.read_copy(&OTHER, 2).unwrap().unwrap().as_ref(),
            b"store"
        );
        for instance in [KEY.instance, u64::from(b'b'), u64::from(b'd')] {
            let row = vfs.get(&Tgi { instance, ..KEY }).unwrap();
            vfs.read(&row).unwrap();
        }
        let mut seen = 0;
        vfs.visit_physical_type(KEY.type_id, |_, _, _| seen += 1)
            .unwrap();
        assert_eq!(seen, 3);
    }

    fs::write(game.join("GameData/b.package"), b"not a package").unwrap();
    assert!(mount(&game).is_err());
}

/// A game package and two mods that replace its resource, the first of them
/// under a rule of `Resource.cfg`.
fn modded(root: &Path) -> impl Fn() -> anyhow::Result<Vfs> {
    let game = root.join("game");
    let user = root.join("user");
    let index = root.join("index");
    package(&game.join("GameData/a.package"), &[(KEY, b"game", false)]);
    for name in ["Mods/Packages/a", "Mods/Packages/deep/b"] {
        let file = user.join(name).with_extension("package");
        package(&file, &[(KEY, name.as_bytes(), false)]);
    }
    fs::write(
        user.join("Mods/Resource.cfg"),
        "Priority 500\nPackedFile Packages/*.package\nPackedFile Packages/*/*.package\n",
    )
    .unwrap();
    move || {
        let install = GameInstall::discover(&game)?.with_user_content(&user)?;
        Vfs::with_cache(install.sources().to_vec(), &index)
    }
}

fn winner(vfs: &Vfs) -> String {
    let bytes = vfs.read(&vfs.get(&KEY).unwrap()).unwrap().into_owned();
    String::from_utf8(bytes).unwrap()
}

#[cfg(windows)]
#[test]
fn a_locked_mod_is_left_out_even_when_the_index_is_cached() {
    use std::os::windows::fs::OpenOptionsExt;

    let temp = tempfile::tempdir().unwrap();
    let mount = modded(temp.path());
    assert_eq!(winner(&mount().unwrap()), "Mods/Packages/a");
    assert!(mount().unwrap().cache_hit());

    let mut lock = OpenOptions::new();
    lock.read(true).write(true).share_mode(0);
    let mods = temp.path().join("user/Mods/Packages");
    let first = lock.open(mods.join("a.package")).unwrap();
    let vfs = mount().unwrap();
    assert_eq!(winner(&vfs), "Mods/Packages/deep/b");
    assert_eq!(vfs.copy_count(&KEY).unwrap(), 2);
    drop(vfs);

    let second = lock.open(mods.join("deep/b.package")).unwrap();
    assert_eq!(winner(&mount().unwrap()), "game");
    // The next start does not build the index again while the mods stay away.
    assert!(mount().unwrap().cache_hit());

    drop((first, second));
    assert_eq!(winner(&mount().unwrap()), "Mods/Packages/a");
}

#[test]
fn a_bad_line_of_the_mod_config_leaves_out_the_mods_and_not_the_game() {
    let temp = tempfile::tempdir().unwrap();
    let mount = modded(temp.path());
    let config = temp.path().join("user/Mods/Resource.cfg");
    let rule = "PackedFile Packages/*.package\n";
    // The game reads the number like `wcstol`, and gives up the whole file
    // when there is none.
    for (line, expected) in [
        ("Priority 500;", "Mods/Packages/a"),
        ("Priority 0x1F4", "Mods/Packages/a"),
        ("Priority -99999999999", "game"),
        ("Priority abc", "game"),
        ("Priority 500 ; my mods", "game"),
        ("Priority", "game"),
        ("Priority 500\nPackedFile \"Packages/a.package", "game"),
        (
            "Priority 500\nPackedFile Packages/[a.package",
            "Mods/Packages/a",
        ),
        (
            "Priority 500\nPackedFile Packages/b**c.package",
            "Mods/Packages/a",
        ),
    ] {
        fs::write(&config, format!("{line}\n{rule}")).unwrap();
        assert_eq!(winner(&mount().unwrap()), expected, "{line}");
    }
}

#[cfg(windows)]
#[test]
fn an_unreadable_folder_of_mods_costs_only_its_own_packages() {
    let temp = tempfile::tempdir().unwrap();
    let mount = modded(temp.path());
    let folder = temp.path().join("user/Mods/Packages/deep");
    let access = |change: [&str; 2]| {
        let done = std::process::Command::new("icacls")
            .arg(&folder)
            .args(change)
            .output()
            .unwrap();
        assert!(done.status.success());
    };
    access(["/deny", "*S-1-1-0:(RD)"]);
    let denied = fs::read_dir(&folder).is_err();
    let mounted = mount();
    access(["/remove:d", "*S-1-1-0"]);
    assert!(denied, "the folder is still readable");
    let vfs = mounted.unwrap();
    assert_eq!(winner(&vfs), "Mods/Packages/a");
    assert_eq!(vfs.copy_count(&KEY).unwrap(), 2);
}

#[test]
fn documents_and_settings_of_a_world_are_found_in_no_other_world() {
    let temp = tempfile::tempdir().unwrap();
    let document = Tgi {
        type_id: 0x0333_406C,
        group: 0,
        instance: 7,
    };
    let common = Tgi {
        instance: 8,
        ..document
    };
    let picture = Tgi {
        type_id: 0x00B2_D882,
        ..document
    };
    let sky = Tgi {
        group: 0x0076_A684,
        ..picture
    };
    let settings = Tgi {
        type_id: 0x1F88_6EAD,
        ..document
    };
    let base = temp.path().join("base.package");
    package(&base, &[(common, b"game", false)]);
    let world = temp.path().join("Town.world");
    package(
        &world,
        &[
            (picture, b"picture", false),
            (sky, b"sky", false),
            (settings, b"town", false),
            (document, b"town", false),
            (common, b"town", false),
        ],
    );
    let sources = vec![Source::new(&base, 0), Source::new(&world, 1)];
    let index = temp.path().join("index");
    // The second mount reads the kept index.
    for cached in [false, true] {
        let vfs = Vfs::with_cache(sources.clone(), &index).unwrap();
        assert_eq!(vfs.cache_hit(), cached);
        for key in [document, sky, settings] {
            assert!(vfs.find(&key).is_none(), "{key}");
        }
        assert_eq!(vfs.copy_count(&common).unwrap(), 1);
        let read = |key| vfs.read(&vfs.get(key).unwrap()).unwrap().into_owned();
        assert_eq!(read(&common), b"game");
        assert_eq!(read(&picture), b"picture");
    }
}
