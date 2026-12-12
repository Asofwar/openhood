//! Renders an installed lot off-screen at fixed lot-local camera poses and, where an
//! original-client capture of the same pose exists, compares the two frames.
//!
//! With a save (`--save` or the views file's `save`), the lot is read from the save's
//! neighborhood file instead of the installed world, so it matches captures taken in
//! that save. The save is only read.
//!
//! Output folder per run: `<view>/openhood.png`, and with a capture also
//! `original.png`, `side-by-side.png`, `heatmap.png`; plus `report.json` and
//! `summary.md` for the whole run.

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use clap::Parser;
use oh_render::preview::{
    wgpu, CascadeSettings, PreviewRenderer, RenderTarget, SceneLight, SceneRenderer,
};
use oh_tools::{
    frame_compare::{self, Building, Metrics, ViewSet},
    lot_data::{
        structures::{BuildingView, RoofVisibility},
        viewer::{open_lot, LotFrameOptions},
    },
};
use serde_json::json;

const MIB: usize = 1024 * 1024;

#[derive(Parser)]
#[command(about = "Render lot views off-screen and compare them with original-client captures")]
struct Args {
    /// Views JSON: lot key, resolution and lot-local camera poses.
    #[arg(long)]
    views: PathBuf,
    /// Folder with original-client captures named in the views file.
    #[arg(long)]
    originals: Option<PathBuf>,
    /// Run folder to create, for example compare/runs/20261211-120000.
    #[arg(long)]
    out: PathBuf,
    /// Save to read the lot from: a `.sims3` folder or its `.nhd`. Overrides the
    /// views file's `save`.
    #[arg(long)]
    save: Option<PathBuf>,
    /// Lot GPU budget in MiB.
    #[arg(long, default_value_t = 256)]
    budget_mib: usize,
    /// Seconds to wait for each view's resources.
    #[arg(long, default_value_t = 120)]
    timeout: u64,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let mut set = ViewSet::read(&args.views)?;
    if args.save.is_some() {
        set.save.clone_from(&args.save);
    }
    let (preset, sources) = lot_source(&set)?;
    println!("lot source: {preset}");
    std::fs::create_dir_all(&args.out)?;

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let preview = PreviewRenderer::new(&device, &queue);
    let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
    let target = RenderTarget::new(&device, set.resolution);
    let mut lot = open_lot(
        &preset,
        &sources,
        0,
        args.budget_mib * MIB,
        (&device, &queue),
        &preview,
    )?;
    let noon = lot.configure_clear_noon_lighting()?;

    let mut entries = Vec::new();
    for view in &set.views {
        let mut camera = lot.start;
        camera.aim_at(view.eye.into(), view.target.into());
        let camera = camera.view(target.size)?;
        let (building, roofs) = match view.building {
            Building::Roof => (BuildingView::Exterior, RoofVisibility::Always),
            Building::WallsUp => (BuildingView::Exterior, RoofVisibility::Hidden),
            Building::Cutaway => (BuildingView::Cutaway(0), RoofVisibility::Hidden),
            Building::WallsDown => (BuildingView::WallsDown(0), RoofVisibility::Hidden),
        };
        let options = LotFrameOptions {
            view: building,
            roofs,
            light: SceneLight {
                toward_light: noon,
                ..SceneLight::default()
            },
        };
        let deadline = Instant::now() + Duration::from_secs(args.timeout);
        let issues = loop {
            let (status, _) = lot.draw(
                (&device, &queue),
                &preview,
                &renderer,
                &target,
                &camera,
                &options,
            )?;
            // Every building view is lit by the captured diffuse probe; the installed
            // fallback probe only bridges the frames before the first capture.
            let probe_ready =
                building == BuildingView::SavedExterior || lot.has_captured_exterior_diffuse();
            let loaded = status.pending_resources == 0 && status.loading == 0;
            let lightmaps_ready = lot.interior_lightmaps_ready();
            if loaded && probe_ready && lightmaps_ready {
                break status.issues;
            }
            let expired = Instant::now() >= deadline;
            if loaded && expired {
                let mut issues = status.issues;
                if !probe_ready {
                    issues.push("Exterior diffuse probe was not captured in time".to_owned());
                }
                if !lightmaps_ready {
                    issues.push("Room light maps were not ready in time".to_owned());
                }
                break issues;
            }
            ensure!(!expired, "view {} did not finish loading", view.name);
            std::thread::sleep(Duration::from_millis(5));
        };
        let render = read_rgb(&device, &queue, target.color.texture(), set.resolution)?;
        let folder = args.out.join(&view.name);
        std::fs::create_dir_all(&folder)?;
        render.save(folder.join("openhood.png"))?;

        let original = match (&args.originals, &view.original) {
            (Some(dir), Some(name)) if dir.join(name).is_file() => Some(dir.join(name)),
            _ => None,
        };
        let metrics = match &original {
            Some(path) => {
                let capture = image::open(path)
                    .with_context(|| format!("open {}", path.display()))?
                    .into_rgb8();
                let capture = frame_compare::fit(capture, set.resolution);
                capture.save(folder.join("original.png"))?;
                frame_compare::side_by_side(&capture, &render)
                    .save(folder.join("side-by-side.png"))?;
                frame_compare::heatmap(&capture, &render).save(folder.join("heatmap.png"))?;
                Some(frame_compare::compare(&capture, &render)?)
            }
            None => None,
        };
        println!(
            "{}: {}",
            view.name,
            metrics
                .as_ref()
                .map_or("rendered, no capture".to_owned(), |m| {
                    format!("ssim {:.3} mad {:.1}", m.ssim, m.mean_abs_diff)
                })
        );
        entries.push((view, original, metrics, issues));
    }

    let report = json!({
        "views_file": args.views,
        "lot": set.lot,
        "save": set.save,
        "source": preset,
        "resolution": set.resolution,
        "horizontal_fov_degrees": 45,
        "views": entries.iter().map(|(view, original, metrics, issues)| json!({
            "view": view,
            "original": original,
            "metrics": metrics,
            "issues": issues,
        })).collect::<Vec<_>>(),
    });
    std::fs::write(
        args.out.join("report.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    std::fs::write(
        args.out.join("summary.md"),
        summary(&set, &entries, &args.out),
    )?;
    Ok(())
}

type Entry<'a> = (
    &'a frame_compare::View,
    Option<PathBuf>,
    Option<Metrics>,
    Vec<String>,
);

fn summary(set: &ViewSet, entries: &[Entry<'_>], out: &Path) -> String {
    let mut text = format!(
        "# Lot comparison\n\nLot `{}` from {}, {}x{}, 45° horizontal field of view.\n\n\
         | View | SSIM | Mean abs diff | Histogram R/G/B | Mean RGB original → OpenHood |\n\
         |---|---|---|---|---|\n",
        set.lot,
        set.save
            .as_deref()
            .map_or("the installed world".to_owned(), |save| format!(
                "save `{}`",
                save.display()
            )),
        set.resolution[0],
        set.resolution[1]
    );
    for (view, _, metrics, _) in entries {
        let _ = match metrics {
            Some(m) => writeln!(
                text,
                "| {} | {:.3} | {:.1} | {:.2}/{:.2}/{:.2} | {:.0},{:.0},{:.0} → {:.0},{:.0},{:.0} |",
                view.name,
                m.ssim,
                m.mean_abs_diff,
                m.histogram_intersection[0],
                m.histogram_intersection[1],
                m.histogram_intersection[2],
                m.mean_rgb[0][0],
                m.mean_rgb[0][1],
                m.mean_rgb[0][2],
                m.mean_rgb[1][0],
                m.mean_rgb[1][1],
                m.mean_rgb[1][2],
            ),
            None => writeln!(text, "| {} | – | – | – | no capture |", view.name),
        };
    }
    let _ = writeln!(
        text,
        "\nImages per view are in `{}`: original.png, openhood.png, side-by-side.png, heatmap.png.",
        out.display()
    );
    text
}

/// Resolves `<world file name>#<lot key>` under `OPENHOOD_GAME_DIR` to a viewer lot
/// preset and its extra sources. A saved lot reads the save's neighborhood file and
/// takes the installed world as its base world for terrain and ground context.
fn lot_source(set: &ViewSet) -> Result<(String, Vec<PathBuf>)> {
    let (world_name, key) = set
        .lot
        .split_once('#')
        .context("lot must be <world file name>#<lot key>")?;
    let root = std::env::var_os("OPENHOOD_GAME_DIR")
        .filter(|root| !root.is_empty())
        .context("set OPENHOOD_GAME_DIR to the local game installation")?;
    let world = PathBuf::from(root)
        .join("GameData/Shared/NonPackaged/Worlds")
        .join(world_name);
    let (lot_file, sources) = match &set.save {
        Some(save) => {
            ensure!(world.is_file(), "missing base world {}", world.display());
            (
                frame_compare::save_neighborhood(save, world_name)?,
                vec![world],
            )
        }
        None => (world, Vec::new()),
    };
    let lot_file = lot_file.to_str().context("lot path must be valid UTF-8")?;
    Ok((format!("world:{lot_file}#{key}"), sources))
}

fn read_rgb(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    [width, height]: [u32; 2],
) -> Result<image::RgbImage> {
    let row_bytes = width * 4;
    let pitch =
        row_bytes.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Lot comparison readback"),
        size: u64::from(pitch) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(pitch),
                rows_per_image: None,
                offset: 0,
            },
        },
        texture.size(),
    );
    queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    receive.recv_timeout(Duration::from_secs(10))??;
    let mapped = buffer.slice(..).get_mapped_range()?;
    let rgb = mapped
        .chunks_exact(pitch as usize)
        .flat_map(|row| {
            row[..row_bytes as usize]
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|texel| [texel[0], texel[1], texel[2]])
        })
        .collect();
    image::RgbImage::from_raw(width, height, rgb).context("readback size")
}
