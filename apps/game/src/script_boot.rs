use std::{
    ffi::OsStr,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::{ensure, Context, Result};
use oh_scriptcore::SavedLotSelection;
use oh_scripthost::{read_legacy_install, ManagedValue, RewriteCacheUse, ScriptHost};
use serde::Serialize;

use crate::process_memory::ProcessMemory;
use crate::saved_scene::{
    menu::MenuScene, new_game_lot, requested_death, requested_events, requested_follow,
    requested_input, requested_save, requested_speed, requested_weather, LiveDeath, LiveFollow,
    LiveInput, LiveWeather, SavedSceneBinding, Scripts, WindowDriver,
};
use crate::session_chain::{Next, Notes};

const BOOT_TRACE: &str = "OpenHood.Compat.BootTrace";
pub(crate) const NO_DIALOGS: &str = "OPENHOOD_LIVE_NO_DIALOGS";

/// Whether the game's own dialogs are switched off, and the line that says so
/// or names an ignored value. A measurement may use the switch too: nobody
/// answers its dialogs either. It must show in every report, because the
/// household then declines what a player could have accepted.
pub(crate) fn dialogs_off(value: Option<&OsStr>) -> (bool, Option<String>) {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return (false, None);
    };
    if value == "1" {
        let line = format!(
            "{NO_DIALOGS}=1: the game's dialogs are off, so opportunities and invitations are declined"
        );
        return (true, Some(line));
    }
    (
        false,
        Some(format!("{NO_DIALOGS}={value:?} is ignored: expected 1")),
    )
}

#[derive(Serialize)]
struct StartupMemory {
    before_managed_entry: ProcessMemory,
    after_managed_return: ProcessMemory,
}

#[derive(Serialize)]
struct SavedProfileWindow {
    target_ticks: i64,
    elapsed_ticks: i64,
    frames: i64,
    task_dispatches: i64,
    elapsed_wall_ns: u128,
    /// `OPENHOOD_LIVE_NO_DIALOGS` was on: opportunities, invitations and
    /// questions were declined without a player.
    dialogs_off: bool,
    /// Memories whose Sims the scripts kept hidden, so they got no picture.
    photos_without_picture: u64,
    /// Memories without a picture because OpenHood had no model of a subject.
    photos_missed: u64,
    /// Live frames without a picture, because the GPU device was lost and no
    /// other could be built yet.
    frames_undrawn: u64,
    /// Why the measurement does not count. The file is written all the same.
    invalid: Option<String>,
    before_workload: Option<ProcessMemory>,
    after_workload: Option<ProcessMemory>,
}

/// Plays a session to its end and returns the elapsed game ticks.
type Play = fn(&mut ScriptHost, &Path) -> Result<i64>;

/// What advances the frames of a saved session.
enum Player {
    /// The 50-hour measurement on the managed side.
    Measurement,
    /// The live window, which may keep a requested speed and play an input script.
    Window(Option<i32>, Option<LiveInput>),
    /// A test without a window.
    Script(Play),
}

pub(crate) fn run() -> Result<()> {
    run_driven(None)
}

/// Boots the configured session. `headless` takes the place of its window.
fn run_driven(headless: Option<Play>) -> Result<()> {
    if let (_, Some(line)) = dialogs_off(std::env::var_os(NO_DIALOGS).as_deref()) {
        stage(&line)?;
    }
    stage("read host configuration")?;
    let scratch = configured_path("OPENHOOD_BOOT_SCRATCH")?;
    let root = configured_path("OPENHOOD_GAME_DIR")?;
    let library = configured_path("OPENHOOD_NATIVE_LIBRARY")?;
    let cecil = fs::read(configured_path("OPENHOOD_MONO_CECIL")?).context("read Mono.Cecil")?;
    let compatibility =
        fs::read(configured_path("OPENHOOD_MONO_COMPAT")?).context("read oh-compat")?;
    let aliases =
        fs::read(configured_path("OPENHOOD_NATIVE_ALIASES")?).context("read native redirects")?;

    stage("mount installation VFS")?;
    let images = read_legacy_install(&root, Some(&scratch.join("scripts-index")))?;

    stage("load installed assemblies into Mono")?;
    let profile_path = std::env::var_os("OPENHOOD_BOOT_MONO_PROFILE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let mut host = if profile_path.is_some() {
        ScriptHost::new_profiled()?
    } else {
        ScriptHost::new()?
    };
    for module in [
        "Sims3Common",
        "Sims3Common.dll",
        "UTFConnector",
        "UTFConnector.dll",
        "OpenHoodTaskBridge",
    ] {
        host.map_native_library(module, &library)?;
    }
    let load =
        host.load_legacy_assemblies_with_native_aliases(images, &cecil, &compatibility, aliases)?;
    let imports = host.resolve_mapped_native_imports()?;
    println!(
        "Loaded {} application images and resolved {imports} native imports",
        load.application_images
    );
    stage(match load.rewrite_cache {
        RewriteCacheUse::Hit => "took the rewritten assemblies of an earlier start",
        RewriteCacheUse::Stored => "rewrote the assemblies and kept them for the next start",
        RewriteCacheUse::NotStored => "rewrote the assemblies, the next start does it again",
        RewriteCacheUse::Off => "rewrote the assemblies without a cache",
    })?;

    let save = std::env::var_os("OPENHOOD_BOOT_SAVE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let live = std::env::var_os("OPENHOOD_BOOT_LIVE").is_some_and(|value| value == "1");
    let world = std::env::var_os("OPENHOOD_BOOT_WORLD").filter(|name| !name.is_empty());
    if let Some(notes) = Notes::of_this_process().filter(|_| save.is_none() && world.is_none()) {
        return run_menu(&mut host, &library, notes);
    }
    let start = match (&save, &world) {
        (Some(save), _) => {
            Some(SavedLotSelection::open(save).context("select the saved household lot")?)
        }
        // Without a window the scripts of a world start without its scene.
        (None, Some(world)) if live => {
            let name = world.to_str().context("the world name is not Unicode")?;
            Some(new_game_lot(&library, name).context("select a lot of the new game")?)
        }
        _ => None,
    };
    let saved_scene = start
        .map(|start| SavedSceneBinding::attach(&library, &root, start))
        .transpose()
        .context("attach the saved-lot frame producer")?;
    let _catalog =
        if save.is_none() && std::env::var_os("OPENHOOD_BOOT_GENERATE_THUMBNAILS").is_some() {
            Some(crate::saved_scene::startup_thumbnails::Registration::attach(&library, &root)?)
        } else {
            None
        };

    stage("enter managed boot")?;
    let saved_profile = std::env::var_os("OPENHOOD_BOOT_SAVED_PROFILE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    if live || saved_profile.is_some() {
        ensure!(
            saved_profile.is_none() || profile_path.is_some(),
            "saved profiling requires a Mono profile destination"
        );
        ensure!(
            saved_profile.is_none() || save.is_some(),
            "saved profiling requires OPENHOOD_BOOT_SAVE"
        );
        let scene = saved_scene
            .as_ref()
            .context("live simulation requires OPENHOOD_BOOT_SAVE or OPENHOOD_BOOT_WORLD")?;
        let new_game = save.is_none();
        // Checked before the long load, not after it.
        let requested = std::env::var_os("OPENHOOD_LIVE_SPEED");
        let (keep_speed, warning) = requested_speed(requested.as_deref(), saved_profile.is_some())?;
        let requested = std::env::var_os("OPENHOOD_LIVE_METEOR");
        let (death, death_warning) =
            requested_death(requested.as_deref(), saved_profile.is_some())?;
        let requested = std::env::var_os("OPENHOOD_LIVE_WEATHER");
        let (weather, weather_warning) =
            requested_weather(requested.as_deref(), saved_profile.is_some())?;
        let requested = std::env::var_os("OPENHOOD_LIVE_FOLLOW");
        let (follow, follow_warning) =
            requested_follow(requested.as_deref(), saved_profile.is_some())?;
        let requested = std::env::var_os("OPENHOOD_LIVE_SAVE");
        let (save, save_warning) = requested_save(requested.as_deref(), saved_profile.is_some())?;
        let requested = std::env::var_os("OPENHOOD_LIVE_EVENT");
        let (events, events_warning) =
            requested_events(requested.as_deref(), saved_profile.is_some())?;
        let requested = std::env::var_os("OPENHOOD_LIVE_INPUT");
        let (input, input_warning) =
            requested_input(requested.as_deref(), saved_profile.is_some())?;
        for warning in [
            warning,
            death_warning,
            weather_warning,
            follow_warning,
            save_warning,
            events_warning,
            input_warning,
        ]
        .into_iter()
        .flatten()
        {
            stage(&warning)?;
        }
        boot_result(host.invoke_static(BOOT_TRACE, "Run", &[])?)?;
        run_saved_session(
            &mut host,
            &library,
            scene,
            match headless {
                Some(play) => Player::Script(play),
                None if live => Player::Window(keep_speed, input),
                None => Player::Measurement,
            },
            Requests {
                new_game,
                weather,
                death,
                follow,
                save,
                events,
            },
            saved_profile.as_deref(),
            profile_path.as_deref(),
        )?;
        return crate::automation_exit::finish(&library);
    }
    if profile_path.is_some() {
        if std::env::var_os("OPENHOOD_BOOT_PROFILE").is_some_and(|value| value == "1") {
            host.attach_managed_profile_bridge(&library)?;
        }
        host.start_profile()?;
    }
    let memory = std::env::var_os("OPENHOOD_BOOT_MEMORY_PROFILE")
        .map(PathBuf::from)
        .map(|path| {
            ProcessMemory::sample()
                .context("sample process memory before managed entry")
                .map(|before| (path, before))
        })
        .transpose()?;
    let result = host.invoke_static(BOOT_TRACE, "Run", &[]);
    let memory = memory
        .map(|(path, before_managed_entry)| -> Result<_> {
            let after_managed_return =
                ProcessMemory::sample().context("sample process memory after managed return")?;
            Ok((
                path,
                StartupMemory {
                    before_managed_entry,
                    after_managed_return,
                },
            ))
        })
        .transpose();
    if let Some(path) = profile_path {
        write_profile(&path, &host.finish_profile()?)?;
    }
    if let Some((path, memory)) = memory? {
        write_profile(&path, &memory)?;
    }
    boot_result(result?)?;
    crate::automation_exit::finish(&library)
}

/// Whether the game answers its own dialogs, because nobody else would.
fn no_dialogs() -> bool {
    dialogs_off(std::env::var_os(NO_DIALOGS).as_deref()).0
}

/// Shows the main menu of the game until it is left for a world or closed.
fn run_menu(host: &mut ScriptHost, library: &Path, notes: Notes) -> Result<()> {
    let requested = std::env::var_os("OPENHOOD_LIVE_INPUT");
    let (input, warning) = requested_input(requested.as_deref(), false)?;
    if let Some(warning) = warning {
        stage(&warning)?;
    }
    let scene = MenuScene::attach(library)?;
    stage("enter managed boot")?;
    boot_result(host.invoke_static(BOOT_TRACE, "Run", &[])?)?;
    let mut window = scene.live_window()?;
    window.attended = input.is_none() && !no_dialogs();
    window.input = input;
    stage("open the window for the main menu")?;
    let mut menu = window.link(
        Menu {
            host,
            scene: &scene,
            asks: false,
        },
        notes,
    );
    window.run(None, &mut menu)?;
    menu.closed()?;
    stage("the main menu was closed")?;
    crate::automation_exit::finish(library)
}

/// The scripts of a session without a world.
struct Menu<'a> {
    host: &'a mut ScriptHost,
    scene: &'a MenuScene,
    asks: bool,
}

impl WindowDriver for Menu<'_> {
    fn advance(&mut self, _speed: i32) -> Result<i64> {
        self.asks = driver_count(self.host, "AdvanceMenuFrame", &[])? != 0;
        Ok(0)
    }

    /// The menu has no game speed that a player could keep.
    fn current_speed(&mut self) -> Result<i32> {
        Ok(0)
    }

    fn show_played_sim(&mut self) -> Result<()> {
        Ok(())
    }

    fn ask_to_quit(&mut self) -> Result<()> {
        self.host.ask_to_quit()
    }

    /// The menu has no household.
    fn play_obstacle(&mut self) -> Result<i64> {
        Ok(2)
    }
}

impl Scripts for Menu<'_> {
    fn wanted(&mut self) -> Result<Option<Next>> {
        self.asks.then(|| self.scene.requested()).transpose()
    }

    fn refused(&mut self) -> Result<()> {
        self.host
            .invoke_static(BOOT_TRACE, "RequestedWorldFailed", &[])
            .context("tell the game that its world did not open")?;
        Ok(())
    }
}

/// The scripts of a world. They can go back to the main menu.
impl Scripts for &mut ScriptHost {
    fn wanted(&mut self) -> Result<Option<Next>> {
        let leaves = driver_count(self, "LiveSessionLeavesForMenu", &[])? != 0;
        Ok(leaves.then_some(Next::Menu))
    }

    fn refused(&mut self) -> Result<()> {
        anyhow::bail!("a world that was left cannot go on")
    }
}

/// What the environment asks of a live session.
struct Requests {
    /// A world without a save.
    new_game: bool,
    weather: Option<LiveWeather>,
    death: Option<LiveDeath>,
    follow: Option<LiveFollow>,
    save: Option<i32>,
    events: Option<String>,
}

fn run_saved_session(
    host: &mut ScriptHost,
    library: &Path,
    scene: &SavedSceneBinding,
    mut player: Player,
    Requests {
        new_game,
        weather,
        death,
        follow,
        save,
        events,
    }: Requests,
    output: Option<&Path>,
    mono: Option<&Path>,
) -> Result<()> {
    stage(if new_game {
        "verify the new game is ready for live simulation"
    } else {
        "verify the selected save is active and ready for live simulation"
    })?;

    let ManagedValue::I64(target_ticks) = host
        .invoke_static(BOOT_TRACE, "PrepareSavedProfile", &[])
        .context("prepare the live saved-world profiling window")?
    else {
        anyhow::bail!("expected the 50-hour target as signed simulation ticks");
    };
    ensure!(
        target_ticks > 0,
        "saved world returned an invalid profiling target"
    );
    if let Some(LiveWeather { season, weather }) = weather {
        host.invoke_static(
            BOOT_TRACE,
            "RequestLiveWeather",
            &[ManagedValue::I32(season), ManagedValue::I32(weather)],
        )
        .context("request weather in the live session")?;
    }
    if let Some(LiveDeath { minutes, direct }) = death {
        host.invoke_static(
            BOOT_TRACE,
            "RequestLiveDeath",
            &[ManagedValue::I32(minutes), ManagedValue::Bool(direct)],
        )
        .context("request a death in the live session")?;
    }
    if let Some(follow) = follow {
        let (id, name) = match follow {
            LiveFollow::Played => (0, Vec::new()),
            LiveFollow::Id(id) => (id, Vec::new()),
            LiveFollow::Name(name) => (0, name.into_bytes()),
        };
        host.invoke_static(
            BOOT_TRACE,
            "RequestLiveFollow",
            &[ManagedValue::I64(id as i64), ManagedValue::Bytes(name)],
        )
        .context("request a Sim for the script camera to follow")?;
    }
    if let Some(minutes) = save {
        host.invoke_static(BOOT_TRACE, "RequestLiveSave", &[ManagedValue::I32(minutes)])
            .context("request a save in the live session")?;
    }
    if let Some(events) = events {
        let events = ManagedValue::Bytes(events.into_bytes());
        host.invoke_static(BOOT_TRACE, "RequestLiveEvents", &[events])
            .context("request events in the live session")?;
    }
    let window = if let Player::Window(keep_speed, input) = &mut player {
        let mut window = scene.live_window()?;
        window.keep_speed = *keep_speed;
        // Nobody answers a dialog of an unattended session.
        window.attended = input.is_none() && !no_dialogs();
        window.input = input.take();
        Some(window)
    } else {
        None
    };
    if mono.is_some() && std::env::var_os("OPENHOOD_BOOT_PROFILE").is_some_and(|value| value == "1")
    {
        host.attach_managed_profile_bridge(library)?;
    }
    let before_workload = cfg!(windows).then(ProcessMemory::sample).transpose()?;
    if output.is_some() {
        stage("measure 50 game hours after save activation")?;
    } else {
        stage(if new_game {
            "open the live window for the new game"
        } else {
            "open the live window for the restored household"
        })?;
    }
    if mono.is_some() {
        host.start_profile()?;
    }
    host.invoke_static(BOOT_TRACE, "BeginSavedFrames", &[])?;
    let started = Instant::now();
    let workload = if let Player::Script(play) = player {
        play(host, library)
    } else if let Some(window) = window {
        match Notes::of_this_process().filter(|_| output.is_none()) {
            Some(notes) => {
                let mut linked = window.link(&mut *host, notes);
                window.run(None, &mut linked).and_then(|ticks| {
                    linked.closed()?;
                    Ok(ticks)
                })
            }
            None => window.run(output.map(|_| target_ticks), host),
        }
    } else {
        driver_count(host, "RunSavedProfile", &[])
    };
    let elapsed_wall_ns = started.elapsed().as_nanos();
    let after_workload = cfg!(windows).then(ProcessMemory::sample).transpose();
    let frames = driver_count(host, "SavedFrameCount", &[]);
    let ended = host.ended();
    let finish = driver_count(host, "FinishSavedProfile", &[]);
    let profile = mono.map(|_| host.finish_profile()).transpose();
    let elapsed_ticks = workload?;
    let [photos_without_picture, photos_missed] = scene.photos_without_picture()?;
    let mut window = SavedProfileWindow {
        target_ticks,
        elapsed_ticks,
        frames: frames?,
        task_dispatches: finish?,
        elapsed_wall_ns,
        dialogs_off: no_dialogs(),
        photos_without_picture,
        photos_missed,
        frames_undrawn: crate::saved_scene::undrawn_frames(),
        invalid: None,
        before_workload,
        after_workload: after_workload?,
    };
    stage(&window.summary(ended?))?;
    // A live session plays on after a script error. A measurement must not hide it.
    let scripts = if output.is_some() {
        boot_result(host.invoke_static(BOOT_TRACE, "ScriptFailureReport", &[])?)
            .context("a script failed during the measured run")
    } else {
        Ok(())
    };
    let profile = profile?;
    window.publish(output, mono.zip(profile.as_ref()), scripts)
}

impl WindowDriver for ScriptHost {
    fn advance(&mut self, speed: i32) -> Result<i64> {
        driver_count(self, "AdvanceSavedFrame", &[ManagedValue::I32(speed)])
    }

    fn current_speed(&mut self) -> Result<i32> {
        let speed = driver_count(self, "CurrentGameSpeed", &[])?;
        i32::try_from(speed).context("the game reported an invalid speed")
    }

    fn show_played_sim(&mut self) -> Result<()> {
        self.invoke_static(BOOT_TRACE, "ShowPlayedSim", &[])
            .context("ask the game for the played Sim")?;
        Ok(())
    }

    fn ask_to_quit(&mut self) -> Result<()> {
        self.invoke_static(BOOT_TRACE, "AskToQuit", &[])
            .context("tell the game that its window is closed")?;
        Ok(())
    }

    fn ended(&mut self) -> Result<bool> {
        Ok(driver_count(self, "LiveSessionEnded", &[])? != 0)
    }

    fn play_obstacle(&mut self) -> Result<i64> {
        driver_count(self, "PlayObstacle", &[])
    }
}

fn driver_count(host: &mut ScriptHost, method: &str, args: &[ManagedValue]) -> Result<i64> {
    let ManagedValue::I64(count) = host.invoke_static(BOOT_TRACE, method, args)? else {
        anyhow::bail!("expected a 64-bit count from {method}");
    };
    ensure!(count >= 0, "{method} returned a negative count");
    Ok(count)
}

impl SavedProfileWindow {
    /// The session's last line. `ended` means that the game left the scene.
    fn summary(&self, ended: bool) -> String {
        let mut line = if ended {
            format!(
                "the game ended the session at tick {} after {} live frames and {} task dispatches",
                self.elapsed_ticks, self.frames, self.task_dispatches
            )
        } else {
            format!(
                "completed {} live frames, {} task dispatches, {} elapsed game ticks",
                self.frames, self.task_dispatches, self.elapsed_ticks
            )
        };
        if self.dialogs_off {
            line += ", dialogs were off and declined";
        }
        if self.frames_undrawn > 0 {
            line += &format!(
                ", {} live frames without a picture after a lost GPU device",
                self.frames_undrawn
            );
        }
        if self.photos_without_picture > 0 {
            line += &format!(
                ", {} memories without a picture of hidden or departed Sims",
                self.photos_without_picture
            );
        }
        if self.photos_missed > 0 {
            line += &format!(
                ", {} memories refused for a missing model",
                self.photos_missed
            );
        }
        line
    }

    /// Writes the files first: an invalid run of hours is still worth reading.
    fn publish(
        &mut self,
        output: Option<&Path>,
        mono: Option<(&Path, &impl Serialize)>,
        scripts: Result<()>,
    ) -> Result<()> {
        let valid = self.validate(output.is_some()).and(scripts);
        self.invalid = valid.as_ref().err().map(|error| format!("{error:#}"));
        if let Some((path, profile)) = mono {
            write_profile(path, profile)?;
        }
        if let Some(path) = output {
            write_profile(path, self)?;
        }
        valid
    }

    fn validate(&self, profile: bool) -> Result<()> {
        ensure!(self.frames > 0, "no completed live frames");
        if profile {
            ensure!(
                self.elapsed_ticks >= self.target_ticks,
                "saved simulation ended before 50 game hours"
            );
            ensure!(
                self.task_dispatches > 0,
                "no managed tasks ran during the saved profile"
            );
            ensure!(
                self.photos_missed == 0,
                "{} memories refused for a missing model",
                self.photos_missed
            );
            ensure!(
                self.frames_undrawn == 0,
                "{} live frames without a picture after a lost GPU device",
                self.frames_undrawn
            );
        }
        Ok(())
    }
}

fn boot_result(result: ManagedValue) -> Result<()> {
    let ManagedValue::Bytes(result) = result else {
        anyhow::bail!("expected the managed boot result as UTF-8 bytes");
    };
    if !result.is_empty() {
        anyhow::bail!("{}", String::from_utf8_lossy(&result));
    }
    Ok(())
}

fn write_profile(path: &Path, value: &impl Serialize) -> Result<()> {
    let directory = path.parent().context("locate the profile directory")?;
    let mut profile = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut profile, value)?;
    profile
        .persist_noclobber(path)
        .with_context(|| format!("publish {}", path.display()))?;
    Ok(())
}

pub(crate) fn stage(name: &str) -> Result<()> {
    let mut output = io::stdout().lock();
    writeln!(output, "BOOT_STAGE\t{name}")?;
    output.flush().context("flush boot stage")
}

fn configured_path(name: &str) -> Result<PathBuf> {
    std::env::var_os(name)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .with_context(|| format!("set {name}"))
}

#[cfg(test)]
mod live_save;
#[cfg(test)]
mod new_game;

#[cfg(test)]
mod tests {
    use super::*;

    /// The five checks do not run the C# fixtures, so the startup order that
    /// `BootTrace.Tests.cs` relies on is also held here.
    #[test]
    fn startup_publishes_the_random_generator_before_any_script_can_roll() {
        let boot = include_str!("../../../compat/oh-compat/BootTrace.cs");
        let find = |text: &str| boot.find(text).unwrap_or_else(|| panic!("no {text}"));
        let publish = find("PublishRandomGenerator(scriptCore);");
        assert!(find("Construct(scriptCore, \"ScriptCore.Simulator\");") < publish);
        assert!(publish < find("Construct(scriptCore, \"ScriptCore.StreamHost\");"));
        assert!(publish < find("Construct(gameplay, \"Sims3.Gameplay.Gameflow\");"));
        find("Construct(scriptCore, \"ScriptCore.Random\");");
    }

    /// Every service must be constructed before the check, and the check must
    /// name the gaps before the first gameplay constructor caches a null.
    #[test]
    fn startup_names_the_missing_services_before_gameplay_starts() {
        let boot = include_str!("../../../compat/oh-compat/BootTrace.cs");
        let startup = &boot[boot.find("byte[] RunStartup()").unwrap()..];
        let check = startup
            .find("ScriptServices.Report(simInterface")
            .expect("startup checks the published services");
        let gameplay = startup.find("Construct(gameplay, ").unwrap();
        assert!(check < gameplay);
        assert!(!startup[check..gameplay].contains("Construct(scriptCore, "));
        assert!(startup[..check].contains("Construct(scriptCore, "));
    }

    /// Each service must exist before the first gameplay constructor, because
    /// its SimIFace wrapper keeps the null it finds on first access.
    fn assert_constructed_before_gameplay(service: &str) {
        let boot = include_str!("../../../compat/oh-compat/BootTrace.cs");
        let startup = &boot[boot.find("byte[] RunStartup()").unwrap()..];
        let gameplay = startup.find("Construct(gameplay, ").unwrap();
        let constructed = format!("Construct(scriptCore, \"ScriptCore.{service}\");");
        assert!(startup[..gameplay].contains(&constructed), "no {service}");
    }

    #[test]
    fn startup_constructs_the_weather_service() {
        assert_constructed_before_gameplay("WeatherControl");
    }

    #[test]
    fn startup_constructs_the_remaining_host_services() {
        for service in [
            "DataFactory",
            "EATrace",
            "CommandSystem",
            "CTProductModularObject",
            "ProfilerUtils",
        ] {
            assert_constructed_before_gameplay(service);
        }
    }

    #[test]
    fn the_last_line_tells_an_early_end_from_a_closed_window() {
        let mut run = SavedProfileWindow {
            target_ticks: 100,
            elapsed_ticks: 40,
            frames: 9,
            task_dispatches: 5,
            elapsed_wall_ns: 1,
            dialogs_off: false,
            photos_without_picture: 0,
            photos_missed: 0,
            frames_undrawn: 0,
            invalid: None,
            before_workload: None,
            after_workload: None,
        };
        assert_eq!(
            run.summary(false),
            "completed 9 live frames, 5 task dispatches, 40 elapsed game ticks"
        );
        assert_eq!(
            run.summary(true),
            "the game ended the session at tick 40 after 9 live frames and 5 task dispatches"
        );
        assert!(run.validate(false).is_ok(), "an early end is no failure");
        run.frames_undrawn = 3;
        assert!(run
            .summary(false)
            .ends_with(", 3 live frames without a picture after a lost GPU device"));
        run.frames_undrawn = 0;
        run.dialogs_off = true;
        for ended in [false, true] {
            let line = run.summary(ended);
            assert!(line.ends_with(", dialogs were off and declined"), "{line}");
        }
        let written = serde_json::to_value(&run).unwrap();
        assert_eq!(written["dialogs_off"], true);
    }

    #[test]
    fn switched_off_dialogs_are_never_silent() {
        let read = |value| dialogs_off(Some(OsStr::new(value)));
        assert_eq!(dialogs_off(None), (false, None));
        assert_eq!(read(""), (false, None));
        let (off, line) = read("1");
        assert!(off);
        let line = line.expect("a line at the start");
        assert!(line.starts_with("OPENHOOD_LIVE_NO_DIALOGS=1: "), "{line}");
        assert!(line.contains("opportunities and invitations are declined"));
        for value in ["0", "true", " 1"] {
            let (off, line) = read(value);
            assert!(!off, "{value}");
            assert!(line.expect("a named value").contains("is ignored"));
        }
    }

    #[test]
    fn a_missed_memory_invalidates_a_measurement_but_not_its_files() {
        let mut run = SavedProfileWindow {
            target_ticks: 100,
            elapsed_ticks: 100,
            frames: 9,
            task_dispatches: 5,
            elapsed_wall_ns: 1,
            dialogs_off: false,
            photos_without_picture: 0,
            photos_missed: 0,
            frames_undrawn: 0,
            invalid: None,
            before_workload: None,
            after_workload: None,
        };
        run.photos_without_picture = 2;
        for ended in [false, true] {
            assert!(run
                .summary(ended)
                .ends_with(", 2 memories without a picture of hidden or departed Sims"));
        }
        assert!(run.validate(true).is_ok(), "hidden Sims are no fault");
        run.photos_missed = 1;
        assert!(run
            .summary(false)
            .ends_with(", 1 memories refused for a missing model"));
        assert!(run.validate(false).is_ok(), "play goes on");
        let error = run.validate(true).unwrap_err().to_string();
        assert_eq!(error, "1 memories refused for a missing model");

        let directory = tempfile::tempdir().unwrap();
        let read = |name: &str| -> serde_json::Value {
            serde_json::from_slice(&std::fs::read(directory.path().join(name)).unwrap()).unwrap()
        };
        let [window, profile] =
            ["window.json", "mono.json"].map(|name| directory.path().join(name));
        let error = run
            .publish(Some(&window), Some((&profile, &7)), Ok(()))
            .unwrap_err();
        assert_eq!(error.to_string(), "1 memories refused for a missing model");
        assert_eq!(read("window.json")["photos_missed"], 1);
        assert_eq!(read("window.json")["invalid"], error.to_string());
        assert_eq!(read("mono.json"), 7);
        run.photos_missed = 0;
        let [window, profile] =
            ["failed.json", "failed-mono.json"].map(|name| directory.path().join(name));
        let failed = Err(anyhow::anyhow!("a script failed"));
        let error = run
            .publish(Some(&window), Some((&profile, &8)), failed)
            .unwrap_err();
        assert_eq!(error.to_string(), "a script failed");
        assert_eq!(read("failed.json")["invalid"], error.to_string());
        assert_eq!(read("failed-mono.json"), 8);
    }

    #[test]
    fn profile_needs_the_complete_interval_and_live_work() {
        let mut run = SavedProfileWindow {
            target_ticks: 112_500,
            elapsed_ticks: 112_499,
            frames: 1,
            task_dispatches: 1,
            elapsed_wall_ns: 45_000_000,
            dialogs_off: false,
            photos_without_picture: 0,
            photos_missed: 0,
            frames_undrawn: 0,
            invalid: None,
            before_workload: None,
            after_workload: None,
        };
        assert!(run.validate(false).is_ok());
        assert!(run.validate(true).is_err());
        run.elapsed_ticks += 1;
        assert!(run.validate(true).is_ok());
        run.frames_undrawn = 3;
        assert!(run.validate(false).is_ok(), "play goes on");
        assert_eq!(
            run.validate(true).unwrap_err().to_string(),
            "3 live frames without a picture after a lost GPU device"
        );
        run.frames_undrawn = 0;
        run.task_dispatches = 0;
        assert!(run.validate(true).is_err());
        run.frames = 0;
        assert!(run.validate(false).is_err());
    }
}
