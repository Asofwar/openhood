//! What a new game reads from an installed `.world` package.
//!
//! The counterpart of [`crate::save_slot`] for a start without a save: the
//! package itself is the only source, and there is no household.

use std::borrow::Cow;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{save_native, save_objects};

use crate::save_handles::new_game;
use crate::save_slot::SAVE_OBJECTS_KEY;
use crate::saved_world_objects::resource_substitutions;
use crate::sky_time::{self, SkyTimes};
use crate::world_load::metadata;
use crate::world_name::{self, WorldIdentity};

struct WorldSource {
    file_name: String,
    package: Package,
    identity: WorldIdentity,
    /// Localization key of the title. Not every installed world has one.
    title: Option<Arc<[u16]>>,
    sky_times: SkyTimes,
    load_version: u16,
}

impl WorldSource {
    /// `shared_sky` supplies the `SkyCommon.ini` of the installation for a
    /// world without its own.
    fn read(
        path: &Path,
        package: Package,
        shared_sky: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Result<Self> {
        let part = |name: Option<&std::ffi::OsStr>| name?.to_str().map(str::to_owned);
        let file_name = part(path.file_name()).context("invalid world file name")?;
        let stem = part(path.file_stem()).context("invalid world file name")?;
        let load_version = resource_substitutions::world_load_version(&package)?;
        ensure!(
            resource_substitutions::uses_modern_group_reader(load_version),
            "world description version {load_version} predates separate object managers"
        );
        // Each container brings its own table. One table for the whole world is
        // the layout of a save.
        ensure!(
            unique(&package, save_native::NATIVE_PAYLOAD_KEY)?.is_none(),
            "the world has the native object table of a save"
        );
        Ok(Self {
            identity: world_name::for_world(&package, &stem)?,
            title: metadata::package_name(&package)?,
            sky_times: sky_time::for_world(&package, shared_sky)?,
            file_name,
            package,
            load_version,
        })
    }

    /// The graph of the global object group. The lots have none before their
    /// first load.
    fn objects(&self) -> Result<Cow<'_, [u8]>> {
        unique(&self.package, SAVE_OBJECTS_KEY)?.context("missing world script object graph")
    }
}

fn unique(package: &Package, key: Tgi) -> Result<Option<Cow<'_, [u8]>>> {
    let mut entries = package.entries().iter().filter(|entry| entry.tgi == key);
    let Some(entry) = entries.next() else {
        return Ok(None);
    };
    ensure!(entries.next().is_none(), "duplicate world resource {key}");
    Ok(Some(package.read(entry)?))
}

/// Reads the source of a new game, places its objects and starts their scripts.
pub(crate) fn start(path: &Path) -> Result<()> {
    ensure!(
        !new_game::world_is_prepared(),
        "unload the running world before starting another one"
    );
    let package = Package::open(path).context("open the world")?;
    let world = WorldSource::read(path, package, sky_time::shared)?;
    let objects = world.objects()?.into_owned();
    let graph = save_objects::parse(&objects).context("index world script objects")?;
    let title = world.title.as_deref().map(String::from_utf16_lossy);
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tRead the world of a new game from {} (name {:#010x}, type {}, title {}, sunrise {}, sunset {}, description version {}, {} script object records)",
        world.file_name,
        world.identity.name,
        world.identity.world_type,
        title.as_deref().unwrap_or("none"),
        world.sky_times.sunrise,
        world.sky_times.sunset,
        world.load_version,
        graph.record_count()
    );
    let name = path.file_stem().and_then(|name| name.to_str());
    let staged = new_game::stage(&world.package, name, &graph).context("place the objects")?;
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tPlaced the world of a new game ({} objects, {} on lots, {} scripts to restore, {} scripts to create, {} objects without a script class, {} containers outside the manager lists)",
        staged.reader.object_count(),
        staged.located,
        staged.reader.bindings().len(),
        staged.to_create.len(),
        staged.without_class,
        staged.unlisted
    );
    let WorldSource {
        file_name,
        package,
        identity,
        title,
        sky_times,
        ..
    } = world;
    let facts = new_game::WorldFacts {
        file_name,
        identity,
        title,
        sky_times,
    };
    new_game::start(path, Arc::new(package), facts, objects, staged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;

    const HEADER: Tgi = Tgi {
        type_id: 0x9062_4c1b,
        group: 0,
        instance: 1,
    };
    const SKY: Tgi = Tgi {
        type_id: 0x1f88_6ead,
        group: 0,
        instance: 0x5e20_253a_f53e_517f,
    };

    fn world(resources: &[(Tgi, &[u8])]) -> Result<Package> {
        let mut writer = PackageWriter::new();
        for (key, bytes) in resources {
            writer.add(*key, bytes, true)?;
        }
        Ok(Package::from_bytes(writer.finish()?)?)
    }

    fn no_sky() -> Option<Vec<u8>> {
        None
    }

    #[test]
    fn a_new_game_uses_the_records_of_its_world() -> Result<()> {
        let identity = Tgi {
            type_id: 0x296a_6258,
            group: 0,
            instance: 1,
        };
        let title = Tgi {
            type_id: 0xd9bd_0909,
            ..identity
        };
        let package = world(&[
            (HEADER, &[14, 0]),
            (identity, &[1, 0, 7, 0, 0, 0, 3, 0, 0, 0]),
            (title, &[2, 0, 0, 0, b'T', 0, b'k', 0]),
            (SKY, b"[MiscSkyParams]\nSunriseTime=5\n"),
            (SAVE_OBJECTS_KEY, b"graph"),
        ])?;
        let source = WorldSource::read(Path::new("worlds/Town.world"), package, || {
            panic!("the world has its own sky")
        })?;
        assert_eq!(source.file_name, "Town.world");
        assert_eq!((source.identity.name, source.identity.world_type), (7, 3));
        assert_eq!(source.title.as_deref(), Some(&[84, 107][..]));
        assert_eq!(source.sky_times.sunrise, 5.0);
        assert_eq!(source.load_version, 14);
        assert_eq!(source.objects()?.as_ref(), b"graph");
        Ok(())
    }

    #[test]
    fn a_world_without_records_uses_its_file_name_and_the_shared_sky() -> Result<()> {
        let package = world(&[(HEADER, &[13, 0])])?;
        let source = WorldSource::read(Path::new("Sunset Valley.world"), package, || {
            Some(b"[MiscSkyParams]\nSunsetTime=19\n".to_vec())
        })?;
        assert_eq!(
            (source.identity.name, source.identity.world_type),
            (0x0859_db3c, 0)
        );
        assert_eq!(source.title, None);
        assert_eq!(source.sky_times.sunset, 19.0);
        assert!(source.objects().is_err());
        Ok(())
    }

    #[test]
    fn names_what_a_new_game_cannot_read() -> Result<()> {
        let sky = (SKY, &b"[MiscSkyParams]\n"[..]);
        for (resources, expected) in [
            (vec![sky], "missing base world load header"),
            (
                vec![(HEADER, &[6, 0][..]), sky],
                "world description version 6 predates separate object managers",
            ),
            (
                vec![
                    (HEADER, &[14, 0][..]),
                    sky,
                    (save_native::NATIVE_PAYLOAD_KEY, b"NOBJ"),
                ],
                "the world has the native object table of a save",
            ),
            (vec![(HEADER, &[14, 0][..])], "no SkyCommon.ini"),
        ] {
            let error = WorldSource::read(Path::new("Town.world"), world(&resources)?, no_sky)
                .err()
                .context("expected a refusal")?;
            assert!(format!("{error:#}").contains(expected), "{error:#}");
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR, and OPENHOOD_USER_DIR for store worlds"]
    fn every_installed_world_is_a_source_of_a_new_game() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let install = oh_vfs::GameInstall::discover_with_user_content(Path::new(&root), None)?;
        let mut worlds = 0;
        for path in install.sources().iter().map(|source| source.path()) {
            if !path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("world"))
            {
                continue;
            }
            let source = WorldSource::read(path, Package::open(path)?, sky_time::shared)
                .with_context(|| path.display().to_string())?;
            assert!(source.identity.name > 0, "{}", source.file_name);
            // The live window needs a complete list of the lots.
            let lots = crate::SavedLotSelection::first_lot(path.to_path_buf())
                .and_then(|first| first.world_lots())
                .with_context(|| path.display().to_string())?;
            assert!(!lots.is_empty(), "{}", source.file_name);
            save_objects::parse(&source.objects()?).with_context(|| path.display().to_string())?;
            worlds += 1;
        }
        println!("{worlds} installed worlds");
        assert!(worlds > 0);
        Ok(())
    }

    /// A placement test meets every object of a world, and one unread catalog
    /// entry refuses all places beside it. Some worlds name products that no
    /// package has; those are missing and not unread.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn every_catalog_object_of_the_installation_is_read() -> Result<()> {
        use crate::{catalog_products::object_price, object_factory::saved_or_catalog, resources};
        use oh_formats::{objd, types};
        use std::collections::BTreeMap;
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        // Another test in this process may have mounted the packages.
        resources::oh_xml_enable(Some(no_xml));
        let read = |key: Tgi| -> Result<bool> {
            let data = saved_or_catalog(key).with_context(|| key.to_string())?;
            let entry = data.map(|data| objd::catalog_entry(&data)).transpose();
            Ok(entry.with_context(|| key.to_string())?.is_some())
        };
        let (mut products, mut removed) = (0, 0);
        for row in resources::player_vfs()?.iter_type(types::OBJD) {
            products += 1;
            // A patch leaves the key of a removed product without a stream.
            removed += usize::from(!read(row.tgi())?);
        }
        println!("{products} products, {removed} removed by patches");
        assert!(products > 0);

        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let install = oh_vfs::GameInstall::discover_with_user_content(Path::new(&root), None)?;
        let mut worlds = 0;
        for path in install.sources().iter().map(|source| source.path()) {
            let extension = path.extension();
            if !extension.is_some_and(|extension| extension.eq_ignore_ascii_case("world")) {
                continue;
            }
            let source = WorldSource::read(path, Package::open(path)?, sky_time::shared)?;
            let graph = source.objects()?;
            let graph = save_objects::parse(&graph)?;
            let placed = crate::saved_world_objects::new_world::read(&source.package, &graph)?;
            let keys = placed.objects.iter().filter_map(|object| object.catalog);
            let (mut objects, mut missing) = (0, BTreeMap::<Tgi, usize>::new());
            for key in keys.filter(|key| key.type_id == types::OBJD) {
                objects += 1;
                if !read(key)? {
                    *missing.entry(key).or_default() += 1;
                }
            }
            println!("{}: {objects} objects", source.file_name);
            for (key, count) in missing {
                println!("  missing {key} x{count}");
                assert_eq!(object_price(key), Some(0.), "{key}");
            }
            worlds += 1;
        }
        assert!(worlds > 0);
        Ok(())
    }

    /// Objects whose product no package has, and what the alternate product of
    /// their row gives them.
    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR; reads OPENHOOD_USER_DIR and OPENHOOD_BOOT_SAVE if set"]
    fn missing_products_of_the_installed_worlds() -> Result<()> {
        use crate::{save_slot::IndexedSaveSlot, saved_world_objects as saved};
        use saved::{new_world, resource_substitutions::InstalledSignatures};

        let path = |name| std::env::var_os(name).map(std::path::PathBuf::from);
        let game = path("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let install = |user: Option<&Path>| -> Result<_> {
            let mut install = oh_vfs::GameInstall::discover(&game)?;
            if let Some(user) = user {
                install = install.with_user_content(user)?;
            }
            let vfs = oh_vfs::Vfs::new(install.sources().to_vec())?;
            let signatures = InstalledSignatures::read(&vfs)?;
            Ok((install, vfs, signatures))
        };
        let user = path("OPENHOOD_USER_DIR");
        let base = install(None)?;
        let full = install(user.as_deref())?;
        let mut worlds = 0;
        for path in full.0.sources().iter().map(|source| source.path()) {
            let extension = path.extension();
            if !extension.is_some_and(|extension| extension.eq_ignore_ascii_case("world")) {
                continue;
            }
            let source = WorldSource::read(path, Package::open(path)?, sky_time::shared)?;
            let graph = source.objects()?;
            let graph = save_objects::parse(&graph)?;
            for (name, (_, vfs, signatures)) in [("game", &base), ("player", &full)] {
                let placed = new_world::read(&source.package, &graph)?;
                println!("{} with the packages of the {name}", source.file_name);
                missing_products(
                    placed.objects,
                    &placed.substitution_requests,
                    &source.package,
                    vfs,
                    signatures,
                )?;
            }
            worlds += 1;
        }
        assert!(worlds > 0);
        let Some(path) = path("OPENHOOD_BOOT_SAVE") else {
            return Ok(());
        };
        let slot = IndexedSaveSlot::open(&path)?;
        let graph = slot.active_world_objects()?;
        let graph = save_objects::parse(&graph)?;
        for (name, (_, vfs, signatures)) in [("game", &base), ("player", &full)] {
            let saved = saved::parse(slot.active_world(), &graph)?;
            println!("The save with the packages of the {name}");
            let requests = &saved.substitution_requests;
            missing_products(
                saved.objects,
                requests,
                slot.active_world(),
                vfs,
                signatures,
            )?;
        }
        Ok(())
    }

    #[cfg(native_stubs)]
    fn missing_products(
        mut objects: Vec<crate::saved_world_objects::SavedWorldObject>,
        requests: &[resource_substitutions::SubstitutionRequest],
        world: &Package,
        vfs: &oh_vfs::Vfs,
        signatures: &resource_substitutions::InstalledSignatures,
    ) -> Result<()> {
        use crate::saved_world_objects::{deferred_scripts::catalog_reader, SavedWorldObject};
        use oh_formats::types;
        use resource_substitutions::VisualBinding::{RefreshPrimary, Stored};
        use std::collections::{BTreeMap, HashSet};

        let read = catalog_reader(world, vfs);
        let binding = |object: &SavedWorldObject| {
            signatures.visual_binding(object.catalog, object.visual, object.signatures)
        };
        // Whether the visual proxy the object is shown with is installed.
        let model = |object: &SavedWorldObject| -> Result<bool> {
            let product = object.catalog;
            let key = match binding(object) {
                Stored => object.visual,
                RefreshPrimary => product.and_then(|key| {
                    crate::time_controller::catalog_proxy(key, &mut |key| read(key)).ok()
                }),
                _ => None,
            };
            Ok(key.map(&read).transpose()?.flatten().is_some())
        };
        let report = resource_substitutions::audit(requests, world, vfs, signatures)?;
        let moved: HashSet<_> = report.substitutions.iter().map(|&(guid, _)| guid).collect();
        let mut before = 0;
        for object in &objects {
            let Some(key) = object.catalog.filter(|key| key.type_id == types::OBJD) else {
                continue;
            };
            if moved.contains(&object.guid) {
                before += usize::from(model(object)?);
            } else if !crate::manager_key::candidates(key).any(|key| vfs.get(&key).is_some())
                && read(key)?.is_none()
            {
                println!(
                    "  missing {key}, {:016X} of {:016X}, alternate {}, visual {}, model {:?} {}, class {:?}, box {:?}, {:?}, at {:?}",
                    object.guid,
                    object.group_id,
                    object.preset.map_or("none".into(), |key| key.to_string()),
                    object.visual.map_or("none".into(), |key| key.to_string()),
                    object.model_source.map(|key| key.to_string()),
                    if object.model_source.map(&read).transpose()?.flatten().is_some() {
                        "installed"
                    } else {
                        "not installed"
                    },
                    object.script_class,
                    object.model_bounds,
                    binding(object),
                    object.transform.as_ref().map(|t| t.position),
                );
            }
        }
        resource_substitutions::substitute(&mut objects, &report);
        let mut after = 0;
        let mut kinds = BTreeMap::new();
        for object in objects.iter().filter(|o| moved.contains(&o.guid)) {
            after += usize::from(model(object)?);
            let class = object.script_class.as_deref().unwrap_or("-");
            let entry = (0, object.guid, object.group_id);
            kinds.entry((object.catalog, class)).or_insert(entry).0 += 1;
        }
        println!(
            "  {} direct, {} refreshed, {} alternate (model of {before} before, of {after} after), {} unresolved",
            report.matching_signatures,
            report.refreshed_catalogs,
            moved.len(),
            report.unresolved
        );
        for ((key, class), (count, guid, group)) in kinds {
            let key = key.context("no alternate")?;
            println!("  alternate {key} {class} x{count}, {guid:016X} of {group:016X}");
        }
        assert!(after >= before);
        Ok(())
    }
}
