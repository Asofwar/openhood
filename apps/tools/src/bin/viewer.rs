use std::{
    path::PathBuf,
    sync::{mpsc, Arc},
    thread,
};

use anyhow::{anyhow, Context, Result};
use clap::Parser;
use eframe::{egui, egui_wgpu};
use oh_assets::catalog::Catalog;
use oh_dbpf::Tgi;
use oh_formats::stbl;
use oh_render::preview::{wgpu, GpuMesh, OrbitCamera, PreviewRenderer, RenderTarget};
use oh_tools::viewer_data::{catalog_items, load_preview, parse_key, ModelPreview, TextureOptions};
use oh_ui::viewer::{self, Details, SearchPanel, SearchRow};
use oh_vfs::{GameInstall, Vfs};

#[path = "viewer/demo.rs"]
mod demo;

#[derive(Parser)]
#[command(about = "Browse the object catalog and preview models")]
struct Args {
    /// Installation directory, or set OPENHOOD_GAME_DIR.
    game_dir: Option<PathBuf>,
    /// Open an object or model by TGI, or find a catalog name.
    #[arg(long)]
    find: Option<String>,
    /// Localization locale used for searching.
    #[arg(long, default_value = "en-US")]
    lang: String,
    /// Optional user-data root with Mods and installed content.
    #[arg(long)]
    user_dir: Option<PathBuf>,
    /// Show a generated cube without an installation.
    #[arg(long, conflicts_with_all = ["game_dir", "find", "user_dir"])]
    demo: bool,
}

fn main() -> Result<()> {
    let args = Args::parse();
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
    eframe::run_native(
        "OpenHood Model Viewer",
        options,
        Box::new(move |cc| Ok(Box::new(ViewerApp::new(cc, args, locale)?))),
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

type Request = (u64, Tgi);

enum Message {
    Catalog(Vec<SearchRow>),
    Loaded(u64, Result<Loaded>),
    Failed(anyhow::Error),
}

struct ViewerApp {
    requests: mpsc::Sender<Request>,
    messages: mpsc::Receiver<Message>,
    request_id: u64,
    rows: Vec<SearchRow>,
    search: SearchPanel,
    active: Option<String>,
    pending_find: Option<String>,
    loaded: Option<Loaded>,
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
        let (send_request, requests) = mpsc::channel();
        let (send_message, messages) = mpsc::channel();
        let pending_find = args.find.clone();
        let context = cc.egui_ctx.clone();
        let worker_gpu = gpu.clone();
        let worker_renderer = renderer.clone();
        thread::Builder::new()
            .name("preview-loader".into())
            .spawn(move || {
                let notify = |message| {
                    let sent = send_message.send(message).is_ok();
                    context.request_repaint();
                    sent
                };
                if let Err(error) = run_loader(
                    args,
                    locale,
                    &worker_gpu,
                    &worker_renderer,
                    requests,
                    notify,
                ) {
                    notify(Message::Failed(error));
                }
            })?;
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        Ok(Self {
            requests: send_request,
            messages,
            rows: Vec::new(),
            search: SearchPanel::default(),
            request_id: 0,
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

    fn receive(&mut self) {
        while let Ok(message) = self.messages.try_recv() {
            match message {
                Message::Catalog(rows) => {
                    self.rows = rows;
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
                Message::Loaded(id, result) if id == self.request_id => {
                    self.loading = false;
                    match result {
                        Ok(model) => {
                            if id == 0 {
                                self.active = Some(model.model.clone());
                            }
                            self.loaded = Some(model);
                            self.lod = 0;
                            self.camera = OrbitCamera::default();
                        }
                        Err(error) => self.status = format!("{error:#}"),
                    }
                }
                Message::Loaded(_, _) => {}
                Message::Failed(error) => {
                    self.loading = false;
                    self.status = format!("{error:#}");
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
        if self.active.as_ref() == Some(&key_text) && self.loaded.is_some() {
            return;
        }
        self.request_id += 1;
        self.active = Some(key_text);
        self.loaded = None;
        self.status = "Loading model…".into();
        self.loading = self.requests.send((self.request_id, key)).is_ok();
        if !self.loading {
            self.status = "The catalog loader is unavailable".into();
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let Some(model) = &self.loaded else {
            viewer::viewport_message(ui, &self.status, self.loading);
            return;
        };
        let (rect, response) = ui.allocate_exact_size(
            ui.available_size().max(egui::vec2(1., 1.)),
            egui::Sense::drag(),
        );
        if response.dragged() {
            let delta = response.drag_delta();
            self.camera.orbit(delta.x, delta.y);
        }
        if response.hovered() {
            self.camera
                .zoom(ui.input(|input| input.smooth_scroll_delta.y));
        }
        let pixels = ui.ctx().pixels_per_point();
        let limit = self.gpu.device.limits().max_texture_dimension_2d;
        let size = [rect.width(), rect.height()]
            .map(|points| ((points * pixels).round() as u32).clamp(1, limit));
        if self
            .target
            .as_ref()
            .is_none_or(|(target, _)| target.size != size)
        {
            let target = RenderTarget::new(&self.gpu.device, size);
            let mut egui_renderer = self.gpu.renderer.write();
            let id = if let Some((_, id)) = self.target {
                egui_renderer.update_egui_texture_from_wgpu_texture(
                    &self.gpu.device,
                    &target.color,
                    wgpu::FilterMode::Linear,
                    id,
                );
                id
            } else {
                egui_renderer.register_native_texture(
                    &self.gpu.device,
                    &target.color,
                    wgpu::FilterMode::Linear,
                )
            };
            self.target = Some((target, id));
        }
        if let Some((target, id)) = &self.target {
            self.renderer.draw(
                &self.gpu.device,
                &self.gpu.queue,
                target,
                &model.lods[self.lod].mesh,
                &self.camera,
                self.wire,
            );
            ui.painter().image(
                *id,
                rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                egui::Color32::WHITE,
            );
            ui.painter().text(
                rect.left_bottom() + egui::vec2(16., -14.),
                egui::Align2::LEFT_BOTTOM,
                "Drag to orbit   ·   Scroll to zoom",
                egui::FontId::proportional(13.),
                egui::Color32::from_rgb(149, 168, 190),
            );
        }
    }
}

impl eframe::App for ViewerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.receive();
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
                }
            });
        egui::Panel::right("viewer-details")
            .default_size(242.)
            .size_range(222.0..=360.)
            .frame(viewer::panel_frame())
            .show(ui, |ui| {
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

fn run_loader(
    args: Args,
    locale: u8,
    gpu: &egui_wgpu::RenderState,
    renderer: &PreviewRenderer,
    requests: mpsc::Receiver<Request>,
    notify: impl Fn(Message) -> bool,
) -> Result<()> {
    let options = TextureOptions {
        bc: gpu
            .device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
        max_dimension: gpu.device.limits().max_texture_dimension_2d,
    };
    if args.demo {
        let preview = demo::cube(options.bc)?;
        notify(Message::Catalog(vec![SearchRow::new(
            preview.name.clone(),
            preview.model.to_string(),
        )]));
        notify(Message::Loaded(0, upload(gpu, renderer, preview)));
        return Ok(());
    }
    let root = args
        .game_dir
        .or_else(|| std::env::var_os("OPENHOOD_GAME_DIR").map(PathBuf::from))
        .context("Provide GAME_DIR, set OPENHOOD_GAME_DIR or launch with --demo")?;
    let mut install = GameInstall::discover(&root)?;
    if let Some(user_dir) = args.user_dir {
        install = install.with_user_content(&user_dir)?;
    }
    let vfs = Vfs::new(install.sources().to_vec())?;
    let catalog = Catalog::new(&vfs, locale)?;
    let rows = catalog_items(&vfs, &catalog)?
        .into_iter()
        .map(|item| SearchRow::new(item.name, item.key.to_string()))
        .collect();
    if !notify(Message::Catalog(rows)) {
        return Ok(());
    }
    while let Ok(first) = requests.recv() {
        // A newer choice supersedes queued requests while a heavy model is in flight.
        let (id, key) = requests.try_iter().last().unwrap_or(first);
        let loaded = load_preview(&vfs, &catalog, key, options)
            .and_then(|model| upload(gpu, renderer, model));
        if !notify(Message::Loaded(id, loaded)) {
            break;
        }
    }
    Ok(())
}

fn upload(
    gpu: &egui_wgpu::RenderState,
    renderer: &PreviewRenderer,
    model: ModelPreview,
) -> Result<Loaded> {
    let materials = renderer.upload_images(&gpu.device, &gpu.queue, &model.images);
    let mut lods = Vec::new();
    let mut labels = Vec::new();
    for lod in model.lods {
        let mesh = renderer.upload(&gpu.device, &lod.mesh, &materials, &lod.materials)?;
        lods.push(LodView {
            mesh,
            vertices: lod.mesh.vertices.len(),
            triangles: lod.mesh.triangles.len() / 3,
        });
        labels.push(format!("LOD {}", lod.id));
    }
    Ok(Loaded {
        name: model.name,
        model: model.model.to_string(),
        lods,
        labels,
        textures: model
            .texture_keys
            .into_iter()
            .map(|key| key.to_string())
            .collect(),
    })
}
