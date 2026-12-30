//! Starts a new game in the installed worlds without a window, each in its own
//! process, and names what stopped each start.

use super::*;
use std::{
    collections::BTreeMap,
    process::{Command, Stdio},
};

const START: &str = "script_boot::new_game::one_start_of_an_installed_world";
/// Set only for the child processes of the survey.
const CHILD: &str = "OPENHOOD_TEST_NEW_GAME_CHILD";
/// The worlds whose scripts must start: file names without the extension.
const STARTED: [&str; 2] = ["Sunset Valley", "Aurora Skies"];

#[test]
#[ignore = "a child process of installed_worlds_start_their_scripts"]
fn one_start_of_an_installed_world() -> Result<()> {
    if std::env::var_os(CHILD).is_none() {
        return Ok(());
    }
    run()
}

/// What the log of one start tells.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Start {
    /// Scripts that the original initialization went through.
    scripts: usize,
    entered: bool,
    /// The first line that names a refusal.
    first_refusal: Option<String>,
    /// How often each refused operation, failed script or `*_FAIL` line occurs.
    pub(super) refusals: BTreeMap<String, usize>,
}

impl Start {
    pub(super) fn read(log: &str) -> Self {
        let mut start = Self::default();
        for line in log.lines() {
            let stage = line.strip_prefix("BOOT_STAGE\t").unwrap_or(line);
            if let Some(count) = stage.strip_prefix("completed original InitObjects callbacks (") {
                start.scripts = count.trim_end_matches(')').parse().unwrap_or_default();
            }
            start.entered |= stage.starts_with("entered original InWorld state of a new game");
            for (what, count) in refusals(stage) {
                start.first_refusal.get_or_insert_with(|| stage.to_owned());
                // The list of refused calls repeats its totals.
                let total = start.refusals.entry(what.to_owned()).or_default();
                *total = count.max(*total);
            }
            if let Some(what) = failure(stage) {
                start.first_refusal.get_or_insert_with(|| stage.to_owned());
                *start.refusals.entry(what).or_default() += 1;
            }
        }
        start
    }
}

/// The refusals that a line names, and how often each has occurred.
fn refusals(line: &str) -> Vec<(&str, usize)> {
    if let Some((_, calls)) = line.split_once(" unsupported calls {") {
        let calls = calls.trim_end_matches('}').split(", ");
        return calls
            .filter_map(|call| {
                let (name, count) = call.rsplit_once(": ")?;
                Some((name.trim_matches('"'), count.parse().ok()?))
            })
            .collect();
    }
    if let Some(failed) = line.strip_prefix("NEW_SCRIPT_NOT_STARTED ") {
        let failed = failed.rsplit_once(' ');
        let failed = failed.and_then(|(class, count)| Some((class, count.parse().ok()?)));
        return failed.into_iter().collect();
    }
    if let Some(failed) = line.strip_prefix("SCRIPT_TASK_FAILED first ") {
        return vec![(failed.split(", object").next().unwrap_or(failed), 1)];
    }
    let error = line.strip_prefix("Error: ");
    error.map(|error| (error, 1)).into_iter().collect()
}

/// What a `*_FAIL` line names: a refusal that does not stop the start. The
/// objects and positions of the line are left out, so equal ones add up.
fn failure(line: &str) -> Option<String> {
    let mut words = line.split(' ');
    let mut what = words
        .next()
        .filter(|kind| kind.ends_with("_FAIL"))?
        .to_owned();
    for word in words {
        if let Some(("entry" | "stage" | "check" | "name", value)) = word.split_once('=') {
            what.push(' ');
            what.push_str(value.trim_end_matches(':'));
        }
    }
    Some(what)
}

fn worlds(directory: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(directory).with_context(|| directory.display().to_string())? {
        let path = entry?.path();
        if path.is_dir() {
            worlds(&path, found)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("world"))
        {
            found.push(path);
        }
    }
    Ok(())
}

/// Prints one line per world, then its refusals with their counts.
///
/// Set `OPENHOOD_TEST_WORLD` to part of a file name to start only those, and
/// `OPENHOOD_LIVE_CONTINUE=1` to let a start pass its refusals and name them all.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_USER_DIR, OPENHOOD_BOOT_SCRATCH and the files of a boot"]
fn installed_worlds_start_their_scripts() -> Result<()> {
    let scratch = configured_path("OPENHOOD_BOOT_SCRATCH")?;
    let mut paths = Vec::new();
    worlds(&configured_path("OPENHOOD_GAME_DIR")?, &mut paths)?;
    let user = configured_path("OPENHOOD_USER_DIR")?;
    worlds(&user.join("InstalledWorlds"), &mut paths)?;
    paths.sort();
    let only = std::env::var("OPENHOOD_TEST_WORLD").unwrap_or_default();
    let logs = scratch.join("new-game-logs");
    fs::create_dir_all(&logs)?;
    let (mut started, mut stopped) = (0, Vec::new());
    for path in paths {
        let name = path.file_stem().context("world name")?.to_string_lossy();
        if !name.contains(only.as_str()) {
            continue;
        }
        let place = scratch.join("new-game");
        fs::create_dir_all(&place)?;
        let log_path = logs.join(format!("{name}.log"));
        let log = fs::File::create(&log_path)?;
        let status = Command::new(std::env::current_exe()?)
            .args(["--exact", START, "--ignored", "--nocapture"])
            .env(CHILD, "1")
            .env(
                "OPENHOOD_BOOT_WORLD",
                path.file_name().context("world file")?,
            )
            .env_remove("OPENHOOD_BOOT_SAVE")
            .env_remove("OPENHOOD_BOOT_LIVE")
            .env("OPENHOOD_BOOT_SCRATCH", &place)
            .env("OPENHOOD_BOOT_RANDOM_SEED", "5")
            .env(NO_DIALOGS, "1")
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .status()?;
        let start = Start::read(&String::from_utf8_lossy(&fs::read(&log_path)?));
        println!(
            "STARTED\t{name}\t{status}\tentered {}\t{} scripts\tfirst refusal: {}",
            start.entered,
            start.scripts,
            start.first_refusal.as_deref().unwrap_or("none"),
        );
        for (what, count) in &start.refusals {
            println!("REFUSED\t{name}\t{count}\t{what}");
        }
        std::io::stdout().flush()?;
        started += 1;
        if STARTED.contains(&name.as_ref()) && !(start.entered && status.success()) {
            stopped.push(name.into_owned());
        }
    }
    ensure!(started > 0, "no installed world has '{only}' in its name");
    ensure!(stopped.is_empty(), "did not start: {}", stopped.join(", "));
    Ok(())
}

const PLAY: &str = "script_boot::new_game::one_household_of_an_installed_world";
/// How long the town may take to offer and to start a household.
const PLAY_LIMIT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// Plays until the parent has read what it waits for and ends the process.
fn play_on(host: &mut ScriptHost, _library: &Path) -> Result<i64> {
    let started = Instant::now();
    let (mut frames, mut told) = (0, 0);
    while started.elapsed() < PLAY_LIMIT {
        let ticks = host.advance(-1)?;
        frames += 1;
        let minutes = started.elapsed().as_secs() / 30;
        if minutes > told {
            told = minutes;
            println!("PLAYED {frames} frames, {ticks} ticks");
        }
    }
    anyhow::bail!("nobody ended the session")
}

#[test]
#[ignore = "a child process of a_household_of_an_installed_world_is_played"]
fn one_household_of_an_installed_world() -> Result<()> {
    if std::env::var_os(CHILD).is_none() {
        return Ok(());
    }
    run_driven(Some(play_on))
}

/// Chooses a household of the town with the game's own panels and plays on
/// for a while. Prints the refusals of the whole session.
///
/// `OPENHOOD_TEST_WORLD` names another world file than Sunset Valley.
/// `OPENHOOD_LIVE_EVENT` chooses another household, or `move-in`, which must
/// leave no furniture of the sold house.
#[test]
#[ignore = "requires the installed game, a GPU, the Mono SDK and the matching ScriptCore DLL"]
fn a_household_of_an_installed_world_is_played() -> Result<()> {
    let scratch = configured_path("OPENHOOD_BOOT_SCRATCH")?.join("new-game-play");
    fs::create_dir_all(&scratch)?;
    let log_path = scratch.join("session.log");
    let log = fs::File::create(&log_path)?;
    let world = std::env::var("OPENHOOD_TEST_WORLD").unwrap_or_else(|_| "Sunset Valley".into());
    let event = std::env::var("OPENHOOD_LIVE_EVENT").unwrap_or_else(|_| "household".into());
    let mut session = Command::new(std::env::current_exe()?)
        .args(["--exact", PLAY, "--ignored", "--nocapture"])
        .env(CHILD, "1")
        .env("OPENHOOD_BOOT_WORLD", format!("{world}.world"))
        .env_remove("OPENHOOD_BOOT_SAVE")
        .env("OPENHOOD_BOOT_LIVE", "1")
        .env("OPENHOOD_BOOT_SCRATCH", &scratch)
        .env("OPENHOOD_BOOT_RANDOM_SEED", "5")
        .env("OPENHOOD_LIVE_EVENT", event)
        .env(NO_DIALOGS, "1")
        // A check stops at an unsupported call, although it has a window.
        .env("OPENHOOD_LIVE_CONTINUE", "0")
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()?;
    let started = Instant::now();
    let read =
        || Ok::<_, std::io::Error>(String::from_utf8_lossy(&fs::read(&log_path)?).into_owned());
    let mut played = None;
    let ended = loop {
        std::thread::sleep(std::time::Duration::from_secs(2));
        if let Some(status) = session.try_wait()? {
            break format!("the session ended with {status}");
        }
        let log = read()?;
        if let Some(line) = log.lines().find(|line| line.contains(": EVENT_REFUSED ")) {
            break line.to_owned();
        }
        if played.is_none() && log.lines().any(|line| line.contains(" is played")) {
            played = Some(Instant::now());
        }
        if played.is_some_and(|since| since.elapsed().as_secs() > 60) {
            break String::new();
        }
        if started.elapsed() > PLAY_LIMIT {
            break "no household within the time".into();
        }
    };
    let _ = session.kill();
    session.wait()?;
    let log = read()?;
    for (what, count) in &Start::read(&log).refusals {
        println!("REFUSED\t{world}\t{count}\t{what}");
    }
    ensure!(ended.is_empty(), "{ended}");
    // `move-in` buys the house without its furniture.
    let left = log.lines().find(|line| line.contains(" are gone, left "));
    ensure!(left.is_none(), "{left:?}");
    Ok(())
}

#[test]
fn a_log_names_its_first_refusal_and_counts_the_rest() {
    let log = "BOOT_STAGE\tcompleted original InitObjects callbacks (12)\n\
        BOOT_STAGE\tNEW_SCRIPT_NOT_STARTED Town.Statue 5\n\
        BOOT_STAGE\tNEW_SCRIPT_NOT_STARTED Town.Mural 2\n\
        BOOT_STAGE\tentered original InWorld state of a new game (household choice True)\n";
    let start = Start::read(log);
    assert_eq!(start.scripts, 12);
    assert!(start.entered);
    let first = start.first_refusal.as_deref();
    assert_eq!(first, Some("NEW_SCRIPT_NOT_STARTED Town.Statue 5"));
    assert_eq!(start.refusals["Town.Statue"], 5);
    assert_eq!(start.refusals["Town.Mural"], 2);

    let stopped = Start::read(
        "Saved world blocked by 0 missing and unsupported calls {\"First\": 1}\n\
        Saved world blocked by 0 missing and unsupported calls {\"First\": 3, \"Second\": 2}\n\
        Error: the world did not start\n",
    );
    assert_eq!(
        (stopped.refusals["First"], stopped.refusals["Second"]),
        (3, 2)
    );
    assert!(!stopped.entered);
    assert_eq!(stopped.refusals["the world did not start"], 1);
}

#[test]
fn a_log_counts_the_failures_that_do_not_stop_the_start() {
    let start = Start::read(
        "SWARM_FAIL entry=Swarm_Start effect=0x90 name=bowl: unsupported modifiers\n\
        SWARM_FAIL entry=Swarm_Start effect=0xB0 name=bowl: missing Swarm effect\n\
        LOT_FAIL check=roofs lot=0000000000000007: no roof\n\
        BOOT_STAGE\tentered original InWorld state of a new game (household choice True)\n",
    );
    assert!(start.entered);
    let first = start.first_refusal.as_deref();
    assert_eq!(
        first,
        Some("SWARM_FAIL entry=Swarm_Start effect=0x90 name=bowl: unsupported modifiers")
    );
    let expected = [("LOT_FAIL roofs", 1), ("SWARM_FAIL Swarm_Start bowl", 2)];
    let expected = expected.map(|(what, count)| (what.to_owned(), count));
    assert_eq!(start.refusals, BTreeMap::from(expected));
}
