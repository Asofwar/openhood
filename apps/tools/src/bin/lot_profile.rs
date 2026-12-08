use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use clap::{Parser, ValueEnum};
use glam::Vec3;
use oh_render::preview::{
    wgpu, CascadeSettings, InstanceSubmission, PreviewRenderer, RenderTarget, SceneLight,
    SceneRenderer,
};
use oh_tools::lot_data::{
    demo,
    structures::{BuildingView, RoofVisibility},
    viewer::{open_lot, LotCamera, LotFrameOptions, LotFrameStatus, OpenLot},
};
use serde_json::{json, Value};

const RESOLUTION: [u32; 2] = [1920, 1080];
const BUDGET: usize = 64 * 1024 * 1024;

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
    fn options(self, view: BuildingView, timestamps: bool) -> LotFrameOptions {
        LotFrameOptions {
            view,
            roofs: RoofVisibility::ExteriorOnly,
            light: SceneLight {
                shadows: !matches!(self, Self::NoShadows),
                timestamps,
                ..Default::default()
            },
            submission: if matches!(self, Self::IndividualDraws) {
                InstanceSubmission::Individual
            } else {
                InstanceSubmission::Batched
            },
        }
    }
}

#[derive(Parser)]
#[command(about = "Measure the authored Courtyard Studio route off-screen")]
struct Args {
    /// Graphics backend used for every pass.
    #[arg(long, value_enum, default_value = "vulkan")]
    backend: Backend,
    /// Match a hardware adapter by a case-insensitive name substring.
    #[arg(long)]
    adapter: Option<String>,
    /// Report adapters for the chosen backend and exit.
    #[arg(long)]
    list_adapters: bool,
    /// CPU and completed-frame samples in each run.
    #[arg(long, default_value_t = 600, value_parser = clap::value_parser!(u32).range(1..))]
    frames: u32,
    /// Warmup route samples per lap after the scene has loaded.
    #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u32).range(1..))]
    warmup: u32,
    /// Minimum warmup time per run, rounded up to complete laps.
    #[arg(long, default_value_t = 1500)]
    warmup_ms: u64,
    /// Repeat count per mode.
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..))]
    runs: u32,
    /// GPU timestamp samples from a separate pass over the same route.
    #[arg(long, default_value_t = 60)]
    gpu_samples: u32,
    /// Only measure a selected mode. Repeat to select multiple modes.
    #[arg(long, value_enum)]
    mode: Vec<Mode>,
    /// Wait up to this many seconds for a local Tracy capture client.
    #[arg(long, default_value_t = 0)]
    capture_wait: u64,
    /// Write the JSON report here instead of standard output.
    #[arg(long)]
    output: Option<PathBuf>,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = args.backend.flags();
    let instance = wgpu::Instance::new(descriptor);
    let adapters = pollster::block_on(instance.enumerate_adapters(args.backend.flags()));
    let detected = adapters
        .iter()
        .map(|adapter| adapter_json(&adapter.get_info()))
        .collect::<Vec<_>>();
    if args.list_adapters {
        return write_report(args.output.as_ref(), &json!({ "adapters": detected }));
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
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: features,
        ..Default::default()
    }))?;
    #[cfg(feature = "profiling")]
    let _tracy = tracy_client::Client::start();
    wait_for_capture(args.capture_wait)?;
    let preview = PreviewRenderer::new(&device, &queue);
    let settings = CascadeSettings::default();
    let renderer = SceneRenderer::new(&device, &preview, settings)?;
    let target = RenderTarget::new(&device, RESOLUTION);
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
    // Rotate the first mode across repeats to avoid a fixed thermal or clock ordering.
    for run in 0..args.runs {
        for index in 0..modes.len() {
            let mode = modes[(index + run as usize) % modes.len()];
            eprintln!("run {} of {}, {mode:?}", run + 1, args.runs);
            reports.push(measure(&args, &gpu, mode, run + 1)?);
        }
    }
    write_report(
        args.output.as_ref(),
        &json!({
            "adapter": adapter_json(&adapter.get_info()),
            "build": if cfg!(debug_assertions) { "debug" } else { "release" },
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "tracy": cfg!(feature = "profiling"),
            "settings": {
                "preset": demo::PRESET,
                "route": "courtyard-v1",
                "resolution": RESOLUTION,
                "warmup_frames": args.warmup,
            "warmup_min_ms": args.warmup_ms,
                "frames": args.frames,
                "gpu_samples": args.gpu_samples,
                "runs_per_mode": args.runs,
                "shadow_resolution": settings.resolution,
                "shadow_distance_m": settings.max_distance,
                "shadow_split_weight": settings.split_weight,
                "shadow_caster_margin_m": settings.caster_margin,
                "shadow_maps_gpu_bytes": renderer.shadow_bytes(),
            "render_target_color_bytes": u64::from(RESOLUTION[0]) * u64::from(RESOLUTION[1]) * 4,
                "cpu_asset_budget_bytes": BUDGET,
                "object_gpu_budget_bytes": BUDGET,
                "bc": features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
                "frame_clock": "CPU start through GPU completion, off-screen, one frame in flight",
            },
            "reports": reports,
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
        options: LotFrameOptions,
    ) -> Result<(
        LotFrameStatus,
        Option<oh_render::preview::PendingSceneTiming>,
    )> {
        let view = camera.view(self.target.size)?;
        lot.draw(
            (self.device, self.queue),
            self.preview,
            self.renderer,
            self.target,
            &view,
            &options,
        )
    }

    fn idle(&self) -> Result<()> {
        self.device.poll(wgpu::PollType::wait_indefinitely())?;
        Ok(())
    }
}

fn measure(args: &Args, gpu: &BenchmarkGpu<'_>, mode: Mode, run: u32) -> Result<Value> {
    let open = Instant::now();
    let mut lot = open_lot(
        demo::PRESET,
        &[],
        0,
        BUDGET,
        (gpu.device, gpu.queue),
        gpu.preview,
    )?;
    let open_ms = milliseconds(open.elapsed());
    let assets = Instant::now();
    let camera = lot.start;
    let ready = loop {
        let (status, _) = gpu.draw(
            &mut lot,
            camera,
            mode.options(BuildingView::Exterior, false),
        )?;
        gpu.idle()?;
        if status.loading == 0 && status.pending_resources == 0 {
            break status;
        }
        ensure!(
            assets.elapsed() < Duration::from_secs(20),
            "demo assets did not settle"
        );
    };
    ensure!(
        ready.placed == 16
            && ready.drawn == 15
            && ready.expected_omissions == 1
            && ready.issues.len() == 1
            && ready.over_budget == 0,
        "demo assets incomplete: {:?}",
        ready.issues
    );
    let asset_ms = milliseconds(assets.elapsed());
    let warm = Instant::now();
    let mut warmup_laps = 0;
    loop {
        for frame in 0..args.warmup {
            let (camera, view) = route(frame, args.warmup);
            gpu.draw(&mut lot, camera, mode.options(view, false))?;
            gpu.idle()?;
        }
        warmup_laps += 1;
        if warm.elapsed() >= Duration::from_millis(args.warmup_ms) {
            break;
        }
    }
    let warmup_ms = milliseconds(warm.elapsed());
    let mut frame_ms = Vec::with_capacity(args.frames as usize);
    let mut cpu_ms = Vec::with_capacity(args.frames as usize);
    let mut draws = Vec::with_capacity(args.frames as usize);
    let mut instances = Vec::with_capacity(args.frames as usize);
    let mut gpu_asset_peak = 0;
    let mut cpu_asset_peak = 0;
    let mut asset_loads = 0;
    for frame in 0..args.frames {
        #[cfg(feature = "profiling")]
        let _zone = tracy_client::span!("Measured frame");
        let start = Instant::now();
        let (camera, view) = route(frame, args.frames);
        let (status, _) = gpu.draw(&mut lot, camera, mode.options(view, false))?;
        let cpu = milliseconds(start.elapsed());
        {
            #[cfg(feature = "profiling")]
            let _zone = tracy_client::span!("Wait for scene GPU");
            gpu.idle()?;
        }
        let elapsed = milliseconds(start.elapsed());
        frame_ms.push(elapsed);
        cpu_ms.push(cpu);
        draws.push(status.object_draw_calls as f64);
        instances.push(status.drawn as f64);
        gpu_asset_peak = gpu_asset_peak.max(status.surfaces_gpu_bytes + status.objects_gpu_bytes);
        cpu_asset_peak = cpu_asset_peak.max(status.asset_cpu_bytes);
        asset_loads = status.asset_loads;
        #[cfg(feature = "profiling")]
        {
            tracy_client::plot!("Frame ms", elapsed);
            tracy_client::plot!("CPU submit ms", cpu);
            tracy_client::plot!("Asset CPU bytes", status.asset_cpu_bytes as f64);
            tracy_client::plot!(
                "Scene geometry and image GPU bytes",
                (status.surfaces_gpu_bytes + status.objects_gpu_bytes) as f64
            );
            tracy_client::plot!("Asset worker loads", status.asset_loads as f64);
            tracy_client::frame_mark();
        }
    }
    let mean_fps = 1000. * f64::from(args.frames) / frame_ms.iter().sum::<f64>();
    let timings = measure_gpu(gpu, &mut lot, mode, args.gpu_samples)?;
    Ok(json!({
        "mode": format!("{mode:?}"), "run": run,
        "mean_fps": mean_fps,
        "frame_ms": summary(&frame_ms), "cpu_submit_ms": summary(&cpu_ms),
        "gpu_passes": timings, "warmup_ms": warmup_ms, "warmup_laps": warmup_laps,
        "open_ms": open_ms, "background_assets_ready_ms": asset_ms,
        "asset_loads": asset_loads, "cpu_asset_peak_bytes": cpu_asset_peak, "gpu_geometry_image_peak_bytes": gpu_asset_peak,
        "object_draw_calls_per_pass": summary(&draws), "drawn_instances": summary(&instances),
    }))
}

fn measure_gpu(
    gpu: &BenchmarkGpu<'_>,
    lot: &mut OpenLot,
    mode: Mode,
    samples: u32,
) -> Result<Value> {
    if samples == 0 {
        return Ok(Value::Null);
    }
    let mut camera_pass = Vec::new();
    let mut shadows: [Vec<f64>; 3] = Default::default();
    for frame in 0..samples {
        #[cfg(feature = "profiling")]
        let _zone = tracy_client::span!("GPU timestamp sample");
        let (camera, view) = route(frame, samples);
        let (_, timing) = gpu.draw(lot, camera, mode.options(view, true))?;
        let times = timing
            .context("GPU timing was not collected")?
            .read(gpu.device)?;
        camera_pass.push(times.color_pass_ns / 1_000_000.);
        for (values, ns) in shadows.iter_mut().zip(times.shadow_passes_ns) {
            values.push(ns / 1_000_000.);
        }
        #[cfg(feature = "profiling")]
        {
            tracy_client::plot!("GPU color pass ms", times.color_pass_ns / 1_000_000.);
            for (values, name) in shadows.iter().zip([
                tracy_client::plot_name!("GPU shadow cascade 1 ms"),
                tracy_client::plot_name!("GPU shadow cascade 2 ms"),
                tracy_client::plot_name!("GPU shadow cascade 3 ms"),
            ]) {
                if let Some(&value) = values.last() {
                    tracy_client::Client::running().unwrap().plot(name, value);
                }
            }
        }
    }
    Ok(json!({
        "color_ms": summary(&camera_pass),
        "shadow_ms": shadows.iter().filter(|values| !values.is_empty()).map(|values| summary(values)).collect::<Vec<_>>(),
    }))
}

fn route(frame: u32, frames: u32) -> (LotCamera, BuildingView) {
    const EYES: [[f32; 3]; 5] = [
        [28.6, 16., 31.6],
        [17., 4.5, 18.5],
        [13., 2.25, 12.],
        [15.5, 5.2, 10.9],
        [23., 11.5, 20.],
    ];
    const TARGETS: [[f32; 3]; 5] = [
        [12., 0.87, 10.],
        [12., 1.2, 9.],
        [10.2, 2.2, 7.5],
        [10.5, 4.2, 8.],
        [12., 2.7, 9.],
    ];
    let phase = frame as f32 / frames as f32 * 4.;
    let index = (phase as usize).min(3);
    let t = phase - index as f32;
    let interpolate = |points: [[f32; 3]; 5]| {
        Vec3::from_array(points[index]).lerp(Vec3::from_array(points[index + 1]), t)
    };
    let view = match index {
        0 => BuildingView::Exterior,
        1 | 2 => BuildingView::Cutaway(1),
        _ => BuildingView::Cutaway(2),
    };
    (
        LotCamera::facing(interpolate(EYES), interpolate(TARGETS)),
        view,
    )
}

fn summary(values: &[f64]) -> Value {
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let mut ranked = values.to_vec();
    ranked.sort_by(f64::total_cmp);
    let percentile = |percent: usize| ranked[(percent * ranked.len()).div_ceil(100) - 1];
    json!({ "mean": mean, "p50": percentile(50), "p95": percentile(95), "p99": percentile(99) })
}

fn adapter_json(info: &wgpu::AdapterInfo) -> Value {
    json!({
        "name": info.name, "vendor_id": info.vendor, "device_id": info.device,
        "device_type": format!("{:?}", info.device_type), "backend": format!("{:?}", info.backend),
        "driver": info.driver, "driver_info": info.driver_info,
    })
}

fn write_report(path: Option<&PathBuf>, report: &Value) -> Result<()> {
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
    use super::{route, summary};
    use oh_tools::lot_data::structures::BuildingView;

    #[test]
    fn frame_statistics_use_elapsed_time_and_nearest_rank() {
        let times = summary(&[25., 10., 15., 10.]);
        assert_eq!(times["mean"], 15.);
        assert_eq!(times["p50"], 10.);
        assert_eq!(times["p95"], 25.);
        assert_eq!(times["p99"], 25.);
    }

    #[test]
    fn route_exercises_exterior_and_both_floors() {
        let mut views = Vec::new();
        for frame in 0..720 {
            let (camera, view) = route(frame, 720);
            assert!(camera.view([1920, 1080]).is_ok());
            if !views.contains(&view) {
                views.push(view);
            }
        }
        assert_eq!(
            views,
            [
                BuildingView::Exterior,
                BuildingView::Cutaway(1),
                BuildingView::Cutaway(2)
            ]
        );
    }
}
