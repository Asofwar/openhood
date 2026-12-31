//! Synchronous saved-world serialization. A managed save can call back into
//! the native writer and query or even release the active save selection.
use super::{new_game::FirstSave, Name, PREPARED_SAVE, SAVES};
use crate::{
    lunar_cycle,
    native_writer::{self, Session},
    save_changes::{self, Origin},
    save_resource_scope::{self, Changes},
    save_slot::{IndexedSaveSlot, SAVE_OBJECTS_KEY, WORLD_MARKER},
    saved_native_reader,
    saved_world_objects::{first_save, resource_substitutions::player_signatures},
};
use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, PackageWriter, Tgi};
use oh_formats::{
    save_metadata::{self, ActiveHousehold, WORLD_FILE_KEY},
    save_native::NATIVE_PAYLOAD_KEY,
};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::{c_void, OsStr, OsString},
    io::Write,
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, TryLockError},
    time::Instant,
};

static SAVING: Mutex<()> = Mutex::new(());
/// How many named saves the game asked for, and the result of the last one.
static OUTCOME: Mutex<(u32, u32)> = Mutex::new((0, 0));

/// The number of finished named saves in the upper half, the result code of
/// the last one in the lower half.
#[no_mangle]
pub extern "system" fn oh_save_outcome_v1() -> u64 {
    let (count, code) = *OUTCOME.lock().unwrap_or_else(PoisonError::into_inner);
    u64::from(count) << 32 | u64::from(code)
}

/// Copies the directory of the active slot as UTF-16 and returns its length.
/// Zero means that there is none or that it does not fit.
///
/// # Safety
/// `buffer` must be writable for `capacity` units.
#[no_mangle]
pub unsafe extern "system" fn oh_save_slot_path_v1(buffer: *mut u16, capacity: u32) -> u32 {
    use std::os::windows::ffi::OsStrExt;
    let name = SAVES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .current
        .clone();
    let Some(path) = name.and_then(|name| save_changes::resolve(&name)) else {
        return 0;
    };
    let units = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if buffer.is_null() || units.len() > capacity as usize {
        return 0;
    }
    // SAFETY: the caller owns `capacity` units and the length was checked.
    unsafe { buffer.copy_from_nonoverlapping(units.as_ptr(), units.len()) };
    units.len() as u32
}

struct Active {
    reader: u32,
    generation: u64,
    guid: u64,
    name: Option<Name>,
    source: PathBuf,
    file: String,
    package: Arc<Package>,
    /// Set for a game that started in an installed world, which `package` is.
    started: Option<StartedWorld>,
}

/// An installed world as [`Active::serialize`] needs it.
struct StartedWorld {
    header: Vec<u8>,
    natives: Vec<u8>,
}

impl StartedWorld {
    fn new(first: &FirstSave, installed_file: &str, guid: u64) -> Result<Self> {
        let natives = match &first.natives {
            Ok(natives) => natives.clone(),
            Err(error) => anyhow::bail!("{error:#}"),
        };
        let [code, content, ..] = crate::save_metadata_update::installed_versions();
        Ok(Self {
            header: save_metadata::new_world_header([&code, &content], installed_file, guid)?,
            natives,
        })
    }
}

impl Active {
    fn capture() -> Result<Self> {
        let (generation, guid, name) = {
            let mut saves = SAVES.lock().unwrap_or_else(PoisonError::into_inner);
            if saves.guid == 0 {
                // No script has named this new game yet.
                saves.guid = crate::download_content::generate_guid();
            }
            (saves.generation, saves.guid, saves.current.clone())
        };
        let mut file = save_resource_scope::file_name().context("missing world package name")?;
        let (reader, source, started) = {
            let prepared = PREPARED_SAVE.lock().unwrap_or_else(PoisonError::into_inner);
            let world = prepared.as_ref().context("no active save")?;
            let first = world.first_save.as_ref();
            let started = first
                .map(|first| StartedWorld::new(first, &file, guid))
                .transpose()?;
            if let Some(first) = first {
                file.clone_from(&first.file);
            }
            (world.reader.handle(), world.source.clone(), started)
        };
        let package = save_resource_scope::active_package()?.context("no mounted world")?;
        ensure!(
            save_changes::component(&file)
                && Path::new(&file)
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("nhd")),
            "invalid saved world file"
        );
        Ok(Self {
            reader,
            generation,
            guid,
            name,
            source,
            file,
            package,
            started,
        })
    }

    /// The package that the written one takes its other records from.
    fn base(&self) -> Result<Arc<Package>> {
        match &self.started {
            Some(world) => {
                first_save::as_save(&self.package, &world.header, &world.natives).map(Arc::new)
            }
            None => Ok(Arc::clone(&self.package)),
        }
    }

    /// During a trip the working directory may contain additional worlds
    /// absent from the last named save. Normal saves also pick up any menu
    /// metadata committed since the previous snapshot.
    fn source(&self, traveling: bool) -> PathBuf {
        if traveling && self.source.file_name() == Some(OsStr::new(save_changes::CURRENT)) {
            return self.source.clone();
        }
        self.name
            .as_ref()
            .and_then(|n| save_changes::resolve(n))
            .unwrap_or_else(|| self.source.clone())
    }

    /// The changed resources and the household that is played.
    fn serialize(
        &self,
        base: &Package,
        stage: &mut u32,
    ) -> Result<(Changes, Option<ActiveHousehold>)> {
        let resource = |key: Tgi| -> Result<Option<std::borrow::Cow<'_, [u8]>>> {
            let mut entries = base.entries().iter();
            let entry = entries.find(|e| e.tgi == key && e.has_stream());
            Ok(entry.map(|entry| base.read(entry)).transpose()?)
        };
        *stage = 10;
        let mut header = resource(WORLD_FILE_KEY)?
            .context("missing saved world header")?
            .into_owned();
        save_metadata::set_game_guid(&mut header, self.guid)?;
        *stage = 11;
        let original = resource(NATIVE_PAYLOAD_KEY)?;
        // A portrait of an outfit from before the save belongs to it.
        crate::thumbnail_manager::painter::finish_all();
        let session = Session::begin(self.reader, original.as_deref())?;
        let mut groups = BTreeMap::new();
        *stage = 12;
        let (objects, household) = native_writer::placements::graph(
            base,
            player_signatures()?,
            self.reader,
            &session,
            &mut groups,
        )?;
        let native = session.finish()?;
        *stage = 13;
        let mut changes = save_resource_scope::changes(&self.package)?;
        changes.resources.append(&mut groups);
        changes.resources.insert(WORLD_FILE_KEY, header);
        changes.resources.insert(NATIVE_PAYLOAD_KEY, native);
        changes.resources.insert(SAVE_OBJECTS_KEY, objects);
        let state = lunar_cycle::state_record();
        changes
            .resources
            .insert(lunar_cycle::WORLD_STATE_KEY, state);
        Ok((changes, household))
    }

    fn check_package(&self) -> Result<()> {
        ensure!(
            save_resource_scope::active_package()?.is_some_and(|p| Arc::ptr_eq(&p, &self.package)),
            "mounted world changed during save"
        );
        Ok(())
    }

    fn save_slot(
        &self,
        target: Name,
        travel: bool,
        traveling: bool,
        stage: &mut u32,
    ) -> Result<()> {
        *stage = 4;
        ensure!(
            save_changes::slot_name(&target)
                .is_some_and(|n| travel || !n.eq_ignore_ascii_case(save_changes::CURRENT)),
            "invalid destination"
        );
        let source = self.source(traveling);
        *stage = 9;
        // Until its first save a new game has only the installed file.
        let files = [WORLD_MARKER, self.file.as_str()];
        let origin = if self.started.is_some() && source.is_file() {
            Origin::New(&files)
        } else {
            ensure!(
                source.join(&self.file).is_file(),
                "missing active world in source slot"
            );
            Origin::Slot(&source)
        };
        let start = Instant::now();
        let base = self.base()?;
        let (changes, household) = without_refusals(self.reader, || self.serialize(&base, stage))?;
        let collected = start.elapsed();
        let refused = saved_native_reader::has_refused(self.reader);
        let companions = save_resource_scope::companions().context("lost companion databases")?;
        *stage = 15;
        let bytes = encode_world(&base, None, &changes)?;
        let packed = start.elapsed();
        *stage = 16;
        // The CLR callback has returned. Pin the generation across publication
        // and select the new name only after its index update has succeeded.
        let mut prepared = PREPARED_SAVE.lock().unwrap_or_else(PoisonError::into_inner);
        let world = prepared
            .as_mut()
            .filter(|w| w.reader.handle() == self.reader)
            .context("saved reader was released")?;
        let mut saves = SAVES.lock().unwrap_or_else(PoisonError::into_inner);
        ensure!(
            saves.generation == self.generation,
            "save selection changed during save"
        );
        self.check_package()?;
        let path = save_changes::save_game(origin, &target, refused, |dir| {
            *stage = 15;
            if self.started.is_some() {
                std::fs::write(dir.join(WORLD_MARKER), world_marker(&self.file)?)?;
            }
            save_changes::write_world(&dir.join(&self.file), &bytes, household)?;
            *stage = 13;
            companions
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .write_files(dir, &changes.photos)?;
            self.check_package()?;
            *stage = 16;
            Ok(())
        })?;
        let _ = writeln!(
            std::io::stdout().lock(),
            "BOOT_STAGE\tSaved world: {} changed resources in {} ms, {} bytes packed in {} ms, files in {} ms",
            changes.resources.len(),
            collected.as_millis(),
            bytes.len(),
            (packed - collected).as_millis(),
            (start.elapsed() - packed).as_millis(),
        );
        match read_back(&path, &self.file, &bytes) {
            Ok(()) => save_changes::discard_old_versions(&path),
            Err(error) => {
                eprintln!("Old saves stay, the new one does not read back: {error:#}");
            }
        }
        world.source = path;
        if !travel {
            saves.current = Some(target);
            saves.generation = saves.generation.wrapping_add(1);
        }
        Ok(())
    }

    fn save_base(&self) -> Result<()> {
        ensure!(
            self.started.is_none(),
            "World Builder cannot save a new game that no save was loaded for"
        );
        let source = IndexedSaveSlot::open(&self.source)?;
        let base = source.installed_base()?;
        let mut phase = 0;
        let (changes, _) =
            without_refusals(self.reader, || self.serialize(&self.package, &mut phase))?;
        let name = save_metadata::parse_world_file_name(&changes.resources[&WORLD_FILE_KEY])?;
        let bytes = encode_world(&self.package, Some(base), &changes)?;
        // A second World Builder save can be reading its first output. Its
        // immutable Windows mapping must close before atomic replacement.
        drop(source);
        let prepared = PREPARED_SAVE.lock().unwrap_or_else(PoisonError::into_inner);
        ensure!(
            prepared
                .as_ref()
                .is_some_and(|w| w.reader.handle() == self.reader)
                && SAVES
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .generation
                    == self.generation,
            "world changed while saving base package"
        );
        self.check_package()?;
        save_changes::publish_world(&name, &bytes)
    }
}

/// Stops a save during which the scripts made an unsupported call: what they
/// wrote rests on a refused answer. Nothing has been replaced yet.
fn without_refusals<T>(reader: u32, collect: impl FnOnce() -> Result<T>) -> Result<T> {
    let before = saved_native_reader::unsupported_call_count(reader);
    let collected = collect()?;
    ensure!(
        saved_native_reader::unsupported_call_count(reader) == before,
        "the save made an unsupported native call"
    );
    Ok(collected)
}

/// Names the world that a slot goes on with, as the original does.
fn world_marker(file: &str) -> Result<Vec<u8>> {
    let stem = Path::new(file).file_stem().and_then(OsStr::to_str);
    let mut marker = stem.context("invalid world name")?.as_bytes().to_vec();
    marker.extend(b"\0\n");
    Ok(marker)
}

/// Whether a published save can be opened again and has the packed world.
fn read_back(slot: &Path, file: &str, world: &[u8]) -> Result<()> {
    ensure!(
        std::fs::read(slot.join(file))? == world,
        "the saved world differs"
    );
    IndexedSaveSlot::open(slot).map(drop)
}

/// Preserve original DBPF order and compressed bodies. Insert replacements
/// at the old key's first occurrence. Base-only entries follow the live NHD.
pub(crate) fn encode_world(
    package: &Package,
    base: Option<&Package>,
    changes: &Changes,
) -> Result<Vec<u8>> {
    let mut output = PackageWriter::new();
    let mut seen = HashSet::new();
    for source in std::iter::once(package).chain(base) {
        for (i, entry) in source.entries().iter().enumerate() {
            let key = entry.tgi;
            if !seen.insert(key) {
                continue;
            }
            if let Some(bytes) = changes.resources.get(&key) {
                output.add(key, bytes, true)?;
            } else if !changes.omitted.contains(&key) {
                output.copy_entry(source, i)?;
            }
        }
    }
    for (&key, bytes) in &changes.resources {
        if !seen.contains(&key) {
            output.add(key, bytes, true)?;
        }
    }
    Ok(output.finish()?)
}

/// OpenHood wrote this world file, not the original.
///
/// The original packs a record only when that makes it clearly smaller, and
/// its header is too short and too varied for that. [`encode_world`] packs
/// the header all the same. When the original saves such a world again, it
/// writes the header anew, unpacked.
pub(crate) fn is_own_world(world: &Package) -> bool {
    let mut entries = world.entries().iter();
    entries
        .find(|entry| entry.tgi == WORLD_FILE_KEY && entry.has_stream())
        .is_some_and(|header| header.compressed && header.file_size >= header.mem_size)
}

fn reserve() -> Option<std::sync::MutexGuard<'static, ()>> {
    match SAVING.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(error)) => Some(error.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

pub(crate) fn save_game(handle: u32, travel: bool, traveling: bool) -> u32 {
    let code = write_game(handle, travel, traveling);
    if !travel {
        let mut outcome = OUTCOME.lock().unwrap_or_else(PoisonError::into_inner);
        *outcome = (outcome.0.wrapping_add(1), code);
    }
    code
}

fn write_game(handle: u32, travel: bool, traveling: bool) -> u32 {
    let name = if travel {
        Arc::new(OsString::from(save_changes::CURRENT))
    } else {
        let saves = SAVES.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(target) = saves.names.get(&handle) else {
            return 1;
        };
        target.clone()
    };
    // The slot that was deleted for a save still in progress is its own.
    let Some(_guard) = reserve() else { return 16 };
    run_save(&name, travel, |phase| {
        Active::capture()?.save_slot(Arc::clone(&name), travel, traveling, phase)
    })
}

/// Runs the work of one save and returns its code for the scripts. They tell
/// the player about any but zero and go on, also when they save to quit, so
/// neither an error nor a panic may end the process here.
fn run_save(name: &OsStr, travel: bool, work: impl FnOnce(&mut u32) -> Result<()>) -> u32 {
    let mut phase = 2;
    let result = catch_unwind(AssertUnwindSafe(|| work(&mut phase)))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the save panicked")));
    if !travel {
        save_changes::finish_replacement(name, result.is_ok());
    }
    if let Err(error) = result {
        let _ = writeln!(
            std::io::stderr().lock(),
            "SaveGame failed at stage {phase}: {error:#}"
        );
        return phase;
    }
    0
}

/// # Safety
/// The non-null argument must be a live SaveWorldDelegate thunk for the
/// duration of the call. The delegate belongs to the calling managed task.
pub(crate) unsafe fn save_world(callback: *mut c_void) {
    let caller = crate::tasks::oh_task_current();
    if caller != 0
        && (!crate::tasks::requests::report_pass() || crate::tasks::oh_task_current() != caller)
    {
        return;
    }
    crate::windows::process_thumbnails();
    let result = std::panic::catch_unwind(|| -> Result<()> {
        let _guard = reserve().context("another save in progress")?;
        Active::capture()?.save_base()
    });
    let success = match result {
        Ok(Ok(())) => true,
        Ok(Err(error)) => {
            let _ = writeln!(std::io::stderr().lock(), "SaveWorld failed: {error:#}");
            false
        }
        Err(_) => false,
    };
    if !callback.is_null() {
        // SAFETY: Mono marshals this delegate as a function pointer with a
        // four-byte Boolean argument. No task or save lock spans the call.
        let complete: extern "system" fn(i32) = unsafe { std::mem::transmute(callback) };
        complete(i32::from(success));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Loading corrects the routing shapes only in worlds of its own.
    #[test]
    fn a_written_world_is_told_from_one_of_the_original() -> Result<()> {
        let long = format!("{}.world", "Quiet Harbour ".repeat(8));
        let even = "a".repeat(200);
        for name in ["a", "Town.world", "Тихая гавань.world", &long, &even] {
            tell_written_world(name)?;
        }
        Ok(())
    }

    fn tell_written_world(name: &str) -> Result<()> {
        // A header without the two byte runs and with the longest run of
        // zeros that it can have, which is the best case for packing it.
        let mut header = b"\x01S3\0\x04\0\0\0\x04\0\0\0\0\0\0\0\0".to_vec();
        header.extend((name.encode_utf16().count() as u32).to_le_bytes());
        header.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        header.extend([0; 9]);
        assert_eq!(save_metadata::parse_world_file_name(&header)?, name);
        assert_eq!(save_metadata::parse_game_guid(&header)?, Some(0));

        let mut original = PackageWriter::new();
        original.add(WORLD_FILE_KEY, &header, false)?;
        let original = Package::from_bytes(original.finish()?)?;
        assert!(!is_own_world(&original));

        let changes = Changes {
            resources: BTreeMap::from([(WORLD_FILE_KEY, header)]),
            omitted: Default::default(),
            photos: Default::default(),
        };
        let written = Package::from_bytes(encode_world(&original, None, &changes)?)?;
        assert!(is_own_world(&written), "{name}");
        Ok(())
    }

    #[test]
    fn a_save_that_differs_or_does_not_open_is_not_read_back() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let slot = tmp.path().join("Live.sims3");
        std::fs::create_dir(&slot)?;
        let mut world = PackageWriter::new();
        world.add(WORLD_FILE_KEY, b"header", false)?;
        let world = world.finish()?;
        let file = "World_0x00000001.nhd";
        assert!(read_back(&slot, file, &world).is_err(), "no world");
        std::fs::write(slot.join(file), &world)?;
        read_back(&slot, file, &world)?;
        assert!(read_back(&slot, file, &world[1..]).is_err());
        std::fs::write(slot.join("TravelDB.package"), b"half")?;
        assert!(
            read_back(&slot, file, &world).is_err(),
            "a broken companion"
        );
        Ok(())
    }

    /// Prints what the stages cost that need no scripts. Writes to a
    /// temporary directory only. The machine decides the numbers.
    #[test]
    #[ignore = "requires OPENHOOD_BOOT_SAVE"]
    fn the_p01_world_is_packed_and_published() -> Result<()> {
        let source = PathBuf::from(std::env::var_os("OPENHOOD_BOOT_SAVE").context("no save")?);
        let slot = IndexedSaveSlot::open(&source)?;
        let world = slot.active_world_package();
        let mut resources = BTreeMap::new();
        let start = Instant::now();
        for entry in world.entries().iter().filter(|entry| entry.has_stream()) {
            resources.insert(entry.tgi, world.read(entry)?.into_owned());
        }
        eprintln!(
            "read {} resources in {:.1?}",
            resources.len(),
            start.elapsed()
        );
        let start = Instant::now();
        let changes = Changes {
            resources,
            omitted: Default::default(),
            photos: Default::default(),
        };
        let bytes = encode_world(&world, None, &changes)?;
        eprintln!(
            "packed all of them, {} bytes, in {:.1?}",
            bytes.len(),
            start.elapsed()
        );
        let result = Package::from_bytes(bytes.clone())?;
        for entry in result.entries().iter().filter(|entry| entry.has_stream()) {
            assert!(changes.resources[&entry.tgi] == result.read(entry)?.as_ref());
        }
        let start = Instant::now();
        let file = tempfile::tempdir()?;
        save_changes::publish_copy(&source, file.path(), &bytes)?;
        eprintln!("published in {:.1?}", start.elapsed());
        Ok(())
    }

    #[test]
    fn the_marker_of_a_new_slot_names_its_world() -> Result<()> {
        let marker = world_marker("Sunset Valley_0x0859db3c.nhd")?;
        assert_eq!(marker, b"Sunset Valley_0x0859db3c\0\n");
        Ok(())
    }

    #[test]
    fn a_save_that_fails_in_any_way_answers_the_scripts() {
        let name = OsStr::new("Quit.sims3");
        // As a travel save, which leaves the slots of the other tests alone.
        assert_eq!(run_save(name, true, |_| Ok(())), 0);
        let full = run_save(name, true, |phase| {
            *phase = 15;
            Err(std::io::Error::from_raw_os_error(112).into())
        });
        assert_eq!(full, 15);
        assert_eq!(run_save(name, true, |_| panic!("a broken object")), 2);
    }

    #[test]
    fn an_unsupported_call_stops_only_the_save_that_made_it() -> Result<()> {
        use saved_native_reader::{record_unimplemented, SavedNativeReader, TEST_WORLD};
        let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
        let world = SavedNativeReader::mount(
            oh_world::native_objects::NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            None,
        )?;
        let reader = world.handle();
        assert!(without_refusals(reader, || Ok(())).is_ok());
        assert!(!saved_native_reader::has_refused(reader));
        let refused = without_refusals(reader, || {
            record_unimplemented("unimplemented test import");
            Ok(())
        });
        assert!(refused.is_err());
        assert!(saved_native_reader::has_refused(reader));
        assert!(without_refusals(reader, || Ok(())).is_ok());
        Ok(())
    }

    #[test]
    fn a_failed_named_save_is_counted_with_its_code() {
        let before = oh_save_outcome_v1() >> 32;
        assert_eq!(save_game(u32::MAX, false, false), 1);
        assert_eq!(oh_save_outcome_v1(), (before + 1) << 32 | 1);
    }

    #[test]
    fn base_export_preserves_overrides_and_excludes_deleted_resources() -> Result<()> {
        let key = |instance| Tgi {
            type_id: 7,
            group: 0,
            instance,
        };
        let mut base = PackageWriter::new();
        base.add(key(3), b"shadowed", true)?;
        base.add(key(4), b"installed", false)?;
        base.add(key(2), b"deleted", true)?;
        let base = Package::from_bytes(base.finish()?)?;
        let mut world = PackageWriter::new();
        world.add(key(1), b"before", true)?;
        world.add(key(2), b"removed", true)?;
        world.add(key(3), b"live", true)?;
        let world = Package::from_bytes(world.finish()?)?;
        let changes = Changes {
            resources: BTreeMap::from([(key(1), b"updated".to_vec()), (key(5), b"added".to_vec())]),
            omitted: [key(2)].into_iter().collect(),
            photos: Default::default(),
        };
        let result = Package::from_bytes(encode_world(&world, Some(&base), &changes)?)?;
        let entries = result.entries();
        assert_eq!(
            entries.iter().map(|e| e.tgi.instance).collect::<Vec<_>>(),
            [1, 3, 4, 5]
        );
        for (entry, expected) in entries
            .iter()
            .zip(["updated", "live", "installed", "added"])
        {
            assert_eq!(result.read(entry)?.as_ref(), expected.as_bytes());
        }
        Ok(())
    }
}
