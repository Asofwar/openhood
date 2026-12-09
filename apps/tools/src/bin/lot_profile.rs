use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use clap::{Parser, ValueEnum};
use glam::Vec3;
use oh_render::preview::{
    wgpu, CascadeSettings, PendingSceneTiming, PreviewRenderer, RenderTarget, SceneLight,
    SceneRenderer,
};
use oh_ui::lot_data::{
    demo,
    structures::{BuildingView, RoofVisibility},
    viewer::{open_lot, LotCamera, LotFrameOptions, LotFrameStatus, OpenLot},
};
use serde_json::{json, Value};

const MONOTONE_KEY: &str = "D063545B:00000000:6C11001BA64BDAF0";
const WORLD_NAME: &str = "Sunset Valley.world";
const MIB: usize = 1024 * 1024;
const CAMERAS: usize = 5;

#[derive(Clone, Copy, ValueEnum)]
enum Backend {
    Vulkan,
    Dx12,
    Metal,
}

impl Backend {
    fn flags(self) -> wgpu::Backends {
        match self {
            Self::Vulkan => wgpu::Backends::VULKAN,
            Self::Dx12 => wgpu::Backends::DX12,
            Self::Metal => wgpu::Backends::METAL,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Mode {
    Baseline,
    NoShadows,
    IndividualDraws,
}

impl Mode {
    fn options(
        self,
        view: BuildingView,
        toward_light: [f32; 3],
        timestamps: bool,
    ) -> LotFrameOptions {
        LotFrameOptions {
            view,
            roofs: RoofVisibility::ExteriorOnly,
            light: SceneLight {
                toward_light,
                shadows: !matches!(self, Self::NoShadows),
                timestamps,
            },
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum Scenario {
    Monotone,
    Courtyard,
}

impl Scenario {
    fn preset(self) -> Result<String> {
        match self {
            Self::Monotone => {
                let root = std::env::var_os("OPENHOOD_GAME_DIR")
                    .filter(|root| !root.is_empty())
                    .context("set OPENHOOD_GAME_DIR to the local The Sims 3 installation")?;
                let world = PathBuf::from(root)
                    .join("GameData/Shared/NonPackaged/Worlds")
                    .join(WORLD_NAME);
                let world = world
                    .to_str()
                    .context("world package path must be valid UTF-8")?;
                Ok(format!("world:{world}#{MONOTONE_KEY}"))
            }
            Self::Courtyard => Ok(demo::PRESET.to_owned()),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Monotone => "monotone-v1",
            Self::Courtyard => "courtyard-v1",
        }
    }

    fn budget(self) -> usize {
        match self {
            Self::Monotone => 256 * MIB,
            Self::Courtyard => 64 * MIB,
        }
    }

    fn installed(self) -> bool {
        matches!(self, Self::Monotone)
    }
}

#[derive(Parser)]
#[command(
    about = "Measure the installed Monotone lot or the synthetic Courtyard Studio off-screen"
)]
struct Args {
    #[arg(long, value_enum, default_value = "monotone")]
    scenario: Scenario,
    #[arg(long, value_enum, default_value = "vulkan")]
    backend: Backend,
    /// Match a hardware adapter by a case-insensitive substring.
    #[arg(long)]
    adapter: Option<String>,
    /// Report adapters for the chosen backend and exit.
    #[arg(long)]
    list_adapters: bool,
    /// Off-screen viewport as WIDTHxHEIGHT in pixels.
    #[arg(long, default_value = "1920x1080", value_parser = resolution)]
    resolution: [u32; 2],
    /// Route samples per measured run.
    #[arg(long, default_value_t = 600, value_parser = clap::value_parser!(u32).range(1..))]
    frames: u32,
    /// Completed draws per sample at the same camera and cutaway level.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
    renders_per_sample: u32,
    /// Route samples per warm-up lap.
    #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u32).range(1..))]
    warmup: u32,
    /// Minimum warm-up time per run, rounded up to complete laps.
    #[arg(long, default_value_t = 1500)]
    warmup_ms: u64,
    /// Repeat count per mode.
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..))]
    runs: u32,
    /// Single-draw GPU samples from a separate pass over the same route.
    #[arg(long, default_value_t = 60)]
    gpu_samples: u32,
    /// Measure a selected mode. Repeat to select multiple modes.
    #[arg(long, value_enum)]
    mode: Vec<Mode>,
    /// Wait up to this many seconds for a local Tracy capture client.
    #[arg(long, default_value_t = 0)]
    capture_wait: u64,
    /// Write the JSON report here instead of standard output.
    #[arg(long)]
    output: Option<PathBuf>,
}

fn resolution(value: &str) -> Result<[u32; 2]> {
    let (width, height) = value.split_once('x').context("expected WIDTHxHEIGHT")?;
    let [width, height] = [width.parse::<u32>()?, height.parse::<u32>()?];
    ensure!(
        width > 0 && height > 0,
        "viewport dimensions must be positive"
    );
    Ok([width, height])
}

fn main() -> Result<()> {
    let args = Args::parse();
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = args.backend.flags();
    let instance = wgpu::Instance::new(descriptor);
    let adapters = pollster::block_on(instance.enumerate_adapters(args.backend.flags()));
    let detected: Vec<_> = adapters
        .iter()
        .map(|adapter| adapter_json(&adapter.get_info()))
        .collect();
    if args.list_adapters {
        return write_report(args.output.as_deref(), &json!({ "adapters": detected }));
    }
    let adapter = adapters
        .into_iter()
        .find(|adapter| {
            let info = adapter.get_info();
            info.device_type != wgpu::DeviceType::Cpu
                && args.adapter.as_ref().is_none_or(|filter| {
                    info.name
                        .to_ascii_lowercase()
                        .contains(&filter.to_ascii_lowercase())
                })
        })
        .with_context(|| {
            format!(
                "no matching hardware adapter; enumerated {}",
                json!(detected)
            )
        })?;
    let features = adapter.features()
        & (wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::TIMESTAMP_QUERY);
    ensure!(
        args.gpu_samples == 0 || features.contains(wgpu::Features::TIMESTAMP_QUERY),
        "adapter lacks timestamp queries; use --gpu-samples 0 for CPU and throughput only"
    );
    let preset = args.scenario.preset()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: features,
        ..Default::default()
    }))?;
    let limit = device.limits().max_texture_dimension_2d;
    ensure!(
        args.resolution.iter().all(|&dimension| dimension <= limit),
        "viewport exceeds the device's {limit}-pixel texture dimension limit"
    );
    #[cfg(feature = "profiling")]
    let _tracy = tracy_client::Client::start();
    wait_for_capture(args.capture_wait)?;
    let preview = PreviewRenderer::new(&device, &queue);
    let settings = CascadeSettings::default();
    let renderer = SceneRenderer::new(&device, &preview, settings)?;
    let target = RenderTarget::new(&device, args.resolution);
    let gpu = BenchmarkGpu {
        device: &device,
        queue: &queue,
        preview: &preview,
        renderer: &renderer,
        target: &target,
    };
    let modes = if args.mode.is_empty() {
        &[Mode::Baseline, Mode::NoShadows, Mode::IndividualDraws][..]
    } else {
        &args.mode
    };
    let mut reports = Vec::new();
    for run in 0..args.runs {
        // Rotate thermal and clock ordering across repetitions.
        for index in 0..modes.len() {
            let mode = modes[(index + run as usize) % modes.len()];
            eprintln!("run {} of {}, {mode:?}", run + 1, args.runs);
            reports.push(measure(&args, &preset, &gpu, mode, run + 1)?);
        }
    }
    write_report(
        args.output.as_deref(),
        &json!({
            "schema_version": 1,
            "adapter": adapter_json(&adapter.get_info()),
            "build": if cfg!(debug_assertions) { "debug" } else { "release" },
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "tracy": cfg!(feature = "profiling"),
            "settings": {
                "route": args.scenario.name(),
                "world": args.scenario.installed().then_some(WORLD_NAME),
                "lot_key": args.scenario.installed().then_some(MONOTONE_KEY),
                "clear_noon": args.scenario.installed(),
                "resolution": args.resolution,
                "warmup_samples_per_lap": args.warmup,
                "warmup_min_ms": args.warmup_ms,
                "samples_per_run": args.frames,
                "renders_per_sample": args.renders_per_sample,
                "gpu_single_draw_samples": args.gpu_samples,
                "runs_per_mode": args.runs,
                "shadow_cascade_resolution": settings.resolution,
                "shadow_distance_m": settings.max_distance,
                "shadow_split_weight": settings.split_weight,
                "shadow_caster_margin_m": settings.caster_margin,
                "lot_budget_bytes": args.scenario.budget(),
            },
            "runs": reports,
        }),
    )
}

struct BenchmarkGpu<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    preview: &'a PreviewRenderer,
    renderer: &'a SceneRenderer,
    target: &'a RenderTarget,
}

impl BenchmarkGpu<'_> {
    fn draw(
        &self,
        lot: &mut OpenLot,
        camera: LotCamera,
        options: &LotFrameOptions,
    ) -> Result<(LotFrameStatus, Option<PendingSceneTiming>)> {
        let view = camera.view(self.target.size)?;
        lot.draw(
            (self.device, self.queue),
            self.preview,
            self.renderer,
            self.target,
            &view,
            options,
        )
    }

    fn idle(&self) -> Result<()> {
        self.device.poll(wgpu::PollType::wait_indefinitely())?;
        Ok(())
    }
}

#[derive(Default)]
struct Counters {
    object_draw_calls: Vec<f64>,
    drawn_objects: Vec<f64>,
    world_terrain_draws: Vec<f64>,
    neighborhood_lod_draws: Vec<f64>,
    ready_issues: BTreeSet<String>,
    cpu_cache_peak_bytes: usize,
    object_gpu_peak_bytes: u64,
    resource_loads: u64,
    draws_with_pending_resources: u64,
    draws_over_budget: u64,
}

impl Counters {
    fn record(&mut self, status: LotFrameStatus) {
        self.object_draw_calls.push(status.object_draw_calls as f64);
        self.drawn_objects.push(status.drawn as f64);
        self.world_terrain_draws
            .push(status.world_terrain_mesh_draws as f64);
        self.neighborhood_lod_draws
            .push(status.neighborhood_lod_draws as f64);
        self.cpu_cache_peak_bytes = self.cpu_cache_peak_bytes.max(status.cpu_cache_bytes);
        self.object_gpu_peak_bytes = self.object_gpu_peak_bytes.max(status.object_gpu_bytes);
        self.resource_loads = status.resource_loads;
        self.draws_with_pending_resources +=
            u64::from(status.loading > 0 || status.pending_resources > 0);
        self.draws_over_budget += u64::from(status.over_budget > 0);
        self.ready_issues.extend(status.issues);
    }
}

fn measure(
    args: &Args,
    preset: &str,
    gpu: &BenchmarkGpu<'_>,
    mode: Mode,
    run: u32,
) -> Result<Value> {
    let open = Instant::now();
    let (mut lot, toward_light) = {
        #[cfg(feature = "profiling")]
        let _zone = tracy_client::span!("Open lot");
        let mut lot = open_lot(
            preset,
            &[],
            0,
            args.scenario.budget(),
            (gpu.device, gpu.queue),
            gpu.preview,
        )?;
        lot.set_individual_object_draws(matches!(mode, Mode::IndividualDraws));
        let toward_light = if args.scenario.installed() {
            lot.configure_clear_noon_lighting()?
        } else {
            SceneLight::default().toward_light
        };
        (lot, toward_light)
    };
    let ground = lot.levels.first().context("lot has no ground level")?.id;
    let upper = lot.levels.get(1).map_or(ground, |level| level.id);
    let route = Route {
        scenario: args.scenario,
        start: lot.start,
        toward_light,
        cutaway_levels: [ground, upper],
    };
    let open_ms = milliseconds(open.elapsed());
    let world_terrain_chunks = lot.world_terrain_mesh_chunks();
    let neighborhood_lods = lot.neighborhood_lod_count();
    let sea_resident = lot.has_sea_surface();
    if args.scenario.installed() {
        ensure!(
            world_terrain_chunks == 64 && neighborhood_lods == 91 && sea_resident,
            "Monotone world context incomplete ({world_terrain_chunks}/64 terrain chunks, \
             {neighborhood_lods}/91 neighboring lots, sea resident: {sea_resident})"
        );
    }
    let assets = Instant::now();
    let outside = mode.options(BuildingView::Exterior, toward_light, false);
    let ready = loop {
        let (status, _) = gpu.draw(&mut lot, route.start, &outside)?;
        gpu.idle()?;
        if status.loading == 0
            && status.pending_resources == 0
            && (!args.scenario.installed() || status.used_exterior_probe)
        {
            break status;
        }
        ensure!(
            assets.elapsed() < Duration::from_secs(60),
            "lot assets did not settle: {:?}",
            status.issues
        );
    };
    let expected_placed = if args.scenario.installed() { 58 } else { 16 };
    ensure!(
        ready.placed == expected_placed
            && ready.drawn >= expected_placed - 1
            && ready.over_budget == 0,
        "lot assets incomplete ({}/{} drawn, {} over budget): {:?}",
        ready.drawn,
        ready.placed,
        ready.over_budget,
        ready.issues
    );
    let asset_ms = milliseconds(assets.elapsed());
    let warm = Instant::now();
    let mut warmup_laps = 0;
    loop {
        for frame in 0..args.warmup {
            let (camera, options) = route.frame(frame, args.warmup, mode, false);
            for _ in 0..args.renders_per_sample {
                gpu.draw(&mut lot, camera, &options)?;
                gpu.idle()?;
            }
        }
        warmup_laps += 1;
        if warm.elapsed() >= Duration::from_millis(args.warmup_ms) {
            break;
        }
    }
    let warmup_ms = milliseconds(warm.elapsed());
    let mut sample_ms = Vec::with_capacity(args.frames as usize);
    let mut cpu_submit_ms = Vec::new();
    let mut counters = Counters::default();
    for frame in 0..args.frames {
        #[cfg(feature = "profiling")]
        let _zone = tracy_client::span!("Measured lot sample");
        let (camera, options) = route.frame(frame, args.frames, mode, false);
        let mut elapsed = Duration::ZERO;
        for _ in 0..args.renders_per_sample {
            let start = Instant::now();
            let (status, _) = gpu.draw(&mut lot, camera, &options)?;
            let cpu = milliseconds(start.elapsed());
            {
                #[cfg(feature = "profiling")]
                let _zone = tracy_client::span!("Wait for lot GPU");
                gpu.idle()?;
            }
            elapsed += start.elapsed();
            cpu_submit_ms.push(cpu);
            #[cfg(feature = "profiling")]
            {
                tracy_client::plot!("CPU submit ms", cpu);
                tracy_client::plot!("Asset CPU cache bytes", status.cpu_cache_bytes as f64);
                tracy_client::plot!("Object GPU bytes", status.object_gpu_bytes as f64);
                tracy_client::plot!("Asset resource loads", status.resource_loads as f64);
            }
            counters.record(status);
        }
        sample_ms.push(milliseconds(elapsed));
        #[cfg(feature = "profiling")]
        {
            tracy_client::plot!("Completed sample ms", milliseconds(elapsed));
            tracy_client::frame_mark();
        }
    }
    let passes = measure_gpu(gpu, &mut lot, route, mode, args.gpu_samples)?;
    let mean_sample_hz = 1000. * f64::from(args.frames) / sample_ms.iter().sum::<f64>();
    Ok(json!({
        "mode": format!("{mode:?}"),
        "run": run,
        "mean_samples_per_second": mean_sample_hz,
        "completed_sample_ms": summary(&sample_ms),
        "cpu_submit_ms_per_draw": summary(&cpu_submit_ms),
        "gpu_passes": passes,
        "warmup_ms": warmup_ms, "warmup_laps": warmup_laps,
        "open_ms": open_ms, "background_assets_ready_ms": asset_ms,
        "initial_scene": {
            "placed": ready.placed, "drawn": ready.drawn, "issues": ready.issues,
            "cutaway_levels": route.cutaway_levels,
            "world_terrain_chunks": world_terrain_chunks,
            "neighborhood_lods": neighborhood_lods,
            "sea_resident": sea_resident,
        },
        "drawn_objects": summary(&counters.drawn_objects),
        "object_draw_calls": summary(&counters.object_draw_calls),
        "world_terrain_draws": summary(&counters.world_terrain_draws),
        "neighborhood_lod_draws": summary(&counters.neighborhood_lod_draws),
        "cpu_cache_peak_bytes": counters.cpu_cache_peak_bytes,
        "object_gpu_peak_bytes": counters.object_gpu_peak_bytes,
        "resource_loads_total": counters.resource_loads,
        "draws_with_pending_resources": counters.draws_with_pending_resources,
        "draws_over_budget": counters.draws_over_budget,
        "measured_issues": counters.ready_issues,
    }))
}

fn measure_gpu(
    gpu: &BenchmarkGpu<'_>,
    lot: &mut OpenLot,
    route: Route,
    mode: Mode,
    samples: u32,
) -> Result<Value> {
    if samples == 0 {
        return Ok(Value::Null);
    }
    let mut color = Vec::new();
    let mut terrain = Vec::new();
    let mut cascades: [Vec<f64>; 3] = Default::default();
    for frame in 0..samples {
        #[cfg(feature = "profiling")]
        let _zone = tracy_client::span!("Lot GPU timestamp sample");
        let (camera, options) = route.frame(frame, samples, mode, true);
        let (status, timing) = gpu.draw(lot, camera, &options)?;
        let times = timing
            .context("GPU timing was not collected")?
            .read(gpu.device)?;
        let color_ms = times.color_pass_ns / 1_000_000.;
        color.push(color_ms);
        #[cfg(feature = "profiling")]
        tracy_client::plot!("Lot GPU color pass ms", color_ms);
        let mut shadows = times.shadow_passes_ns;
        if status.used_world_terrain_shadow {
            let terrain_ms = shadows
                .pop()
                .context("missing world terrain shadow timestamp")?
                / 1_000_000.;
            terrain.push(terrain_ms);
            #[cfg(feature = "profiling")]
            tracy_client::plot!("World terrain shadow ms", terrain_ms);
        }
        ensure!(
            shadows.is_empty() || shadows.len() == cascades.len(),
            "unexpected shadow cascade count"
        );
        for (cascade, duration) in cascades.iter_mut().zip(&shadows) {
            cascade.push(duration / 1_000_000.);
        }
        #[cfg(feature = "profiling")]
        {
            let names = [
                tracy_client::plot_name!("Shadow cascade 1 ms"),
                tracy_client::plot_name!("Shadow cascade 2 ms"),
                tracy_client::plot_name!("Shadow cascade 3 ms"),
            ];
            if let Some(client) = tracy_client::Client::running() {
                for (name, duration) in names.into_iter().zip(shadows) {
                    client.plot(name, duration / 1_000_000.);
                }
            }
        }
    }
    Ok(json!({
        "color_ms": summary(&color),
        "shadow_cascades_ms": cascades.iter().map(|values| summary(values)).collect::<Vec<_>>(),
        "world_terrain_shadow_ms": summary(&terrain),
    }))
}

#[derive(Clone, Copy)]
struct Route {
    scenario: Scenario,
    start: LotCamera,
    toward_light: [f32; 3],
    cutaway_levels: [u32; 2],
}

impl Route {
    fn frame(
        self,
        frame: u32,
        frames: u32,
        mode: Mode,
        timestamps: bool,
    ) -> (LotCamera, LotFrameOptions) {
        const COURTYARD_EYES: [[f32; 3]; CAMERAS] = [
            [28.6, 16., 31.6],
            [17., 4.5, 18.5],
            [13., 2.25, 12.],
            [15.5, 5.2, 10.9],
            [23., 11.5, 20.],
        ];
        const COURTYARD_TARGETS: [[f32; 3]; CAMERAS] = [
            [12., 0.87, 10.],
            [12., 1.2, 9.],
            [10.2, 2.2, 7.5],
            [10.5, 4.2, 8.],
            [12., 2.7, 9.],
        ];
        // Monotone is 20 by 30 metres in lot-local coordinates.
        const MONOTONE_EYES: [[f32; 3]; CAMERAS] = [
            [29., 17., 34.],
            [19., 7., 26.],
            [16., 4.5, 19.],
            [7., 6.5, 14.],
            [-3., 12., 24.],
        ];
        const MONOTONE_TARGETS: [[f32; 3]; CAMERAS] = [
            [10., 2., 15.],
            [10., 1.5, 15.],
            [9., 1.6, 14.],
            [10., 3.8, 14.],
            [10., 3.1, 15.],
        ];
        let phase = frame as f32 / frames as f32 * 4.;
        let index = (phase as usize).min(CAMERAS - 2);
        let interpolate = |points: [[f32; 3]; CAMERAS]| {
            Vec3::from_array(points[index])
                .lerp(Vec3::from_array(points[index + 1]), phase - index as f32)
        };
        let (eyes, targets) = match self.scenario {
            Scenario::Monotone => (MONOTONE_EYES, MONOTONE_TARGETS),
            Scenario::Courtyard => (COURTYARD_EYES, COURTYARD_TARGETS),
        };
        let mut camera = self.start;
        camera.aim_at(interpolate(eyes), interpolate(targets));
        let view = match index {
            0 => BuildingView::Exterior,
            1 | 2 => BuildingView::Cutaway(self.cutaway_levels[0]),
            _ => BuildingView::Cutaway(self.cutaway_levels[1]),
        };
        (camera, mode.options(view, self.toward_light, timestamps))
    }
}

fn summary(values: &[f64]) -> Value {
    if values.is_empty() {
        return Value::Null;
    }
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let mut ranked = values.to_vec();
    ranked.sort_by(f64::total_cmp);
    let percentile = |percent: usize| ranked[(percent * ranked.len()).div_ceil(100) - 1];
    json!({
        "count": values.len(),
        "mean": mean,
        "p50": percentile(50),
        "p95": percentile(95),
        "p99": percentile(99),
    })
}

fn adapter_json(info: &wgpu::AdapterInfo) -> Value {
    json!({
        "name": info.name, "vendor_id": info.vendor, "device_id": info.device,
        "device_type": format!("{:?}", info.device_type), "backend": format!("{:?}", info.backend),
        "driver": info.driver, "driver_info": info.driver_info,
    })
}

fn write_report(path: Option<&Path>, report: &Value) -> Result<()> {
    let data = serde_json::to_string_pretty(report)? + "\n";
    if let Some(path) = path {
        std::fs::write(path, data).with_context(|| format!("cannot write {}", path.display()))?;
    } else {
        print!("{data}");
    }
    Ok(())
}

fn milliseconds(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.
}

fn wait_for_capture(seconds: u64) -> Result<()> {
    if seconds == 0 {
        return Ok(());
    }
    #[cfg(not(feature = "profiling"))]
    anyhow::bail!("--capture-wait requires --features profiling");
    #[cfg(feature = "profiling")]
    {
        let start = Instant::now();
        while !tracy_client::Client::is_connected() {
            ensure!(
                start.elapsed() < Duration::from_secs(seconds),
                "no local Tracy capture client connected"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_nearest_rank_and_absent_passes() {
        let times = summary(&[25., 10., 15., 10.]);
        assert_eq!(times["mean"], 15.);
        assert_eq!(times["p50"], 10.);
        assert_eq!(times["p95"], 25.);
        assert_eq!(times["p99"], 25.);
        assert!(summary(&[]).is_null());
    }

    #[test]
    fn both_routes_exercise_exterior_and_two_floors() -> Result<()> {
        for (scenario, cutaway_levels) in
            [(Scenario::Monotone, [3, 7]), (Scenario::Courtyard, [1, 2])]
        {
            let route = Route {
                scenario,
                start: LotCamera::facing(Vec3::Z, Vec3::ZERO),
                toward_light: SceneLight::default().toward_light,
                cutaway_levels,
            };
            let mut views = Vec::new();
            for frame in 0..120 {
                let (camera, options) = route.frame(frame, 120, Mode::Baseline, false);
                camera.view([1920, 1080])?;
                if !views.contains(&options.view) {
                    views.push(options.view);
                }
            }
            assert_eq!(
                views,
                [
                    BuildingView::Exterior,
                    BuildingView::Cutaway(cutaway_levels[0]),
                    BuildingView::Cutaway(cutaway_levels[1])
                ]
            );
        }
        Ok(())
    }

    #[test]
    fn parses_positive_viewport_dimensions() -> Result<()> {
        let args = Args::try_parse_from(["lot-profile", "--resolution", "1280x720"])?;
        assert_eq!(args.resolution, [1280, 720]);
        assert!(Args::try_parse_from(["lot-profile", "--resolution", "1280x0"]).is_err());
        Ok(())
    }
}
