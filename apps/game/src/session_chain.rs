//! Plays the game from its main menu to a world and back.
//!
//! A process mounts one world and never unloads it, so each world and each
//! main menu gets a process of its own. The scripts ask for the next one
//! exactly as in the original: with the load of a world, or with the way back
//! to the menu, which they take only after a complete save. The old window
//! stays, with the game's own loading screen or its last frame, until the next
//! one shows the game.

use std::{
    env,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};

/// The folder in which a game process and its supervisor leave each other
/// notes. Its presence alone tells that the program has a main menu.
pub(crate) const FOLDER: &str = "OPENHOOD_BOOT_CHAIN";
const SAVE: &str = "OPENHOOD_BOOT_SAVE";
const SLOT: &str = "OPENHOOD_BOOT_SLOT";
const WORLD: &str = "OPENHOOD_BOOT_WORLD";
const SCRATCH: &str = "OPENHOOD_BOOT_SCRATCH";
const TIMEOUT: &str = "OPENHOOD_BOOT_TIMEOUT_MS";

const NEXT: &str = "next.json";
const SHOWN: &str = "shown";
const LEAVE: &str = "leave";
const REFUSED: &str = "refused";
/// Held in the folder of the saves by the program that plays there.
const PLAYING: &str = "playing.lock";

const POLL: Duration = Duration::from_millis(20);
/// How long a process may take to close its window once another one shows.
const CLOSE_LIMIT: Duration = Duration::from_secs(60);

/// What the player plays next.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Next {
    Menu,
    /// The file name of an installed world.
    World(String),
    /// A slot folder and the name of the save for the player.
    Save(PathBuf, String),
}

impl Next {
    fn environment(&self) -> [(&'static str, Option<OsString>); 3] {
        let (mut world, mut save, mut slot) = (None, None, None);
        match self {
            Self::Menu => {}
            Self::World(name) => world = Some(name.into()),
            Self::Save(path, name) => {
                save = Some(path.into());
                slot = Some(name.into());
            }
        }
        [(WORLD, world), (SAVE, save), (SLOT, slot)]
    }
}

/// The notes of one game process.
#[derive(Clone, Debug)]
pub(crate) struct Notes(PathBuf);

impl Notes {
    /// The notes of this process, if a supervisor started it.
    pub(crate) fn of_this_process() -> Option<Self> {
        env::var_os(FOLDER)
            .filter(|folder| !folder.is_empty())
            .map(|folder| Self(folder.into()))
    }

    #[cfg(test)]
    pub(crate) fn in_folder(folder: &Path) -> Self {
        Self(folder.to_owned())
    }

    /// Asks for the next process. The supervisor never reads a part of a note.
    pub(crate) fn ask(&self, next: &Next) -> Result<()> {
        let mut note = tempfile::NamedTempFile::new_in(&self.0)?;
        serde_json::to_writer(&mut note, next)?;
        note.persist(self.0.join(NEXT))
            .context("ask for the next world")?;
        Ok(())
    }

    /// The player closed the window instead of waiting.
    pub(crate) fn take_back(&self) -> Result<()> {
        match fs::remove_file(self.0.join(NEXT)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                Err(error).context("take back the request for the next world")
            }
            _ => Ok(()),
        }
    }

    fn next(&self) -> Result<Option<Next>> {
        match fs::read(self.0.join(NEXT)) {
            Ok(note) => serde_json::from_slice(&note)
                .context("read the request for the next world")
                .map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).context("read the request for the next world"),
        }
    }

    fn asks(&self) -> bool {
        self.0.join(NEXT).exists()
    }

    /// What this process asked for did not open. It may ask again.
    fn refuse(&self) -> Result<()> {
        self.take_back()?;
        fs::write(self.0.join(REFUSED), []).context("report the world that did not open")
    }

    /// Hears once that the requested world did not open.
    pub(crate) fn take_refusal(&self) -> Result<bool> {
        match fs::remove_file(self.0.join(REFUSED)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error).context("read that the requested world did not open"),
        }
    }

    /// The window has shown the game.
    pub(crate) fn mark_shown(&self) -> Result<()> {
        fs::write(self.0.join(SHOWN), []).context("report the window of the game")
    }

    fn is_shown(&self) -> bool {
        self.0.join(SHOWN).exists()
    }

    fn release(&self) -> Result<()> {
        fs::write(self.0.join(LEAVE), []).context("release the window of the last game")
    }

    /// Another window has taken over.
    pub(crate) fn is_released(&self) -> bool {
        self.0.join(LEAVE).exists()
    }
}

/// Whether the program was started like the original: without an argument, on a
/// computer where it knows the installation.
pub(crate) fn is_wanted(arguments: usize, installation: Option<OsString>) -> bool {
    arguments == 0 && installation.is_some_and(|path| !path.is_empty())
}

/// One game process. Dropping it ends the process.
struct Game {
    child: Child,
    notes: Notes,
}

impl Game {
    fn ended(&mut self) -> Result<Option<ExitStatus>> {
        self.child.try_wait().context("poll the game process")
    }

    fn close(&mut self) -> Result<()> {
        self.notes.release()?;
        let asked = Instant::now();
        while self.ended()?.is_none() {
            // It has nothing left to save: the scripts asked for the next world.
            if asked.elapsed() > CLOSE_LIMIT {
                eprintln!("The last game process did not close and is ended");
                break;
            }
            thread::sleep(POLL);
        }
        Ok(())
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) && self.child.kill().is_ok() {
            let _ = self.child.wait();
        }
    }
}

/// Runs game processes, from the main menu on, until the player quits.
pub(crate) fn run() -> Result<()> {
    let folder = tempfile::Builder::new()
        .prefix("openhood-game-")
        .tempdir()?;
    let scratch = scratch(|name| env::var_os(name))?;
    fs::create_dir_all(&scratch).with_context(|| format!("create {}", scratch.display()))?;
    let Some(_playing) = only_program(&scratch)? else {
        // Like the original, which ends without a word.
        eprintln!(
            "OpenHood already plays with the saves in {}",
            scratch.display()
        );
        return Ok(());
    };
    supervise(|next, number| {
        let notes = folder.path().join(number.to_string());
        fs::create_dir(&notes)?;
        let mut command = Command::new(env::current_exe().context("locate OpenHood executable")?);
        command.arg("--script-boot-child");
        configure(&mut command, next, number, &scratch, |name| {
            env::var_os(name)
        });
        println!("GAME_PROCESS\t{number}\t{next:?}");
        start(command, Notes(notes))
    })
}

fn start(mut command: Command, notes: Notes) -> Result<Game> {
    command.env(FOLDER, &notes.0).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let child = command.spawn().context("start the game process")?;
    Ok(Game { child, notes })
}

/// Marks the folder as played in, for as long as the file is open. The system
/// closes it when the program ends in any way. `None` when another program has
/// marked it.
fn only_program(folder: &Path) -> Result<Option<fs::File>> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    const SHARING_VIOLATION: i32 = 32;
    match options.open(folder.join(PLAYING)) {
        Ok(file) => Ok(Some(file)),
        Err(error) if cfg!(windows) && error.raw_os_error() == Some(SHARING_VIOLATION) => Ok(None),
        Err(error) => Err(error).context("mark the folder of the saves as in use"),
    }
}

fn supervise(mut start: impl FnMut(&Next, u32) -> Result<Game>) -> Result<()> {
    let mut number = 1;
    let mut game = start(&Next::Menu, number)?;
    loop {
        let Some(next) = wait_for_request(&mut game)? else {
            return Ok(());
        };
        number += 1;
        let mut following = start(&next, number)?;
        match wait_for_window(&mut following, &game.notes)? {
            Opening::Shown => {
                game.close()?;
                game = following;
            }
            // The player closed the old window, which ends now.
            Opening::Cancelled => {}
            Opening::Failed(status) => {
                ensure!(
                    next != Next::Menu && game.ended()?.is_none(),
                    "the game process ended with {status}"
                );
                eprintln!("{next:?} did not open ({status}), the main menu goes on");
                game.notes.refuse()?;
            }
        }
    }
}

/// How the start of the next process went.
enum Opening {
    Shown,
    Cancelled,
    /// The process ended without a window.
    Failed(ExitStatus),
}

/// `asking` belongs to the process that asked for the following one.
fn wait_for_window(following: &mut Game, asking: &Notes) -> Result<Opening> {
    loop {
        // In this order: a window can show just before the end.
        let ended = following.ended()?;
        if following.notes.is_shown() {
            return Ok(Opening::Shown);
        }
        match ended {
            // Closed before its first picture.
            Some(status) if status.success() => return Ok(Opening::Shown),
            _ if !asking.asks() => return Ok(Opening::Cancelled),
            Some(status) => return Ok(Opening::Failed(status)),
            None => thread::sleep(POLL),
        }
    }
}

/// `None` when the player has quit.
fn wait_for_request(game: &mut Game) -> Result<Option<Next>> {
    loop {
        // In this order: a note can come just before the end.
        let ended = game.ended()?;
        if let Some(next) = game.notes.next()? {
            return Ok(Some(next));
        }
        match ended {
            Some(status) if status.success() => return Ok(None),
            Some(status) => bail!("the game process ended with {status}"),
            None => thread::sleep(POLL),
        }
    }
}

/// The folder that keeps the saves of OpenHood between two starts.
fn scratch(variable: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf> {
    let set = |name| variable(name).filter(|value| !value.is_empty());
    if let Some(folder) = set(SCRATCH) {
        return Ok(folder.into());
    }
    let data = PathBuf::from(set("LOCALAPPDATA").context("set OPENHOOD_BOOT_SCRATCH")?);
    ensure!(data.is_absolute(), "LOCALAPPDATA is not an absolute path");
    Ok(data.join("openhood").join("game"))
}

fn configure(
    command: &mut Command,
    next: &Next,
    number: u32,
    scratch: &Path,
    variable: impl Fn(&str) -> Option<OsString>,
) {
    command.env("OPENHOOD_BOOT_LIVE", "1").env(SCRATCH, scratch);
    for (name, value) in next.environment() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    for name in [
        "OPENHOOD_BOOT_GENERATE_THUMBNAILS",
        "OPENHOOD_BOOT_MEMORY_PROFILE",
        "OPENHOOD_BOOT_MONO_PROFILE",
        "OPENHOOD_BOOT_PROFILE",
        "OPENHOOD_BOOT_SAVED_PROFILE",
        "OPENHOOD_BOOT_TRACY_READY",
    ] {
        command.env_remove(name);
    }
    if variable(TIMEOUT).is_none() {
        // A town may take minutes to load. Its own limit ends a hanging one.
        command.env(TIMEOUT, "1800000");
    }
    // Each process plays its own script and writes its own table.
    for name in ["OPENHOOD_LIVE_INPUT", "OPENHOOD_LIVE_INTERVALS"] {
        if let Some(path) = variable(name).filter(|path| !path.is_empty()) {
            command.env(name, numbered(Path::new(&path), number));
        }
    }
}

/// `input.txt` belongs to the first process, `input-2.txt` to the second.
fn numbered(path: &Path, number: u32) -> PathBuf {
    if number == 1 {
        return path.to_owned();
    }
    let mut name = path.file_stem().unwrap_or_default().to_owned();
    name.push(format!("-{number}"));
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::BTreeMap};

    const NOTED: &str = "session_chain::tests::a_noted_process";
    /// What `a_noted_process` does, in this order.
    const PLAN: &str = "OPENHOOD_TEST_CHAIN_PLAN";

    fn save() -> Next {
        Next::Save("store/version-3/data.sims3".into(), "Семья.sims3".into())
    }

    /// Plays the part of a game process for the tests below.
    #[test]
    fn a_noted_process() -> Result<()> {
        let (Some(notes), Some(plan)) = (Notes::of_this_process(), env::var_os(PLAN)) else {
            return Ok(());
        };
        for step in plan.to_string_lossy().split(' ') {
            match step {
                "show" => notes.mark_shown()?,
                "save" => notes.ask(&save())?,
                "menu" => notes.ask(&Next::Menu)?,
                "take-back" => notes.take_back()?,
                "wait" => {
                    while !notes.is_released() {
                        thread::sleep(POLL);
                    }
                }
                "refused" => {
                    while !notes.take_refusal()? {
                        thread::sleep(POLL);
                    }
                    ensure!(!notes.asks(), "the refused request is still there");
                }
                "stay" => thread::sleep(Duration::from_secs(120)),
                "pause" => thread::sleep(Duration::from_millis(300)),
                "fail" => bail!("the town did not start"),
                step => bail!("unknown step {step}"),
            }
        }
        Ok(())
    }

    /// Supervises one process for each plan and returns what they were for.
    fn play(plans: &[&str]) -> (Result<()>, Vec<Next>) {
        let folder = tempfile::tempdir().expect("a folder for the notes");
        let started = RefCell::new(Vec::new());
        let result = supervise(|next, number| {
            started.borrow_mut().push(next.clone());
            let notes = folder.path().join(number.to_string());
            fs::create_dir(&notes)?;
            let plan = plans
                .get(number as usize - 1)
                .context("one process too many")?;
            let mut command = Command::new(env::current_exe()?);
            command
                .args(["--exact", NOTED])
                .env(PLAN, plan)
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            start(command, Notes(notes))
        });
        (result, started.into_inner())
    }

    #[test]
    fn a_player_goes_from_the_menu_to_a_save_and_back() -> Result<()> {
        let (result, started) = play(&["show save wait", "pause show menu wait", "show"]);
        result?;
        assert_eq!(started, [Next::Menu, save(), Next::Menu]);
        Ok(())
    }

    #[test]
    fn a_player_who_closes_the_waiting_window_starts_nothing() -> Result<()> {
        // The second process never shows a window. It must not be left behind.
        let begin = Instant::now();
        let (result, started) = play(&["show save pause take-back", "stay"]);
        result?;
        assert_eq!(started.len(), 2);
        assert!(begin.elapsed() < Duration::from_secs(60));
        Ok(())
    }

    #[test]
    fn a_save_that_does_not_open_leads_back_to_the_same_menu() -> Result<()> {
        // The menu hears of it, and the player chooses again.
        let (result, started) = play(&["show save refused save wait", "pause fail", "show"]);
        result?;
        assert_eq!(started, [Next::Menu, save(), save()]);
        Ok(())
    }

    #[test]
    fn a_failure_that_no_menu_can_tell_ends_the_program() {
        for (plans, name) in [
            (&["show menu wait", "fail"][..], "the menu itself fails"),
            (&["show save wait", "show fail"], "the game stops later"),
            (&["show save", "pause fail"], "the menu is gone"),
        ] {
            let (result, started) = play(plans);
            assert_eq!(started.len(), 2, "{name}");
            let error = result.expect_err(name);
            assert!(
                error.to_string().contains("the game process ended with"),
                "{name}: {error}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_second_program_ends_while_the_first_plays_with_the_same_saves() -> Result<()> {
        let (folder, other) = (tempfile::tempdir()?, tempfile::tempdir()?);
        let first = only_program(folder.path())?;
        assert!(first.is_some());
        assert!(only_program(folder.path())?.is_none());
        assert!(only_program(other.path())?.is_some());
        drop(first);
        assert!(only_program(folder.path())?.is_some());
        Ok(())
    }

    #[test]
    fn a_window_waits_for_the_first_frame_of_the_next_one() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let notes = Notes(folder.path().into());
        assert_eq!(notes.next()?, None);
        assert!(!notes.is_shown() && !notes.is_released());
        notes.take_back()?;
        notes.ask(&save())?;
        assert_eq!(notes.next()?, Some(save()));
        notes.mark_shown()?;
        assert!(notes.is_shown() && !notes.is_released());
        notes.release()?;
        assert!(notes.is_released());
        notes.take_back()?;
        assert_eq!(notes.next()?, None);
        Ok(())
    }

    #[test]
    fn only_a_start_without_arguments_opens_the_main_menu() {
        for (arguments, installation, menu) in [
            (0, Some("D:/Game"), true),
            (0, Some(""), false),
            (0, None, false),
            (1, Some("D:/Game"), false),
        ] {
            assert_eq!(
                is_wanted(arguments, installation.map(Into::into)),
                menu,
                "{arguments} {installation:?}"
            );
        }
    }

    #[test]
    fn a_process_gets_its_own_world_and_no_measurement() {
        let set = |name: &str| {
            ["OPENHOOD_LIVE_INPUT", "OPENHOOD_BOOT_PROFILE"]
                .contains(&name)
                .then(|| "run/input.txt".into())
        };
        let environment = |next: &Next, number| {
            let mut command = Command::new("game");
            configure(&mut command, next, number, Path::new("scratch"), set);
            command
                .get_envs()
                .map(|(name, value)| (name.to_owned(), value.map(ToOwned::to_owned)))
                .collect::<BTreeMap<_, _>>()
        };
        let value = |all: &BTreeMap<OsString, Option<OsString>>, name: &str| {
            all.get(std::ffi::OsStr::new(name)).cloned()
        };
        let menu = environment(&Next::Menu, 1);
        for name in [WORLD, SAVE, SLOT, "OPENHOOD_BOOT_PROFILE"] {
            assert_eq!(value(&menu, name), Some(None), "{name} is not inherited");
        }
        assert_eq!(value(&menu, SCRATCH), Some(Some("scratch".into())));
        let input = "OPENHOOD_LIVE_INPUT";
        assert_eq!(value(&menu, input), Some(Some("run/input.txt".into())));

        let town = environment(&Next::World("Sunset Valley.world".into()), 2);
        let expected = Path::new("run").join("input-2.txt").into_os_string();
        assert_eq!(value(&town, input), Some(Some(expected)));
        assert_eq!(
            value(&town, WORLD),
            Some(Some("Sunset Valley.world".into()))
        );
        assert_eq!(value(&town, SAVE), Some(None));

        let saved = environment(&save(), 3);
        assert_eq!(value(&saved, SLOT), Some(Some("Семья.sims3".into())));
        assert_eq!(value(&saved, WORLD), Some(None));
    }

    #[test]
    fn saves_stay_in_the_folder_of_the_user_between_two_starts() -> Result<()> {
        let data = env::temp_dir();
        let local = |name: &str| (name == "LOCALAPPDATA").then(|| data.clone().into_os_string());
        assert_eq!(scratch(local)?, data.join("openhood").join("game"));
        let chosen = |name: &str| (name == SCRATCH).then(|| "D:/games".into());
        assert_eq!(scratch(chosen)?, Path::new("D:/games"));
        assert!(scratch(|_| None).is_err());
        Ok(())
    }
}
