//! Native game executable and isolated host for installed game assemblies.

mod app;
mod automation_exit;
mod city;
mod process_memory;
#[allow(unsafe_code)]
mod saved_scene;
mod script_boot;
mod script_boot_report;
mod session_chain;

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, ensure, Context, Result};
use clap::Parser;
use eframe::egui;
use oh_ui::lot_data::household_demo::HouseholdSession;
use oh_vfs::{GameInstall, Vfs};

const MORNING_MINUTE: u64 = 7 * 60 + 30;

#[derive(Parser)]
#[command(
    about = "Run OpenHood or inspect a managed game session",
    after_help = "Without an option and with OPENHOOD_GAME_DIR set, the main menu of the game opens."
)]
struct Args {
    /// Resume a saved household instead of starting a new game.
    #[arg(long, value_name = "FILE", conflicts_with = "tuning_install")]
    load: Option<PathBuf>,
    /// Use numerical start settings from a local installation for new games.
    #[arg(long, value_name = "DIRECTORY")]
    tuning_install: Option<PathBuf>,
    /// Open the authored Cedar Landing neighborhood around the household.
    #[arg(long)]
    city: bool,
    /// Store Cedar Landing lot edits in this directory.
    #[arg(long, requires = "city", value_name = "DIRECTORY")]
    city_edits: Option<PathBuf>,
    /// Enable local Tracy capture of CPU scene submission.
    #[arg(long, conflicts_with_all = ["script_boot_trace", "script_boot_child"])]
    render_profile: bool,
    /// Start the isolated managed host and record its boot report.
    #[arg(long, conflicts_with_all = ["load", "tuning_install", "city", "script_boot_child"])]
    script_boot_trace: bool,
    /// Prebuild selected thumbnail categories and products in the isolated host.
    #[arg(long = "generateThumbnails", alias = "generate-thumbnails", requires = "script_boot_trace",
        num_args = 0..=1, default_missing_value = "base", value_name = "CATEGORIES.PRODUCTS")]
    generate_thumbnails: Option<String>,
    /// Write the boot trace and report to a new directory.
    #[arg(long, requires = "script_boot_trace", value_name = "DIRECTORY")]
    script_boot_output: Option<PathBuf>,
    /// Maximum run time in seconds (30 for ordinary startup, 3600 for live, saved or thumbnail runs).
    #[arg(long, requires = "script_boot_trace", value_parser = clap::value_parser!(u64).range(1..=(i32::MAX as u64 / 1000)))]
    script_boot_seconds: Option<u64>,
    /// Pass an installed world name to the original startup sequence.
    #[arg(
        long,
        requires = "script_boot_trace",
        group = "live_source",
        value_name = "WORLD"
    )]
    script_boot_world: Option<PathBuf>,
    /// Open a local .sims3 slot at the managed save-loading boundary.
    #[arg(
        long,
        requires = "script_boot_trace",
        conflicts_with = "script_boot_world",
        group = "live_source",
        value_name = "DIRECTORY"
    )]
    script_boot_save: Option<PathBuf>,
    /// Fix the original script host's SimulatorRandomSeed for repeatable runs.
    #[arg(long, requires = "script_boot_trace", value_parser = clap::value_parser!(u32).range(1..=4_294_967_294))]
    script_boot_seed: Option<u32>,
    /// Wait up to 10 seconds for Tracy before the selected profiling window.
    #[arg(long, requires = "script_boot_trace")]
    script_boot_profile: bool,
    /// Write managed method, allocation and garbage collection statistics.
    #[arg(long, requires = "script_boot_trace")]
    script_boot_mono_profile: bool,
    /// Profile 50 game hours after the selected save reaches live simulation.
    #[arg(
        long,
        requires = "script_boot_save",
        conflicts_with = "script_boot_world"
    )]
    script_boot_saved_profile: bool,
    /// Show the household of the selected save, or the town of a new game, in a live window.
    #[arg(long, requires = "live_source")]
    script_boot_live: bool,
    /// Run local tracy-capture and tracy-csvexport for the entire saved profile.
    #[arg(long, requires = "script_boot_saved_profile", value_name = "DIRECTORY")]
    script_boot_tracy_tools: Option<PathBuf>,
    #[arg(long, hide = true)]
    script_boot_child: bool,
}

impl Args {
    fn boot_timeout(&self) -> Duration {
        let default = if self.script_boot_saved_profile
            || self.script_boot_live
            || self.generate_thumbnails.is_some()
        {
            3600
        } else {
            30
        };
        Duration::from_secs(self.script_boot_seconds.unwrap_or(default))
    }
}

fn thumbnail_switch(value: std::ffi::OsString) -> std::ffi::OsString {
    let Some(text) = value.to_str() else {
        return value;
    };
    let Some(option) = text.strip_prefix(['-', '/']) else {
        return value;
    };
    let (name, selection) = option.split_once([':', '=']).unwrap_or((option, "base"));
    if name.eq_ignore_ascii_case("generateThumbnails") {
        let selection = if selection.is_empty() {
            "base"
        } else {
            selection
        };
        return format!("--generateThumbnails={selection}").into();
    }
    value
}

fn main() -> Result<()> {
    let result = run();
    if let Some(code) = result
        .as_ref()
        .err()
        .and_then(|e| e.downcast_ref::<automation_exit::Code>())
    {
        // The session and supervisor have both unwound. ExitCode::from(u8)
        // cannot represent the signed 32-bit code of the Windows host.
        std::process::exit(code.0);
    }
    result
}

fn run() -> Result<()> {
    let arguments = std::env::args_os().count().saturating_sub(1);
    if session_chain::is_wanted(arguments, std::env::var_os("OPENHOOD_GAME_DIR")) {
        return session_chain::run();
    }
    let args = Args::parse_from(std::env::args_os().map(thumbnail_switch));
    if args.script_boot_trace {
        if let Some(world) = args.script_boot_world.as_deref() {
            oh_scriptcore::validate_world_selection(world)?;
            ensure!(
                world.file_name() == Some(world.as_os_str()),
                "pass an installed world name"
            );
        }
        return script_boot_report::run(
            args.script_boot_output.as_deref(),
            args.boot_timeout(),
            args.script_boot_world.as_deref(),
            args.script_boot_save.as_deref(),
            script_boot_report::Capture {
                tracy: args.script_boot_profile || args.script_boot_tracy_tools.is_some(),
                tracy_tools: args.script_boot_tracy_tools,
                mono: args.script_boot_mono_profile,
                saved: args.script_boot_saved_profile,
                live: args.script_boot_live,
                seed: args.script_boot_seed,
                generate_thumbnails: args.generate_thumbnails,
            },
        );
    }
    if args.script_boot_child {
        return script_boot::run();
    }
    #[cfg(not(feature = "render-tracy"))]
    ensure!(
        !args.render_profile,
        "rebuild openhood with --features render-tracy"
    );
    let tuning = args
        .tuning_install
        .as_deref()
        .map(|path| {
            let installation =
                GameInstall::discover(path).context("cannot open the tuning installation")?;
            Vfs::new(installation.sources().to_vec())
        })
        .transpose()?;
    let session = if let Some(path) = &args.load {
        HouseholdSession::load(path).with_context(|| format!("cannot load {}", path.display()))?
    } else {
        HouseholdSession::new_at(tuning.as_ref(), MORNING_MINUTE)?
    };
    let slot = args.load.unwrap_or_else(|| PathBuf::from("courtyard.ohs"));
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280., 790.])
            .with_min_inner_size([1000., 670.]),
        ..Default::default()
    };
    let title = if args.city {
        "OpenHood · Cedar Landing"
    } else {
        "OpenHood · Courtyard Studio"
    };
    #[cfg(feature = "render-tracy")]
    if args.render_profile {
        oh_render::profiling::start();
    }
    eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            if args.city {
                let edits = args
                    .city_edits
                    .unwrap_or_else(|| PathBuf::from("cedar-edits"));
                Ok(Box::new(city::CityApp::new(cc, session, &edits)?))
            } else {
                Ok(Box::new(app::GameApp::new(cc, session, tuning, slot)?))
            }
        }),
    )
    .map_err(|error| anyhow!("cannot open the game window: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_mode_accepts_an_original_switch_and_an_explicit_timeout() {
        let mut args = vec![
            "openhood",
            "--script-boot-trace",
            "-generateThumbnails:CAS.EP05",
        ];
        let parse = |args: &[&str]| {
            Args::try_parse_from(args.iter().map(|arg| thumbnail_switch((*arg).into()))).unwrap()
        };
        let selected = parse(&args);
        assert_eq!(selected.generate_thumbnails.as_deref(), Some("CAS.EP05"));
        assert_eq!(selected.boot_timeout().as_secs(), 3600);
        args[2] = "--generateThumbnails";
        args.extend(["--script-boot-seconds", "900"]);
        let base = parse(&args);
        assert_eq!(base.generate_thumbnails.as_deref(), Some("base"));
        assert_eq!(base.boot_timeout().as_secs(), 900);
    }

    #[test]
    fn saved_profile_allows_time_for_fifty_game_hours() {
        let mut args = vec!["openhood", "--script-boot-trace"];
        let parse = |args: &[&str]| Args::try_parse_from(args).unwrap().boot_timeout().as_secs();
        assert_eq!(parse(&args), 30);
        args.extend([
            "--script-boot-save",
            "Aurora.sims3",
            "--script-boot-saved-profile",
        ]);
        assert_eq!(parse(&args), 3600);
        args.extend(["--script-boot-seconds", "7200"]);
        assert_eq!(parse(&args), 7200);
    }

    #[test]
    fn live_window_shows_a_new_game_but_cannot_measure_it() {
        let mut args = vec!["openhood", "--script-boot-trace", "--script-boot-live"];
        args.extend(["--script-boot-world", "Town.world"]);
        let live = Args::try_parse_from(&args).unwrap();
        assert!(live.script_boot_live && live.script_boot_save.is_none());
        assert_eq!(live.boot_timeout().as_secs(), 3600);
        for refused in [
            &["--script-boot-saved-profile"][..],
            &["--script-boot-save", "Aurora.sims3"],
        ] {
            let args = args.iter().chain(refused);
            assert!(Args::try_parse_from(args).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn live_window_requires_a_saved_session_and_can_present_the_profile() {
        let mut args = vec!["openhood", "--script-boot-trace", "--script-boot-live"];
        assert!(Args::try_parse_from(&args).is_err());
        args.extend(["--script-boot-save", "Aurora.sims3"]);
        let live = Args::try_parse_from(&args).unwrap();
        assert!(live.script_boot_live && !live.script_boot_saved_profile);
        assert_eq!(live.boot_timeout().as_secs(), 3600);
        args.extend([
            "--script-boot-saved-profile",
            "--script-boot-seconds",
            "7200",
        ]);
        let profile = Args::try_parse_from(&args).unwrap();
        assert!(profile.script_boot_live && profile.script_boot_saved_profile);
        assert_eq!(profile.boot_timeout().as_secs(), 7200);
    }
}
