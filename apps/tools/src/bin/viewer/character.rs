use std::{
    collections::BTreeMap,
    path::Path,
    sync::{mpsc, Arc, Weak},
    thread,
    time::Duration,
};

use anyhow::{ensure, Context, Result};
use eframe::{egui, egui_wgpu};
use oh_anim::{demo as motion, Clip, Playback, Pose, Skeleton};
use oh_assets::{
    character::CharacterSpec,
    character_assembly as assembly,
    morphs::{self, Binding},
    AssetServer, Metrics,
};
use oh_dbpf::Tgi;
use oh_formats::{
    casp,
    rcol::{self, Mesh, MeshPart},
    types,
};
use oh_render::{
    character_material::{ComposedMaterial, Compositor, Layer, Map, MaterialSlot, Recipe},
    preview::{
        prepare_mesh, prepare_texture, wgpu, GpuMesh, Influence, OrbitCamera, PreparedTexture,
        PreviewRenderer, RenderTarget, Skinning, SkinningPipeline,
    },
};
use oh_ui::{character as panel, viewer};
use oh_vfs::{Source, Vfs};

#[path = "character_demo.rs"]
pub(super) mod demo;

#[derive(Clone)]
struct Edits {
    preset: usize,
    outfit: usize,
    weights: Vec<(String, f32)>,
    makeup: bool,
}

impl Edits {
    fn demo(index: usize) -> Self {
        let controls = demo::Controls::preset(index);
        Self {
            preset: index,
            outfit: controls.outfit,
            weights: demo::WEIGHTS
                .into_iter()
                .map(str::to_owned)
                .zip(controls.weights)
                .collect(),
            makeup: controls.makeup,
        }
    }
}

struct Opened {
    name: String,
    demo: bool,
    makeup: bool,
    edit: Edits,
}

struct Rendered {
    mesh: GpuMesh,
    skin: Option<Skinning>,
    sampled: Option<(usize, f32)>,
    parts: Vec<String>,
    warnings: Vec<String>,
    materials: String,
    metrics: Metrics,
}

const MOTIONS: [&str; 4] = ["Rest", "Idle", "Walk", "Sit"];

struct DemoMotion {
    pipeline: SkinningPipeline,
    skeleton: Skeleton,
    rest: Pose,
    clips: [Clip; 3],
    influences: BTreeMap<Tgi, Vec<Influence>>,
}

impl DemoMotion {
    fn new(device: &wgpu::Device) -> Result<Self> {
        let skeleton = motion::skeleton()?;
        let clips = [
            motion::clip(&skeleton, motion::Motion::Idle)?,
            motion::clip(&skeleton, motion::Motion::Walk)?,
            motion::clip(&skeleton, motion::Motion::Sit)?,
        ];
        Ok(Self {
            pipeline: SkinningPipeline::new(device)?,
            rest: skeleton.rest_pose()?,
            influences: demo::skin(&skeleton)?,
            skeleton,
            clips,
        })
    }

    fn frame(
        &self,
        gpu: &egui_wgpu::RenderState,
        model: &mut Rendered,
        selection: usize,
        elapsed: f32,
    ) -> Result<bool> {
        let Some(skin) = &model.skin else {
            return Ok(false);
        };
        let clip = selection.checked_sub(1).map(|index| &self.clips[index]);
        let repeat = selection == 1 || selection == 2;
        let time = clip.map_or(0., |clip| {
            elapsed.min(if repeat {
                f32::INFINITY
            } else {
                clip.duration()
            })
        });
        if model.sampled != Some((selection, time)) {
            let sampled = clip
                .map(|clip| {
                    let playback = if repeat {
                        Playback::Loop
                    } else {
                        Playback::Clamp
                    };
                    clip.sample(&self.skeleton, time, playback)
                })
                .transpose()?;
            let pose = sampled.as_ref().unwrap_or(&self.rest);
            self.pipeline
                .dispatch(&gpu.device, &gpu.queue, skin, pose.skinning())?;
            model.sampled = Some((selection, time));
        }
        Ok(clip.is_some_and(|clip| repeat || time < clip.duration()))
    }
}

enum Event {
    Opened(Opened),
    Failed(String),
    Built(u64, Result<Box<Rendered>>),
}

pub(super) struct CharacterApp {
    gpu: egui_wgpu::RenderState,
    renderer: Arc<PreviewRenderer>,
    camera: OrbitCamera,
    target: Option<(RenderTarget, egui::TextureId)>,
    commands: mpsc::Sender<(u64, Edits)>,
    events: mpsc::Receiver<Event>,
    opened: Option<Opened>,
    model: Option<Box<Rendered>>,
    motion: Option<Arc<DemoMotion>>,
    motion_choice: usize,
    motion_start: f64,
    revision: u64,
    loading: bool,
    status: String,
}

impl CharacterApp {
    pub(super) fn new(
        cc: &eframe::CreationContext<'_>,
        preset: String,
        budget_mib: usize,
    ) -> Result<Self> {
        let gpu = cc
            .wgpu_render_state
            .clone()
            .context("wgpu is unavailable")?;
        let renderer = Arc::new(PreviewRenderer::new(&gpu.device, &gpu.queue));
        let motion = preset
            .starts_with("demo:")
            .then(|| DemoMotion::new(&gpu.device).map(Arc::new))
            .transpose()?;
        let worker_motion = motion.clone();
        let (commands, requests) = mpsc::channel();
        let (events, received) = mpsc::channel();
        let (context, worker_gpu, worker_renderer) =
            (cc.egui_ctx.clone(), gpu.clone(), renderer.clone());
        thread::Builder::new()
            .name("character-preview".into())
            .spawn(move || {
                let notify = |event| {
                    let result = events.send(event);
                    context.request_repaint();
                    result.is_ok()
                };
                match Session::open(&preset, budget_mib, &worker_gpu.device, worker_motion) {
                    Ok((session, opened)) => {
                        if notify(Event::Opened(opened)) {
                            session.run(requests, &worker_gpu, &worker_renderer, &notify);
                        }
                    }
                    Err(error) => {
                        notify(Event::Failed(format!("{error:#}")));
                    }
                }
            })?;
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        Ok(Self {
            gpu,
            renderer,
            commands,
            events: received,
            camera: OrbitCamera::default(),
            target: None,
            opened: None,
            model: None,
            motion,
            motion_choice: 0,
            motion_start: 0.,
            revision: 0,
            loading: true,
            status: "Opening character…".into(),
        })
    }

    fn request(&mut self) {
        if let Some(opened) = &self.opened {
            self.revision += 1;
            self.loading = self
                .commands
                .send((self.revision, opened.edit.clone()))
                .is_ok();
            self.status = if self.loading {
                "Updating preview…"
            } else {
                "Character worker stopped"
            }
            .into();
        }
    }

    fn receive(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Opened(opened) => {
                    self.opened = Some(opened);
                    self.request();
                }
                Event::Failed(reason) => {
                    self.loading = false;
                    self.status = reason;
                }
                Event::Built(revision, result) if self.revision == revision => {
                    self.loading = false;
                    match result {
                        Ok(model) => {
                            self.status = "Preview ready".into();
                            self.model = Some(model);
                        }
                        Err(error) => self.status = format!("{error:#}"),
                    }
                }
                Event::Built(_, _) => {}
            }
        }
    }
}

impl eframe::App for CharacterApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.receive();
        egui::Panel::top("character-title")
            .resizable(false)
            .frame(viewer::panel_frame())
            .show(ui, |ui| {
                if viewer::header_for(ui, "Character viewer", self.model.is_some()) {
                    self.camera = OrbitCamera::default();
                }
            });
        egui::Panel::left("character-presets")
            .default_size(230.)
            .size_range(200.0..=315.)
            .frame(viewer::panel_frame())
            .show(ui, |ui| {
                if let Some(opened) = &mut self.opened {
                    let labels = if opened.demo {
                        &demo::PRESETS[..]
                    } else {
                        &[opened.name.as_str()]
                    };
                    if let Some(choice) = panel::presets(ui, labels, opened.edit.preset) {
                        opened.edit = Edits::demo(choice);
                        self.request();
                    }
                }
                ui.add_space(14.);
                ui.collapsing("Package compatibility", |ui| {
                    ui.label("Check installed definitions and outfits with s3inspect.");
                    ui.monospace("s3inspect cas-presets");
                });
            });
        egui::Panel::right("character-controls")
            .default_size(268.)
            .size_range(240.0..=365.)
            .frame(viewer::panel_frame())
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if let Some(opened) = &mut self.opened {
                        if panel::edit(
                            ui,
                            panel::Controls {
                                outfit: opened
                                    .demo
                                    .then_some((&demo::OUTFITS, &mut opened.edit.outfit)),
                                weights: &mut opened.edit.weights,
                                makeup: opened.makeup.then_some(&mut opened.edit.makeup),
                            },
                        ) {
                            self.request();
                        }
                    }
                    if self.motion.is_some() {
                        let old = self.motion_choice;
                        egui::ComboBox::from_label("Motion")
                            .selected_text(MOTIONS[self.motion_choice])
                            .show_ui(ui, |ui| {
                                for (index, label) in MOTIONS.into_iter().enumerate() {
                                    ui.selectable_value(&mut self.motion_choice, index, label);
                                }
                            });
                        if self.motion_choice != old {
                            self.motion_start = ui.input(|input| input.time);
                        }
                    }
                    ui.add_space(16.);
                    if let Some(model) = &self.model {
                        panel::details(
                            ui,
                            &model.parts,
                            &self.status,
                            &model.materials,
                            &model.warnings,
                        );
                        ui.add_space(12.);
                        let stats = model.metrics;
                        viewer::cache_metrics(
                            ui,
                            stats.loads,
                            stats.cache_hits,
                            stats.evictions,
                            stats.resident_bytes,
                            stats.budget_bytes,
                        );
                    } else {
                        ui.label(&self.status);
                    }
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                if let Some(model) = &mut self.model {
                    if let Some(motion) = &self.motion {
                        let elapsed =
                            (ui.input(|input| input.time) - self.motion_start).max(0.) as f32;
                        match motion.frame(&self.gpu, model, self.motion_choice, elapsed) {
                            Ok(true) => ui.ctx().request_repaint(),
                            Ok(false) => {}
                            Err(error) => self.status = format!("{error:#}"),
                        }
                    }
                    super::draw_viewport(
                        ui,
                        &self.gpu,
                        &self.renderer,
                        &mut self.target,
                        &mut self.camera,
                        &model.mesh,
                        false,
                    );
                } else {
                    viewer::viewport_message(ui, &self.status, self.loading);
                }
            });
    }
}

struct Session {
    assets: AssetServer,
    base: Option<CharacterSpec>,
    face_sources: BTreeMap<String, Tgi>,
    makeup: Option<PreparedTexture>,
    compositor: Compositor,
    materials: BTreeMap<(MaterialSlot, bool), Weak<ComposedMaterial>>,
    motion: Option<Arc<DemoMotion>>,
    _demo_files: Option<tempfile::TempDir>,
}

impl Session {
    fn open(
        preset: &str,
        budget: usize,
        device: &wgpu::Device,
        motion: Option<Arc<DemoMotion>>,
    ) -> Result<(Self, Opened)> {
        let (demo_files, package, base, face_sources, makeup, opened) = if let Some(name) =
            preset.strip_prefix("demo:")
        {
            let index = match name {
                "workshop" => 0,
                "field-kit" => 1,
                _ => anyhow::bail!("Unknown demo preset {name}"),
            };
            let (dir, path) = demo::package()?;
            (
                Some(dir),
                path,
                None,
                BTreeMap::new(),
                None,
                Opened {
                    name: demo::PRESETS[index].into(),
                    demo: true,
                    makeup: true,
                    edit: Edits::demo(index),
                },
            )
        } else {
            let path = Path::new(preset);
            let spec = CharacterSpec::from_json(
                &std::fs::read(path).with_context(|| format!("Open preset {}", path.display()))?,
            )?;
            let face_sources = face_sources(&path.with_extension("morphs.json"))?;
            let makeup = optional(&path.with_extension("makeup.dds"))?
                .map(|bytes| {
                    prepare_texture(
                        &bytes,
                        device
                            .features()
                            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
                    )
                })
                .transpose()?;
            let opened = Opened {
                name: path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into(),
                demo: false,
                makeup: makeup.is_some(),
                edit: Edits {
                    preset: 0,
                    outfit: 0,
                    weights: spec
                        .morphs
                        .iter()
                        .map(|(name, &value)| (name.clone(), value))
                        .collect(),
                    makeup: makeup.is_some(),
                },
            };
            (
                None,
                path.with_extension("package"),
                Some(spec),
                face_sources,
                makeup,
                opened,
            )
        };
        ensure!(
            package.is_file(),
            "Missing character package {}",
            package.display()
        );
        let bytes = budget
            .checked_mul(1024 * 1024)
            .context("character budget is too large")?;
        let vfs = Vfs::new(vec![Source::new(package, 0)])?;
        let mut assets = AssetServer::new(vfs, 2, bytes / 2)?;
        assembly::register(&mut assets)?;
        Ok((
            Self {
                assets,
                base,
                face_sources,
                makeup,
                compositor: Compositor::new(device, bytes - bytes / 2),
                materials: BTreeMap::new(),
                motion,
                _demo_files: demo_files,
            },
            opened,
        ))
    }

    fn run(
        mut self,
        inbox: mpsc::Receiver<(u64, Edits)>,
        gpu: &egui_wgpu::RenderState,
        renderer: &PreviewRenderer,
        notify: &impl Fn(Event) -> bool,
    ) {
        let mut next = inbox.recv().ok();
        while let Some((revision, edit)) = next.take() {
            let (revision, edit) = inbox.try_iter().last().unwrap_or((revision, edit));
            let setup = self.spec(&edit).and_then(|spec| {
                let request = assembly::request(&self.assets, &spec, 0)?;
                Ok((spec, request))
            });
            let (spec, request) = match setup {
                Ok(pair) => pair,
                Err(error) => {
                    if !notify(Event::Built(revision, Err(error))) {
                        return;
                    }
                    next = inbox.recv().ok();
                    continue;
                }
            };
            loop {
                match inbox.try_recv() {
                    Ok(pending) => {
                        next = Some(pending);
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => return,
                    Err(mpsc::TryRecvError::Empty) => {}
                }
                if let Some(scene) = request.scene() {
                    let result = self
                        .build(gpu, renderer, &scene, &spec, edit.makeup)
                        .map(Box::new);
                    if !notify(Event::Built(revision, result)) {
                        return;
                    }
                    next = inbox.recv().ok();
                    break;
                }
                match inbox.recv_timeout(Duration::from_millis(8)) {
                    Ok(pending) => {
                        next = Some(pending);
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        }
    }

    fn spec(&self, edit: &Edits) -> Result<CharacterSpec> {
        match &self.base {
            Some(base) => {
                CharacterSpec::new(base.parts.clone(), edit.weights.iter().cloned().collect())
            }
            None => demo::Controls {
                preset: edit.preset,
                outfit: edit.outfit,
                weights: [edit.weights[0].1, edit.weights[1].1],
                makeup: edit.makeup,
            }
            .spec(),
        }
    }

    fn build(
        &mut self,
        gpu: &egui_wgpu::RenderState,
        renderer: &PreviewRenderer,
        scene: &assembly::CharacterScene,
        spec: &CharacterSpec,
        makeup: bool,
    ) -> Result<Rendered> {
        let mut warnings = scene
            .issues
            .iter()
            .map(assembly_message)
            .collect::<Vec<_>>();
        let demo = self.base.is_none();
        let mut bindings = if demo {
            demo::bindings()
        } else {
            body_bindings()
        };
        if let Some(part) = scene
            .parts
            .iter()
            .find(|part| part.category == casp::Category(3))
        {
            for (name, &source) in &self.face_sources {
                bindings.insert(
                    name.clone(),
                    Binding::Resource {
                        part: part.key,
                        source,
                    },
                );
            }
        }
        let deformed = morphs::deform(self.assets.vfs(), scene, spec, &bindings)?;
        warnings.extend(
            deformed
                .issues
                .iter()
                .filter(|issue| !matches!(issue.problem, morphs::MorphProblem::NoDelta { .. }))
                .map(|issue| format!("{} · {:?}", issue.control, issue.problem)),
        );
        let mut mesh = Mesh::default();
        let mut influences = Vec::new();
        let mut slots = Vec::new();
        let mut maps = BTreeMap::new();
        let mut parts = Vec::new();
        for part in &scene.parts {
            let name = if demo {
                demo::label(part.key).unwrap_or("Part").to_owned()
            } else {
                format!(
                    "{} · {:016X}",
                    part.category.name().unwrap_or("Part"),
                    part.key.instance
                )
            };
            parts.push(name.clone());
            let slot = MaterialSlot {
                part: part.key,
                variant: part.material_variant,
                map: Map::Color,
            };
            let makeup = makeup && part.category == casp::Category(3);
            match self.color_map(gpu, part, slot, makeup) {
                Ok(Some(map)) => {
                    maps.insert(slot, map);
                }
                Ok(None) => warnings.push(format!("{name} uses the neutral material")),
                Err(error) => warnings.push(format!("{name} material · {error:#}")),
            }
            for layer in deformed.meshes.iter().filter(|mesh| mesh.part == part.key) {
                if let Some(motion) = &self.motion {
                    let weights = motion
                        .influences
                        .get(&part.key)
                        .context("missing mannequin weights")?;
                    ensure!(
                        weights.len() == layer.positions.len(),
                        "mannequin weights do not match geometry"
                    );
                    influences.extend_from_slice(weights);
                }
                let base = u32::try_from(mesh.positions.len())?;
                let start = mesh.indices.len();
                mesh.positions.extend(layer.positions.iter().copied());
                mesh.normals.extend((0..layer.positions.len()).map(|index| {
                    layer
                        .normals
                        .as_ref()
                        .map_or([0., 1., 0.], |normals| normals[index])
                }));
                mesh.uvs.extend((0..layer.positions.len()).map(|index| {
                    layer
                        .source
                        .uv_channels
                        .first()
                        .map_or([0.; 2], |uv| uv[index])
                }));
                for &index in &layer.source.indices {
                    mesh.indices.push(
                        base.checked_add(index)
                            .context("character vertex index overflow")?,
                    );
                }
                mesh.parts.push(MeshPart {
                    name: 0,
                    indices: start..mesh.indices.len(),
                    flags: 0,
                    materials: Vec::new(),
                    textures: Vec::new(),
                });
                slots.push(slot);
            }
        }
        ensure!(
            !mesh.indices.is_empty(),
            "No drawable parts. {}",
            warnings.join(" · ")
        );
        if !scene.usable {
            warnings.insert(0, "Required geometry is incomplete".into());
        }
        if !scene
            .parts
            .iter()
            .any(|part| part.category == casp::Category(1))
        {
            warnings.push("Hair is optional and absent".into());
        }
        let prepared = prepare_mesh(&mesh)?;
        let count = maps.len();
        let (materials, draws) = renderer.bind_character_colors(
            &gpu.device,
            &maps.into_values().collect::<Vec<_>>(),
            &slots,
        )?;
        let (mesh, skin) = if let Some(motion) = &self.motion {
            let (mesh, skin) = motion.pipeline.upload(
                &gpu.device,
                renderer,
                &prepared,
                (&materials, &draws),
                &influences,
                motion.skeleton.joints().len(),
            )?;
            (mesh, Some(skin))
        } else {
            (
                renderer.upload(&gpu.device, &prepared, &materials, &draws)?,
                None,
            )
        };
        let materials = format!("{count} color maps");
        Ok(Rendered {
            mesh,
            skin,
            sampled: None,
            parts,
            warnings,
            materials,
            metrics: self.assets.metrics(),
        })
    }

    fn color_map(
        &mut self,
        gpu: &egui_wgpu::RenderState,
        part: &assembly::ScenePart,
        slot: MaterialSlot,
        makeup: bool,
    ) -> Result<Option<Arc<ComposedMaterial>>> {
        if let Some(color) = self.materials.get(&(slot, makeup)).and_then(Weak::upgrade) {
            return Ok(Some(color));
        }
        let base = if self.base.is_none() {
            demo::texture(part.key)
        } else {
            let key = part
                .material_links()
                .iter()
                .find_map(|link| {
                    (link.role == casp::Role::Diffuse)
                        .then_some(link.target)
                        .flatten()
                        .filter(|key| key.type_id == types::DDS)
                })
                .or_else(|| {
                    part.meshes().find_map(|mesh| {
                        mesh.material
                            .as_ref()?
                            .textures
                            .iter()
                            .find(|binding| {
                                binding.parameter == rcol::DIFFUSE_MAP
                                    && binding.texture.type_id == types::DDS
                            })
                            .map(|binding| binding.texture)
                    })
                });
            let Some(key) = key else { return Ok(None) };
            let resource = self
                .assets
                .vfs()
                .get(&key)
                .with_context(|| format!("Missing DDS {key}"))?;
            let bytes = self.assets.vfs().read(&resource)?;
            prepare_texture(
                &bytes,
                gpu.device
                    .features()
                    .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
            )?
        };
        let demo_makeup = (self.base.is_none() && makeup)
            .then(|| demo::makeup(part.key))
            .flatten();
        let overlay = if !makeup {
            None
        } else {
            demo_makeup.as_ref().or(self.makeup.as_ref())
        };
        let layers = [Layer {
            image: overlay,
            mask: None,
            opacity: 1.,
        }];
        let color = Arc::new(self.compositor.compose(
            &gpu.device,
            &gpu.queue,
            &Recipe {
                slot,
                base: &base,
                layers: &layers,
            },
        )?);
        self.materials
            .insert((slot, makeup), Arc::downgrade(&color));
        Ok(Some(color))
    }
}

fn assembly_message(issue: &assembly::AssemblyIssue) -> String {
    use assembly::AssemblyIssue::*;
    match issue {
        PartUnavailable { part, reason } => {
            format!("Part {:016X} unavailable · {reason}", part.instance)
        }
        ResourceUnavailable {
            part,
            resource,
            reason,
        } => format!("Part {:016X} · {resource} · {reason}", part.instance),
        UnsupportedCategory { part, category } => format!(
            "Part {:016X} has unsupported category {}",
            part.instance, category.0
        ),
        Conflict { part, selected } => format!(
            "Part {:016X} replaced by {:016X}",
            part.instance, selected.instance
        ),
        LodFallback {
            part,
            requested,
            selected,
        } => format!(
            "Part {:016X} · requested LOD {requested}, used {selected:?}",
            part.instance
        ),
        MaterialFallback { part, requested } => format!(
            "Part {:016X} · variant {requested} missing, using default",
            part.instance
        ),
        MissingRequired { category } => {
            format!("Missing {}", category.name().unwrap_or("required part"))
        }
    }
}

fn optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("Read {}", path.display())),
    }
}

fn face_sources(path: &Path) -> Result<BTreeMap<String, Tgi>> {
    let Some(bytes) = optional(path)? else {
        return Ok(BTreeMap::new());
    };
    let keys: BTreeMap<String, String> =
        serde_json::from_slice(&bytes).with_context(|| format!("Read {}", path.display()))?;
    keys.into_iter()
        .map(|(name, key)| Ok((name, key.parse()?)))
        .collect()
}

fn body_bindings() -> BTreeMap<String, Binding> {
    [
        ("body_fat", casp::Role::Fat),
        ("body_fit", casp::Role::Fit),
        ("body_thin", casp::Role::Thin),
        ("body_special", casp::Role::Special),
    ]
    .into_iter()
    .map(|(name, role)| (name.to_owned(), Binding::PartRole(role)))
    .collect()
}
