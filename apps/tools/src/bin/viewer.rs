use std::{
    path::PathBuf,
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};

use anyhow::{anyhow, Context, Result};
use clap::Parser;
use eframe::{egui, egui_wgpu};
use oh_assets::{catalog::Catalog, AssetRef, AssetServer, AssetState, Handle, LoadedAsset};
use oh_dbpf::Tgi;
use oh_formats::{stbl, types};
use oh_render::preview::{
    wgpu, GpuCube, GpuMesh, OrbitCamera, PreviewRenderer, RenderTarget, Vertex,
};
use oh_tools::viewer_data::{
    catalog_items, load_default_specular_probe, load_preview, parse_key, ModelPreview,
    TextureOptions,
};
use oh_ui::native::{ensure_viewport, paint_viewport};
use oh_ui::viewer::{self, Details, SearchPanel, SearchRow};
use oh_vfs::{GameInstall, Vfs};

#[path = "viewer/animation.rs"]
mod animation;
#[path = "viewer/character.rs"]
mod character;
#[path = "viewer/demo.rs"]
mod demo;
#[path = "viewer/lot.rs"]
mod lot;

#[derive(Parser)]
#[command(about = "Preview catalog objects, characters, and lots")]
struct Args {
    /// Installation directory, or set OPENHOOD_GAME_DIR.
    game_dir: Option<PathBuf>,
    /// Open an object or model by TGI, or find a catalog name.
    #[arg(long)]
    find: Option<String>,
    /// Localization locale used for searching.
    #[arg(long, default_value = "en-US")]
    lang: String,
    /// Optional user-data root. Defaults to OPENHOOD_USER_DIR.
    #[arg(long)]
    user_dir: Option<PathBuf>,
    /// Maximum retained model payload in MiB.
    #[arg(long, default_value_t = 256)]
    cache_mib: usize,
    /// Show a generated cube without an installation.
    #[arg(long, conflicts_with_all = ["game_dir", "find", "user_dir"])]
    demo: bool,
    /// Open an installed SIME or SIMO by TGI.
    #[arg(long, value_name = "PRESET", value_parser = parse_character_key, conflicts_with_all = ["find", "demo"])]
    character: Option<Tgi>,
    /// Play an installed animation by its embedded name on the base adult outfit.
    #[arg(long, value_name = "NAME", conflicts_with_all = ["demo", "find", "character", "lot"])]
    clip: Option<String>,
    /// Open demo:courtyard, an authored JSON lot or world:<path>#<LDES key>.
    #[arg(long, value_name = "PRESET", conflicts_with_all = ["find", "demo", "character"])]
    lot: Option<String>,
    /// Use the original clear-noon light direction for a supported installed world lot.
    #[arg(long, requires = "lot", conflicts_with_all = ["trace_route", "trace_needs", "verify_character", "trace_household", "trace_social"])]
    lot_clear_noon: bool,
    /// Supply an optional authored package or package directory for the lot.
    #[arg(long, requires = "lot", value_name = "PATH")]
    lot_assets: Vec<PathBuf>,
    /// Print the authored Courtyard route without opening a window.
    #[arg(long, requires = "lot")]
    trace_route: bool,
    /// Print Courtyard's fixed-tick needs decisions and results without opening a window.
    #[arg(long, requires = "lot", conflicts_with = "trace_route")]
    trace_needs: bool,
    /// Start Courtyard with its character and autonomous needs enabled.
    #[arg(long, requires = "lot", conflicts_with_all = ["trace_route", "trace_needs", "verify_character"])]
    character_demo: bool,
    /// Replay the Courtyard character scenario and print diagnostics without opening a window.
    #[arg(long, requires = "lot", conflicts_with_all = ["trace_route", "trace_needs"])]
    verify_character: bool,
    /// Simulate days for the Courtyard household without opening a window.
    #[arg(long, requires = "lot", conflicts_with_all = ["trace_route", "trace_needs", "character_demo", "verify_character", "lot_assets"])]
    trace_household: bool,
    /// Trace two reciprocal social actions in the authored Courtyard household.
    #[arg(long, requires = "lot", conflicts_with_all = ["trace_route", "trace_needs", "character_demo", "verify_character", "trace_household", "lot_assets"])]
    trace_social: bool,
    /// Read supported numerical settings from this local installation for the household trace.
    #[arg(long, requires = "trace_household", value_name = "PATH")]
    tuning_install: Option<PathBuf>,
    /// Number of days in the household trace (two by default).
    #[arg(long, requires = "trace_household", value_parser = clap::value_parser!(u8).range(1..))]
    household_days: Option<u8>,
    /// Continue a household trace from a saved slot.
    #[arg(
        long,
        requires = "trace_household",
        conflicts_with = "tuning_install",
        value_name = "PATH"
    )]
    load_slot: Option<PathBuf>,
    /// Write a save slot at the end of the household trace.
    #[arg(long, requires = "trace_household", value_name = "PATH")]
    save_slot: Option<PathBuf>,
}

fn parse_character_key(value: &str) -> std::result::Result<Tgi, String> {
    let key = value.parse::<Tgi>().map_err(|error| error.to_string())?;
    if !matches!(key.type_id, types::SIME | types::SIMO) {
        return Err("expected a SIME or SIMO TGI".into());
    }
    Ok(key)
}

fn main() -> Result<()> {
    let args = Args::parse();
    if args.lot_clear_noon {
        anyhow::ensure!(
            args.lot
                .as_deref()
                .is_some_and(|source| source.trim_start().starts_with("world:")),
            "--lot-clear-noon requires --lot world:<path>#<LDES key>"
        );
    }
    if args.trace_social {
        use oh_tools::lot_data::{demo::PRESET, household_demo::replay_social};
        anyhow::ensure!(
            args.lot.as_deref() == Some(PRESET),
            "the social trace requires demo:courtyard"
        );
        for event in replay_social()? {
            println!(
                "tick={} ticket={} actor={} peer={} action={:?} outcome={:?} relationship={}",
                event.tick,
                event.ticket,
                event.actor,
                event.peer,
                event.action,
                event.outcome,
                event.value
            );
        }
        return Ok(());
    }
    if args.trace_household {
        use oh_formats::motive_tuning::KEY;
        use oh_tools::lot_data::{demo::PRESET, household_demo::HouseholdSession};
        anyhow::ensure!(
            args.lot.as_deref() == Some(PRESET),
            "the household trace requires demo:courtyard"
        );
        let mut session = if let Some(path) = &args.load_slot {
            HouseholdSession::load(path)?
        } else {
            let vfs = args
                .tuning_install
                .as_deref()
                .map(|path| {
                    let install = GameInstall::discover(path)?;
                    Vfs::new(install.sources().to_vec())
                })
                .transpose()?;
            HouseholdSession::new(vfs.as_ref())?
        };
        let source = session.tuning;
        println!("household={} tuning_key={KEY} status={:?} fields_applied={} energy_from_install={} engagement_from_install={}", session.household.id(), source.status, source.fields_applied, source.energy_from_install, source.engagement_from_install);
        for day in session.run_days(args.household_days.unwrap_or(2))? {
            for member in day.members {
                println!(
                    "day={} actor={} rests={} waters={} returns={} late_departures={} missed={} credit={} gardening_points={} gardening_level={}",
                    day.day,
                    member.actor,
                    member.rests,
                    member.waters,
                    member.returns,
                    member.late_departures,
                    member.missed,
                    member.credit,
                    member.gardening_points,
                    member.gardening_level
                );
            }
        }
        if let Some(path) = &args.save_slot {
            session.save(path)?;
        }
        return Ok(());
    }
    if args.character_demo || args.verify_character {
        anyhow::ensure!(
            args.lot.as_deref() == Some(oh_tools::lot_data::demo::PRESET),
            "the character demo requires demo:courtyard"
        );
    }
    if args.verify_character {
        for line in oh_tools::lot_data::character_demo::verify()?.lines {
            println!("{line}");
        }
        return Ok(());
    }
    if args.trace_needs {
        use oh_tools::lot_data::demo::{self as courtyard, actions};
        anyhow::ensure!(
            args.lot.as_deref() == Some(courtyard::PRESET),
            "the needs trace requires demo:courtyard"
        );
        let lot = courtyard::courtyard();
        let nav = courtyard::courtyard_navigation(&lot)?;
        let mut scene = actions::scene(&lot, &nav)?;
        scene.configure_needs(actions::ACTOR, actions::needs_profile()?, true)?;
        for _ in 0..1_200 {
            scene.tick(&nav, oh_script::evaluate)?;
            scene.take_events();
            for event in scene.take_need_events() {
                println!(
                    "tick={:04} actor={} energy_milli={} engagement_milli={} {:?}",
                    event.tick,
                    event.actor,
                    event.values.energy_milli,
                    event.values.engagement_milli,
                    event.kind
                );
            }
        }
        return Ok(());
    }
    if args.trace_route {
        use oh_tools::lot_data::demo as courtyard;
        anyhow::ensure!(
            args.lot.as_deref() == Some(courtyard::PRESET),
            "the route trace requires demo:courtyard"
        );
        let nav = courtyard::courtyard_navigation(&courtyard::courtyard())?;
        let [start, goal] = courtyard::NAVIGATION_ROUTE;
        for point in nav.route(start, &[goal])?.waypoints() {
            let [x, y, z] = point.position;
            let arrival = point
                .transition
                .map_or_else(String::new, |id| format!(" via {id}"));
            println!("level {} ({x:.3}, {y:.3}, {z:.3}){arrival}", point.level);
        }
        return Ok(());
    }
    let locale = stbl::locale_id(&args.lang).context("unsupported localization locale")?;
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1240., 780.])
            .with_min_inner_size([880., 570.]),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    if let egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        let describe = setup.device_descriptor.clone();
        setup.device_descriptor = Arc::new(move |adapter| {
            let mut descriptor = describe(adapter);
            descriptor.required_features |=
                adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC;
            descriptor
        });
    }
    let title = if args.lot.is_some() {
        "OpenHood Lot Viewer"
    } else if args.clip.is_some() {
        "OpenHood Animation Viewer"
    } else if args.character.is_some() {
        "OpenHood Character Viewer"
    } else {
        "OpenHood Model Viewer"
    };
    eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            if let Some(name) = &args.clip {
                return Ok(Box::new(animation::AnimationApp::new(cc, &args, name)?));
            }
            match (&args.lot, &args.character) {
                (Some(preset), _) => Ok(Box::new(lot::LotApp::new(
                    cc,
                    preset.clone(),
                    (args.lot_assets, args.game_dir, args.user_dir),
                    locale,
                    args.cache_mib,
                    args.character_demo,
                    args.lot_clear_noon,
                )?)),
                (_, Some(preset)) => Ok(Box::new(character::CharacterApp::new(
                    cc,
                    *preset,
                    args.game_dir.clone(),
                    args.user_dir.clone(),
                    args.cache_mib,
                )?)),
                (None, None) => Ok(Box::new(ViewerApp::new(cc, args, locale)?)),
            }
        }),
    )
    .map_err(|error| anyhow!("{error}"))
}

struct LodView {
    mesh: GpuMesh,
    vertices: usize,
    triangles: usize,
}

struct Loaded {
    name: String,
    model: String,
    lods: Vec<LodView>,
    labels: Vec<String>,
    textures: Vec<String>,
}

struct Bootstrap {
    rows: Vec<SearchRow>,
    assets: AssetServer,
}

struct ViewerApp {
    bootstrap: mpsc::Receiver<Result<Bootstrap>>,
    assets: Option<AssetServer>,
    pending: Option<Handle<Loaded>>,
    rows: Vec<SearchRow>,
    search: SearchPanel,
    active: Option<String>,
    pending_find: Option<String>,
    loaded: Option<AssetRef<Loaded>>,
    status: String,
    loading: bool,
    lod: usize,
    wire: bool,
    gpu: egui_wgpu::RenderState,
    renderer: Arc<PreviewRenderer>,
    target: Option<(RenderTarget, egui::TextureId)>,
    camera: OrbitCamera,
}

impl ViewerApp {
    fn new(cc: &eframe::CreationContext<'_>, args: Args, locale: u8) -> Result<Self> {
        let gpu = cc
            .wgpu_render_state
            .clone()
            .context("wgpu is unavailable")?;
        let renderer = Arc::new(PreviewRenderer::new(&gpu.device, &gpu.queue));
        let (send_bootstrap, bootstrap) = mpsc::channel();
        let pending_find = args
            .demo
            .then(|| demo::KEY.to_string())
            .or_else(|| args.find.clone());
        let context = cc.egui_ctx.clone();
        let worker_gpu = gpu.clone();
        let worker_renderer = renderer.clone();
        thread::Builder::new()
            .name("preview-catalog".into())
            .spawn(move || {
                let _ =
                    send_bootstrap.send(open_catalog(args, locale, worker_gpu, worker_renderer));
                context.request_repaint();
            })?;
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        Ok(Self {
            bootstrap,
            assets: None,
            pending: None,
            rows: Vec::new(),
            search: SearchPanel::default(),
            active: None,
            pending_find,
            loaded: None,
            status: "Opening catalog…".into(),
            loading: true,
            lod: 0,
            wire: false,
            gpu,
            renderer,
            target: None,
            camera: OrbitCamera::default(),
        })
    }

    fn receive(&mut self, ctx: &egui::Context) {
        if let Ok(result) = self.bootstrap.try_recv() {
            match result {
                Ok(Bootstrap { rows, assets }) => {
                    self.rows = rows;
                    self.assets = Some(assets);
                    self.loading = false;
                    self.status = "Select an object to preview".into();
                    if let Some(query) = self.pending_find.take() {
                        self.search.query = query.clone();
                        let name = query.to_lowercase();
                        let key = parse_key(&query).map(|key| key.to_string()).or_else(|| {
                            self.rows
                                .iter()
                                .find(|row| row.name.to_lowercase().contains(&name))
                                .map(|row| row.key.clone())
                        });
                        if let Some(key) = key {
                            self.select(key);
                        } else {
                            self.status = "No matching object".into();
                        }
                    }
                }
                Err(error) => {
                    self.loading = false;
                    self.status = format!("{error:#}");
                }
            }
        }
        if let Some(request) = &self.pending {
            match request.state() {
                AssetState::Loading => ctx.request_repaint_after(Duration::from_millis(16)),
                AssetState::Ready(model) => {
                    self.pending = None;
                    self.loading = false;
                    self.loaded = Some(model);
                    self.lod = 0;
                    self.camera = OrbitCamera::default();
                }
                AssetState::Failed(error) => {
                    self.pending = None;
                    self.loading = false;
                    self.status = error.to_string();
                }
            }
        }
    }

    fn select(&mut self, query: String) {
        let Some(key) = parse_key(&query) else {
            self.status = "Enter a hexadecimal Type:Group:Instance key".into();
            return;
        };
        let key_text = key.to_string();
        if self.active.as_ref() == Some(&key_text)
            && (self.loaded.is_some() || self.pending.is_some())
        {
            return;
        }
        let Some(assets) = &self.assets else { return };
        self.active = Some(key_text);
        self.loaded = None;
        self.pending = None;
        self.status = "Loading model…".into();
        self.loading = true;
        self.pending = Some(assets.load(key));
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let Some(model) = &self.loaded else {
            viewer::viewport_message(ui, &self.status, self.loading);
            return;
        };
        draw_viewport(
            ui,
            &self.gpu,
            &self.renderer,
            &mut self.target,
            &mut self.camera,
            &model.lods[self.lod].mesh,
            self.wire,
        );
    }
}

fn draw_viewport(
    ui: &mut egui::Ui,
    gpu: &egui_wgpu::RenderState,
    renderer: &PreviewRenderer,
    viewport: &mut Option<(RenderTarget, egui::TextureId)>,
    camera: &mut OrbitCamera,
    mesh: &GpuMesh,
    wire: bool,
) {
    let (rect, response) = ui.allocate_exact_size(
        ui.available_size().max(egui::vec2(1., 1.)),
        egui::Sense::drag(),
    );
    if response.dragged() {
        let delta = response.drag_delta();
        camera.orbit(delta.x, delta.y);
    }
    if response.hovered() {
        camera.zoom(ui.input(|input| input.smooth_scroll_delta.y));
    }
    ensure_viewport(ui, gpu, viewport, rect);
    if let Some((target, id)) = viewport {
        renderer.draw(&gpu.device, &gpu.queue, target, mesh, camera, wire);
        paint_viewport(ui, rect, *id);
        ui.painter().text(
            rect.left_bottom() + egui::vec2(16., -14.),
            egui::Align2::LEFT_BOTTOM,
            "Drag to orbit   ·   Scroll to zoom",
            egui::FontId::proportional(13.),
            egui::Color32::from_rgb(149, 168, 190),
        );
    }
}

impl eframe::App for ViewerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.receive(ui.ctx());
        egui::Panel::top("viewer-title")
            .resizable(false)
            .frame(viewer::panel_frame())
            .show(ui, |ui| {
                if viewer::header(ui, self.loaded.is_some()) {
                    self.camera = OrbitCamera::default();
                }
            });
        egui::Panel::left("viewer-catalog")
            .default_size(270.)
            .size_range(230.0..=380.)
            .frame(viewer::panel_frame())
            .show(ui, |ui| {
                if let Some(query) = self.search.show(ui, &self.rows, self.active.as_deref()) {
                    self.select(query);
                    ui.ctx().request_repaint();
                }
            });
        egui::Panel::right("viewer-details")
            .default_size(242.)
            .size_range(222.0..=360.)
            .frame(viewer::panel_frame())
            .show(ui, |ui| {
                if let Some(assets) = &self.assets {
                    let stats = assets.metrics();
                    if stats.pending > 0 {
                        ui.ctx().request_repaint_after(Duration::from_millis(64));
                    }
                    egui::Panel::bottom("asset-cache")
                        .resizable(false)
                        .show(ui, |ui| {
                            viewer::cache_metrics(
                                ui,
                                stats.loads,
                                stats.cache_hits,
                                stats.evictions,
                                stats.resident_bytes,
                                stats.budget_bytes,
                            );
                        });
                }
                if let Some(model) = &self.loaded {
                    let lod = &model.lods[self.lod];
                    viewer::properties(
                        ui,
                        &Details {
                            name: &model.name,
                            model: &model.model,
                            vertices: lod.vertices,
                            triangles: lod.triangles,
                            textures: &model.textures,
                            lods: &model.labels,
                        },
                        &mut self.lod,
                        &mut self.wire,
                    );
                }
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.draw(ui));
    }
}

fn open_catalog(
    args: Args,
    locale: u8,
    gpu: egui_wgpu::RenderState,
    renderer: Arc<PreviewRenderer>,
) -> Result<Bootstrap> {
    let options = TextureOptions {
        bc: gpu
            .device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
        max_dimension: gpu.device.limits().max_texture_dimension_2d,
    };
    let budget = args
        .cache_mib
        .checked_mul(1024 * 1024)
        .context("cache budget is too large")?;
    let workers = thread::available_parallelism().map_or(2, |count| count.get().min(4));
    if args.demo {
        let mut assets = AssetServer::new(Vfs::new(Vec::new())?, workers, budget)?;
        assets.register(move |_, key| {
            anyhow::ensure!(key == demo::KEY, "demo model {key} does not exist");
            upload(&gpu, &renderer, demo::cube(options.bc)?, None)
        })?;
        let rows = vec![SearchRow::new(demo::NAME.into(), demo::KEY.to_string())];
        return Ok(Bootstrap { rows, assets });
    }
    let root = args
        .game_dir
        .or_else(|| std::env::var_os("OPENHOOD_GAME_DIR").map(PathBuf::from))
        .context("Provide GAME_DIR, set OPENHOOD_GAME_DIR or launch with --demo")?;
    let install = GameInstall::discover_with_user_content(&root, args.user_dir.as_deref())?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let catalog = Catalog::new(&vfs, locale)?;
    let rows = catalog_items(&vfs, &catalog)?
        .into_iter()
        .map(|item| SearchRow::new(item.name, item.key.to_string()))
        .collect();
    let localization = catalog.localization();
    let (probe, probe_bytes) =
        load_default_specular_probe(&vfs, options.max_dimension, budget as u64)
            .and_then(|(cube, bytes)| {
                Ok((
                    Some(renderer.upload_cube(&gpu.device, &gpu.queue, &cube)?),
                    bytes as usize,
                ))
            })
            .unwrap_or((None, 0));
    let mut assets = AssetServer::new(vfs, workers, budget - probe_bytes)?;
    assets.register(move |vfs, key| {
        let catalog = Catalog::with_localization(vfs, &localization);
        let model = load_preview(vfs, &catalog, key, options)?;
        upload(&gpu, &renderer, model, probe.as_ref())
    })?;
    Ok(Bootstrap { rows, assets })
}

fn upload(
    gpu: &egui_wgpu::RenderState,
    renderer: &PreviewRenderer,
    model: ModelPreview,
    probe: Option<&Arc<GpuCube>>,
) -> Result<LoadedAsset<Loaded>> {
    let mut bytes: usize = model.images.iter().map(|image| image.data.len()).sum();
    let materials = renderer.upload_images(&gpu.device, &gpu.queue, &model.images);
    let mut lods = Vec::new();
    let mut labels = Vec::new();
    for lod in model.lods {
        bytes += lod.mesh.vertices.len() * std::mem::size_of::<Vertex>()
            + (lod.mesh.triangles.len() + lod.mesh.lines.len()) * std::mem::size_of::<u32>();
        let mut mesh = renderer.upload(&gpu.device, &lod.mesh, &materials, &lod.materials)?;
        if !lod.mirror_parts.is_empty() {
            mesh.set_mirror_parts(&lod.mirror_parts, probe.cloned())?;
        }
        lods.push(LodView {
            mesh,
            vertices: lod.mesh.vertices.len(),
            triangles: lod.mesh.triangles.len() / 3,
        });
        labels.push(format!("LOD {}", lod.id));
    }
    let loaded = Loaded {
        name: model.name,
        model: model.model.to_string(),
        lods,
        labels,
        textures: model
            .texture_keys
            .into_iter()
            .map(|key| key.to_string())
            .collect(),
    };
    Ok(LoadedAsset::new(loaded, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    #[test]
    fn saved_lot_accepts_explicit_game_and_user_content_roots() {
        let args = Args::try_parse_from([
            "viewer",
            "Game Install",
            "--user-dir",
            "User Data",
            "--lot",
            "world:Sample_0x12345678.nhd#D063545B:00000000:0000000000000001",
            "--lot-assets",
            "Sample.world",
        ])
        .unwrap();
        assert_eq!(args.game_dir, Some(PathBuf::from("Game Install")));
        assert_eq!(args.user_dir, Some(PathBuf::from("User Data")));
        assert_eq!(args.lot_assets, [PathBuf::from("Sample.world")]);
    }

    #[test]
    fn clear_noon_requires_visual_lot_mode() {
        let without_lot = Args::try_parse_from(["viewer", "--lot-clear-noon"]);
        assert!(matches!(
            without_lot,
            Err(error) if error.kind() == ErrorKind::MissingRequiredArgument
        ));

        let visual_lot = Args::try_parse_from([
            "viewer",
            "--lot",
            "world:Sunset Valley.world#D063545B:00000000:6C11001BA64BDAF0",
            "--lot-clear-noon",
        ])
        .unwrap();
        assert!(visual_lot.lot_clear_noon);

        for nonvisual in [
            "--trace-route",
            "--trace-needs",
            "--verify-character",
            "--trace-household",
            "--trace-social",
        ] {
            let result = Args::try_parse_from([
                "viewer",
                "--lot",
                "demo:courtyard",
                "--lot-clear-noon",
                nonvisual,
            ]);
            assert!(matches!(result, Err(error) if error.kind() == ErrorKind::ArgumentConflict));
        }
    }
}
