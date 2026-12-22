//! Saves the installed P01 slot out of a live session without a window, loads
//! the written slot in a new process and saves it again.

use super::*;
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, save_metadata, save_objects};
use std::{
    collections::BTreeMap,
    process::{Command, Stdio},
};

const SESSION: &str = "script_boot::live_save::one_live_session_with_a_save";
/// Set only for the child process of the round trip.
const CHILD: &str = "OPENHOOD_TEST_LIVE_SAVE_CHILD";

fn save_outcome(library: &Path) -> Result<u64> {
    type Read = extern "system" fn() -> u64;
    // SAFETY: the same trusted ScriptCore library that Mono has mapped.
    #[allow(unsafe_code)]
    let module = unsafe { libloading::Library::new(library) }?;
    // SAFETY: a versioned scalar export; the module outlives the call.
    #[allow(unsafe_code)]
    let read = unsafe { module.get::<Read>(b"oh_save_outcome_v1") }?;
    Ok(read())
}

/// Plays until the save has finished, then a little longer: the session must
/// go on.
fn play_past_the_save(host: &mut ScriptHost, library: &Path) -> Result<i64> {
    let started = Instant::now();
    let mut speed = 3;
    let mut after = 0;
    loop {
        let ticks = host.advance(speed)?;
        speed = -1;
        if save_outcome(library)? >> 32 != 0 {
            after += 1;
        }
        if after == 120 {
            return Ok(ticks);
        }
        ensure!(
            started.elapsed().as_secs() < 1800,
            "no save within half an hour"
        );
    }
}

#[test]
#[ignore = "the child process of a_live_save_loads_in_a_new_process_and_is_saved_again"]
fn one_live_session_with_a_save() -> Result<()> {
    if std::env::var_os(CHILD).is_none() {
        return Ok(());
    }
    run_driven(Some(play_past_the_save))
}

/// The number that stands before `word` in the first log line with `line`.
fn logged(log: &str, line: &str, word: &str) -> Option<usize> {
    let (before, _) = log.lines().find(|l| l.contains(line))?.split_once(word)?;
    let digits = before.trim_end().rsplit(|c: char| !c.is_ascii_digit());
    digits.into_iter().next()?.parse().ok()
}

/// Prints everything that a load of a written slot left out, so that one run
/// names all of it even when the session stops early.
fn check_load(log: &str, saved: &SavedWorld, not_kept: usize) -> Result<()> {
    let scripts = saved.objects.values().filter(|o| o.class.is_some()).count();
    let mut faults = Vec::new();
    for (line, word, expected) in [
        ("Staged saved native world", "objects", saved.objects.len()),
        ("completed original InitObjects callbacks", ")", scripts),
        ("read saved task contexts", "rejected", not_kept),
        ("restored saved task stacks", "rejected", 0),
    ] {
        let found = logged(log, line, word);
        println!("{line}, {word}: {found:?}, expected {expected}");
        if found != Some(expected) {
            faults.push(format!("{line}, {word}: {found:?} instead of {expected}"));
        }
    }
    // The number of saved stacks stands only in the slot's own table, which this load reads.
    let retained = logged(log, "read saved task contexts", "retained").unwrap_or(0);
    println!("read saved task contexts, retained: {retained}");
    if retained == 0 {
        faults.push("no saved task stack was read".into());
    }
    for line in log.lines() {
        if line.contains(" unresolved: ") || line.contains("SCRIPT_RESET total") {
            println!("{line}");
        }
    }
    ensure!(faults.is_empty(), "{}", faults.join("; "));
    Ok(())
}

fn play(
    save: &Path,
    output: &Path,
    minutes: &str,
    check: impl FnOnce(&str) -> Result<()>,
) -> Result<(PathBuf, usize)> {
    let scratch = output.join("scratch");
    fs::create_dir_all(&scratch)?;
    let log = fs::File::create(output.join("session.log"))?;
    let status = Command::new(std::env::current_exe()?)
        .args(["--exact", SESSION, "--ignored", "--nocapture"])
        .env(CHILD, "1")
        .env("OPENHOOD_BOOT_SAVE", save)
        .env("OPENHOOD_BOOT_SCRATCH", &scratch)
        .env("OPENHOOD_BOOT_LIVE", "1")
        .env("OPENHOOD_BOOT_RANDOM_SEED", "5")
        .env("OPENHOOD_LIVE_SAVE", minutes)
        .env(NO_DIALOGS, "1")
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .status()?;
    let log = String::from_utf8_lossy(&fs::read(output.join("session.log"))?).into_owned();
    let checked = check(&log);
    if let Err(error) = &checked {
        println!("{error:#}");
    }
    ensure!(status.success(), "{} ended with {status}", output.display());
    checked?;
    let line = log
        .lines()
        .find_map(|line| line.split_once("OPENHOOD_LIVE_SAVE: saved to "))
        .context("no line about the save")?;
    let (path, _) = line.1.rsplit_once(", result 0").context("a failed save")?;
    let not_kept = log
        .lines()
        .filter(|line| line.starts_with("SAVED_TASK_NOT_KEPT object"))
        .count();
    Ok((path.into(), not_kept))
}

/// What a written slot has to keep of its world.
struct SavedWorld {
    household: u64,
    members: Vec<u64>,
    /// The game's calendar in ticks.
    clock: i64,
    objects: BTreeMap<u64, SavedObject>,
}

struct SavedObject {
    class: Option<String>,
    position: Option<[f32; 3]>,
}

impl SavedWorld {
    fn read(slot: &Path) -> Result<Self> {
        let world = Package::open(oh_scriptcore::SavedLotSelection::open(slot)?.world)?;
        let resource = |key: Tgi| {
            let entry = world.entries().iter().find(|entry| entry.tgi == key);
            let entry = entry.with_context(|| format!("no resource {key}"))?;
            anyhow::Ok(world.read(entry)?)
        };
        let graph = resource(Tgi {
            type_id: save_objects::RESOURCE_TYPE,
            group: 0,
            instance: 1,
        })?;
        let graph = save_objects::parse(&graph)?;
        let metadata = Package::open(slot.join("Meta.data"))?;
        let entry = metadata
            .entries()
            .iter()
            .find(|entry| entry.tgi.type_id == save_metadata::RESOURCE_TYPE)
            .context("no household metadata")?;
        let active = save_metadata::parse_active_household(&metadata.read(entry)?)?;
        let household = save_objects::household::read_active_household(&graph, active)?;
        let clock = graph
            .classes()
            .position(|class| class.plain_name() == Some("Sims3.Gameplay.Utilities.SimClockUtils"))
            .and_then(|class| {
                (0..graph.record_count())
                    .filter_map(|record| graph.typed_record(record))
                    .find(|(found, _)| *found == class)
            })
            .and_then(|(_, body)| body.try_into().ok())
            .context("no saved calendar")?;
        let mut objects = BTreeMap::new();
        for entry in world.entries() {
            if entry.tgi.type_id != 0x4d1a_5589 || entry.tgi.group != 0 {
                continue;
            }
            let bytes = world.read(entry)?;
            let keys = resource(Tgi {
                type_id: 0x05ed_1226,
                group: 0x00f0_b54d,
                instance: entry.tgi.instance,
            })?;
            let keys = lot::parse_key_table(&keys)?;
            lot::parse_placements(&bytes)?.read_records(&keys, |placement| {
                let script = placement.script.as_ref();
                let object = SavedObject {
                    class: script.map(|script| script.class_name.to_owned()),
                    position: placement.transform.as_ref().map(|t| t.position),
                };
                objects.insert(placement.prefix.id, object);
            })?;
        }
        Ok(Self {
            household: active.household_id,
            members: household.member_ids,
            clock: i64::from_le_bytes(clock),
            objects,
        })
    }

    /// Counts by class the objects that only this world has.
    fn missing_from(&self, other: &Self) -> BTreeMap<&str, usize> {
        let mut classes = BTreeMap::new();
        for (guid, object) in &self.objects {
            if !other.objects.contains_key(guid) {
                *classes
                    .entry(object.class.as_deref().unwrap_or("without a script"))
                    .or_default() += 1;
            }
        }
        classes
    }

    /// Prints counts and class names only, never names of Sims.
    fn compare(&self, later: &Self) -> Result<()> {
        let moved = self.objects.iter().filter(|(guid, object)| {
            later
                .objects
                .get(guid)
                .is_some_and(|now| now.position != object.position)
        });
        println!(
            "clock {} -> {}, objects {} -> {}, moved {}",
            self.clock,
            later.clock,
            self.objects.len(),
            later.objects.len(),
            moved.count()
        );
        println!("gone: {:?}", self.missing_from(later));
        println!("new: {:?}", later.missing_from(self));
        ensure!(self.household == later.household, "another household");
        ensure!(self.members == later.members, "other household members");
        ensure!(later.clock > self.clock, "the calendar went back");
        Ok(())
    }
}

#[test]
#[ignore = "requires the installed game, the P01 save, a GPU, the Mono SDK and the matching ScriptCore DLL"]
fn a_live_save_loads_in_a_new_process_and_is_saved_again() -> Result<()> {
    let original = configured_path("OPENHOOD_BOOT_SAVE")?;
    let output = tempfile::tempdir()?;
    let output = std::env::var_os("OPENHOOD_TEST_OUTPUT")
        .map_or_else(|| output.path().to_owned(), PathBuf::from);
    let (first, not_kept) = play(&original, &output.join("first"), "5", |_| Ok(()))?;
    let saved = SavedWorld::read(&first)?;
    SavedWorld::read(&original)?.compare(&saved)?;
    let (second, _) = play(&first, &output.join("second"), "30", |log| {
        check_load(log, &saved, not_kept)
    })?;
    saved.compare(&SavedWorld::read(&second)?)?;
    Ok(())
}
