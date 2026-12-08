//! Native game executable for the authored Courtyard household.

mod app;
mod city;

use std::path::PathBuf;

use anyhow::{anyhow, Context, Result};
use clap::Parser;
use eframe::egui;
use oh_ui::lot_data::household_demo::HouseholdSession;
use oh_vfs::{GameInstall, Vfs};

const MORNING_MINUTE: u64 = 7 * 60 + 30;

#[derive(Parser)]
#[command(about = "Play the Courtyard Studio household")]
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
}

fn main() -> Result<()> {
    let args = Args::parse();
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
