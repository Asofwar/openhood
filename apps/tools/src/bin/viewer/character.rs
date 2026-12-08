use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Weak},
    thread,
    time::Duration,
};

use anyhow::{ensure, Context, Result};
use eframe::{egui, egui_wgpu};
use oh_assets::{
    character_assembly as assembly,
    game_character::{self, EyeTint, FaceLayer, GameCharacter, Hair},
    morphs::MorphProblem,
    AssetServer, Metrics,
};
use oh_dbpf::Tgi;
use oh_formats::{
    casp,
    character_materials::{Complate, PatternColor, SkinRegion, Tone},
    rcol::{self, Mesh, MeshPart},
    types,
};
use oh_render::{
    character_material::{
        apply_animal_body, apply_eye_mask, apply_face_detail, apply_face_tint, apply_hair,
        apply_hat, paint_pelt, prepare_fabric, prepare_skin_tone, prepare_solid_eye,
        ComposedMaterial, Compositor, Fabric, FabricColor, Layer, Map, Marking, MaterialSlot,
        PeltLayer, Recipe,
    },
    preview::{
        prepare_mesh, prepare_texture, wgpu, GpuMesh, OrbitCamera, PreparedTexture,
        PreviewRenderer, RenderTarget, SkinningPipeline,
    },
};
use oh_tools::animation_data;
use oh_ui::{character as panel, viewer};
use oh_vfs::{GameInstall, Vfs};

struct Opened {
    labels: Vec<String>,
    selected: usize,
}

struct Rendered {
    mesh: GpuMesh,
    parts: Vec<String>,
    warnings: Vec<String>,
    materials: String,
    metrics: Metrics,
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
    commands: mpsc::Sender<(u64, usize)>,
    events: mpsc::Receiver<Event>,
    opened: Option<Opened>,
    model: Option<Box<Rendered>>,
    revision: u64,
    loading: bool,
    status: String,
}

impl CharacterApp {
    pub(super) fn new(
        cc: &eframe::CreationContext<'_>,
        preset: Tgi,
        game_dir: Option<PathBuf>,
        user_dir: Option<PathBuf>,
        budget_mib: usize,
    ) -> Result<Self> {
        let gpu = cc
            .wgpu_render_state
            .clone()
            .context("wgpu is unavailable")?;
        let renderer = Arc::new(PreviewRenderer::new(&gpu.device, &gpu.queue));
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
                match Session::open(
                    preset,
                    game_dir,
                    user_dir.as_deref(),
                    budget_mib,
                    &worker_gpu.device,
                ) {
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
            revision: 0,
            loading: true,
            status: "Opening character…".into(),
        })
    }

    fn request(&mut self) {
        if let Some(opened) = &self.opened {
            self.revision += 1;
            self.loading = self.commands.send((self.revision, opened.selected)).is_ok();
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
                            self.status = "Partial appearance".into();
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
                    let labels: Vec<_> = opened.labels.iter().map(String::as_str).collect();
                    let choice = egui::ScrollArea::vertical()
                        .show(ui, |ui| panel::presets(ui, &labels, opened.selected))
                        .inner;
                    if let Some(choice) = choice {
                        opened.selected = choice;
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
                if let Some(model) = &self.model {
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
    installed: Vec<Tgi>,
    compositor: Compositor,
    skinning: Result<SkinningPipeline>,
    materials: BTreeMap<(MaterialSlot, Tgi), Weak<ComposedMaterial>>,
}

struct SurfaceInputs<'a> {
    tone: Option<&'a Tone>,
    coat: Option<&'a PreparedTexture>,
    skin: BTreeMap<SkinRegion, PreparedTexture>,
}

impl Session {
    fn open(
        key: Tgi,
        game_dir: Option<PathBuf>,
        user_dir: Option<&Path>,
        budget: usize,
        device: &wgpu::Device,
    ) -> Result<(Self, Opened)> {
        ensure!(
            matches!(key.type_id, types::SIME | types::SIMO),
            "expected a SIME or SIMO TGI"
        );
        let game_dir = game_dir
            .or_else(|| std::env::var_os("OPENHOOD_GAME_DIR").map(PathBuf::from))
            .context("provide GAME_DIR or set OPENHOOD_GAME_DIR")?;
        let install = GameInstall::discover_with_user_content(&game_dir, user_dir)?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        ensure!(vfs.get(&key).is_some(), "missing character preset {key}");
        let mut installed: Vec<_> = vfs.iter_type(types::SIME).map(|row| row.tgi()).collect();
        if key.type_id == types::SIMO {
            installed.insert(0, key);
        }
        let selection = installed
            .iter()
            .position(|preset| *preset == key)
            .context("missing installed preset selection")?;
        let labels = installed.iter().map(ToString::to_string).collect();
        let bytes = budget
            .checked_mul(1024 * 1024)
            .context("character budget is too large")?;
        let mut assets = AssetServer::new(vfs, 2, bytes / 2)?;
        assembly::register(&mut assets)?;
        let opened = Opened {
            labels,
            selected: selection,
        };
        Ok((
            Self {
                assets,
                installed,
                compositor: Compositor::new(device, bytes - bytes / 2),
                skinning: SkinningPipeline::new(device),
                materials: BTreeMap::new(),
            },
            opened,
        ))
    }

    fn run(
        mut self,
        inbox: mpsc::Receiver<(u64, usize)>,
        gpu: &egui_wgpu::RenderState,
        renderer: &PreviewRenderer,
        notify: &impl Fn(Event) -> bool,
    ) {
        let mut next = inbox.recv().ok();
        while let Some((revision, index)) = next.take() {
            let (revision, index) = inbox.try_iter().last().unwrap_or((revision, index));
            let setup = self.prepare(index);
            let (game, request) = match setup {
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
                    let result = self.build(gpu, renderer, &scene, &game).map(Box::new);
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

    fn prepare(&self, index: usize) -> Result<(GameCharacter, assembly::CharacterRequest)> {
        let key = *self
            .installed
            .get(index)
            .context("missing installed preset selection")?;
        let game = game_character::load(self.assets.vfs(), key)?;
        let request = assembly::request_installed(&self.assets, &game.spec)?;
        Ok((game, request))
    }
    fn build(
        &mut self,
        gpu: &egui_wgpu::RenderState,
        renderer: &PreviewRenderer,
        scene: &assembly::CharacterScene,
        game: &GameCharacter,
    ) -> Result<Rendered> {
        let mut warnings = scene
            .issues
            .iter()
            .map(assembly_message)
            .collect::<Vec<_>>();
        let deformed = game.deform(self.assets.vfs(), scene)?;
        let bone_morphs = game.bone_morphs(self.assets.vfs());
        warnings.extend(
            deformed
                .issues
                .iter()
                .chain(&bone_morphs.issues)
                .filter(|issue| !matches!(issue.problem, MorphProblem::NoDelta { .. }))
                .map(|issue| format!("{} · {:?}", issue.control, issue.problem)),
        );
        let mut posed = None;
        if !bone_morphs.adjustments.is_empty() {
            let evaluate = || -> Result<_> {
                let key = game.rig_key().context("no rig for outfit")?;
                let skeleton = animation_data::load_skeleton(self.assets.vfs(), key)?;
                let pose = skeleton.bone_morph_pose(
                    bone_morphs
                        .adjustments
                        .iter()
                        .map(|row| (&row.delta, row.weight)),
                )?;
                Ok((skeleton, pose))
            };
            match evaluate() {
                Ok(result) => posed = Some(result),
                Err(error) => warnings.push(format!("Bone morphs · {error:#}")),
            }
        }
        warnings.insert(0, "Some appearance operations are unsupported".into());
        let tone = match game.skin_tone(self.assets.vfs()) {
            Ok(tone) => tone,
            Err(error) => {
                warnings.push(format!("Skin tone · {error:#}"));
                None
            }
        };
        let coat = match self.prepare_pelt(game, &mut warnings) {
            Ok(coat) => coat,
            Err(error) => {
                warnings.push(format!("Coat · {error:#}"));
                None
            }
        };
        let mut surface = SurfaceInputs {
            tone: tone.as_ref(),
            coat: coat.as_ref(),
            skin: BTreeMap::new(),
        };
        let missing = game
            .outfit
            .parts
            .iter()
            .flat_map(|slot| slot.material_pairs.iter().flatten().flatten())
            .filter(|key| self.assets.vfs().get(key).is_none())
            .count();
        if missing > 0 {
            warnings.push(format!("{missing} outfit material references unavailable"));
        }
        if !game.material_issues.is_empty() {
            warnings.push(format!(
                "{} outfit material presets could not be matched to parts",
                game.material_issues.len()
            ));
        }
        let mut mesh = Mesh::default();
        let mut influences = Vec::new();
        let mut slots = Vec::new();
        let mut maps = BTreeMap::new();
        let mut parts = Vec::new();
        for part in &scene.parts {
            let name = format!(
                "{} · {:016X}",
                part.category.name().unwrap_or("Part"),
                part.key.instance
            );
            parts.push(name.clone());
            if matches!(part.category.0, 23 | 53 | 54) && part.meshes().next().is_none() {
                continue;
            }
            let slot = MaterialSlot {
                part: part.key,
                variant: part.material_variant,
                map: Map::Color,
            };
            match self.color_map(gpu, part, slot, game, &mut surface) {
                Ok(Some(map)) => {
                    maps.insert(slot, map);
                }
                Ok(None) => warnings.push(format!("{name} uses the neutral material")),
                Err(error) => warnings.push(format!("{name} material · {error:#}")),
            }
            for layer in deformed.meshes.iter().filter(|mesh| mesh.part == part.key) {
                if let Some((skeleton, _)) = &posed {
                    if let Err(error) =
                        animation_data::append_influences(&mut influences, layer.source, skeleton)
                    {
                        warnings.push(format!("Bone morphs · {error:#}"));
                        posed = None;
                    }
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
        let prepared = prepare_mesh(&mesh)?;
        let count = maps.len();
        let (materials, draws) = renderer.bind_character_colors(
            &gpu.device,
            &maps.into_values().collect::<Vec<_>>(),
            &slots,
        )?;
        let mut used_bone_pose = false;
        let mesh = if let Some((skeleton, pose)) = posed {
            let skin = || -> Result<GpuMesh> {
                let pipeline = self
                    .skinning
                    .as_ref()
                    .map_err(|error| anyhow::anyhow!("{error:#}"))?;
                let (mesh, skin) = pipeline.upload(
                    &gpu.device,
                    renderer,
                    &prepared,
                    (&materials, &draws),
                    &influences,
                    skeleton.joints().len(),
                )?;
                pipeline.dispatch(&gpu.device, &gpu.queue, &skin, pose.skinning())?;
                Ok(mesh)
            };
            match skin() {
                Ok(mesh) => {
                    used_bone_pose = true;
                    mesh
                }
                Err(error) => {
                    warnings.push(format!("Bone morphs · {error:#}"));
                    renderer.upload(&gpu.device, &prepared, &materials, &draws)?
                }
            }
        } else {
            renderer.upload(&gpu.device, &prepared, &materials, &draws)?
        };
        let materials = if used_bone_pose {
            format!("{count} color maps · Bone pose applied")
        } else {
            format!("{count} color maps")
        };
        Ok(Rendered {
            mesh,
            parts,
            warnings,
            materials,
            metrics: self.assets.metrics(),
        })
    }

    fn prepare_pelt(
        &self,
        game: &GameCharacter,
        warnings: &mut Vec<String>,
    ) -> Result<Option<PreparedTexture>> {
        let coat = game.pet_coat(self.assets.vfs())?;
        if !coat.unavailable.is_empty() {
            warnings.push(format!(
                "{} coat layers unavailable",
                coat.unavailable.len()
            ));
        }
        if coat.layers.is_empty() {
            return Ok(None);
        }
        let keys = coat
            .layers
            .iter()
            .flat_map(|layer| {
                [
                    Some(layer.mask),
                    layer.marking.map(|marking| marking.border),
                ]
                .into_iter()
                .flatten()
            })
            .collect::<BTreeSet<_>>();
        let images = keys
            .into_iter()
            .map(|key| Ok((key, self.read_texture_format(key, false)?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let layers: Vec<_> = coat
            .layers
            .iter()
            .map(|layer| PeltLayer {
                mask: &images[&layer.mask],
                colors: layer.colors,
                opacity: layer.opacity,
                marking: layer.marking.map(|placement| Marking {
                    border: &images[&placement.border],
                    center: placement.center,
                    scale: placement.scale,
                    rotation: placement.rotation,
                }),
            })
            .collect();
        Ok(Some(paint_pelt(&layers)?))
    }

    fn color_map(
        &mut self,
        gpu: &egui_wgpu::RenderState,
        part: &assembly::ScenePart,
        slot: MaterialSlot,
        game: &GameCharacter,
        surface: &mut SurfaceInputs<'_>,
    ) -> Result<Option<Arc<ComposedMaterial>>> {
        let cache_key = (slot, game.outfit_key);
        if let Some(color) = self.materials.get(&cache_key).and_then(Weak::upgrade) {
            return Ok(Some(color));
        }
        if let Some(tone) = surface.tone {
            if let Some(color) = self.skin_color(gpu, game, tone, part, slot, &mut surface.skin)? {
                let color = Arc::new(color);
                self.materials.insert(cache_key, Arc::downgrade(&color));
                return Ok(Some(color));
            }
        }
        let preset = game
            .materials
            .get(&part.key)
            .and_then(|presets| presets.first());
        let base = match game.human_hair(self.assets.vfs(), part.key) {
            Some(hair) => {
                let mut base = self.prepare_hair(&hair)?;
                if let Some(preset) = preset {
                    if let Some(hat) = self.clothing_fabric(preset)? {
                        apply_hat(&mut base, &hat)?;
                    }
                }
                Some(base)
            }
            None if game.outfit.appearance.species == Some(0x100) => preset
                .map(|preset| self.clothing_fabric(preset))
                .transpose()?
                .flatten(),
            None => self.pet_surface(game, part, surface.coat)?,
        };
        if let Some(base) = base {
            let color = Arc::new(self.compositor.compose(
                &gpu.device,
                &gpu.queue,
                &Recipe {
                    slot,
                    base: &base,
                    layers: &[],
                },
            )?);
            self.materials.insert(cache_key, Arc::downgrade(&color));
            return Ok(Some(color));
        }
        let base_key = preset.and_then(|preset| {
            ["Diffuse Map", "Multiplier", "Face Diffuse Map"]
                .into_iter()
                .find_map(|name| preset.texture(name).filter(|key| key.type_id == types::DDS))
        });
        let overlay_key = preset
            .and_then(|preset| {
                preset
                    .texture("Overlay")
                    .filter(|key| key.type_id == types::DDS)
            })
            .filter(|key| Some(*key) != base_key && base_key.is_some());
        let key = base_key.or_else(|| {
            part.material_links()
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
                })
        });
        let Some(key) = key else { return Ok(None) };
        let base = self.read_texture(gpu, key)?;
        let overlay = overlay_key
            .map(|key| self.read_texture(gpu, key))
            .transpose()?;
        let layers = [Layer {
            image: overlay.as_ref(),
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
        self.materials.insert(cache_key, Arc::downgrade(&color));
        Ok(Some(color))
    }

    fn pet_surface(
        &self,
        game: &GameCharacter,
        part: &assembly::ScenePart,
        coat: Option<&PreparedTexture>,
    ) -> Result<Option<PreparedTexture>> {
        let vfs = self.assets.vfs();
        let read = |key| self.read_texture_format(key, false);
        if matches!(part.category.0, 48..=50 | 55) {
            if let Some(hair) = game.animal_hair(vfs, part.key) {
                return Ok(Some(self.prepare_hair(&hair)?));
            }
        }
        if let Some(coat) = coat {
            if matches!(part.category.0, 47..=49) {
                if let Some(body) = game.animal_body(vfs, part.key)? {
                    let overlay = body.overlay.map(read).transpose()?;
                    let mut color =
                        apply_animal_body(coat, &read(body.multiplier)?, overlay.as_ref())?;
                    if part.category.0 == 47 {
                        for eye in game.eye_paints(vfs)? {
                            if let EyeTint::Masked {
                                mask,
                                colors,
                                opacity,
                            } = eye.tint
                            {
                                apply_eye_mask(
                                    &mut color,
                                    &read(eye.overlay)?,
                                    &read(mask)?,
                                    colors,
                                    opacity,
                                )?;
                            }
                        }
                    }
                    return Ok(Some(color));
                }
            }
        }
        Ok(None)
    }

    fn skin_color(
        &self,
        gpu: &egui_wgpu::RenderState,
        game: &GameCharacter,
        tone: &Tone,
        part: &assembly::ScenePart,
        slot: MaterialSlot,
        composed_skin: &mut BTreeMap<SkinRegion, PreparedTexture>,
    ) -> Result<Option<ComposedMaterial>> {
        // Human skin UVs share the Body atlas between clothes, shoes and base body.
        // Pet markings use a different pipeline.
        let look = &game.outfit.appearance;
        let Some(position) = look
            .skin_tone_position
            .filter(|_| look.species == Some(0x10000))
        else {
            return Ok(None);
        };
        let region = match part.category.0 {
            2 => SkinRegion::Scalp,
            3 => SkinRegion::Face,
            4..=7 => SkinRegion::Body,
            _ => return Ok(None),
        };
        let base = match composed_skin.entry(region) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let maps = tone
                    .maps_for(region, look.age, look.gender, 0x10000)
                    .with_context(|| format!("missing {region:?} skin textures"))?;
                let light = maps.keys[2].context("missing light skin detail")?;
                let dark = maps.keys[1].context("missing dark skin detail")?;
                let read = |key| self.read_texture_format(key, false);
                let ramp = read(tone.ramp.context("missing skin tone ramp")?)?;
                let dark = (position > 0. && light != dark)
                    .then(|| read(dark))
                    .transpose()?;
                let overlay = maps.keys[4]
                    .filter(|key| key.type_id == types::DDS)
                    .map(read)
                    .transpose()?;
                let mut base = prepare_skin_tone(
                    &ramp,
                    &read(light)?,
                    dark.as_ref(),
                    overlay.as_ref(),
                    position,
                )?;
                if region == SkinRegion::Face {
                    self.paint_face(game, &mut base)?;
                }
                entry.insert(base)
            }
        };
        let preset = game
            .materials
            .get(&part.key)
            .and_then(|presets| presets.first());
        let fabric = preset
            .map(|preset| self.clothing_fabric(preset))
            .transpose()?
            .flatten();
        let overlays = ["Multiplier", "Overlay"]
            .into_iter()
            .filter(|_| fabric.is_none())
            .map(|name| {
                preset
                    .and_then(|preset| preset.texture(name))
                    .filter(|key| key.type_id == types::DDS)
                    .map(|key| self.read_texture(gpu, key))
                    .transpose()
            })
            .collect::<Result<Vec<_>>>()?;
        let hair = if region == SkinRegion::Scalp {
            game.scalp_hair(self.assets.vfs())
                .map(|hair| self.prepare_hair(&hair))
                .collect::<Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        let layers = overlays
            .iter()
            .map(|image| Layer {
                image: image.as_ref(),
                mask: None,
                opacity: 1.,
            })
            .chain(fabric.as_ref().map(|image| Layer {
                image: Some(image),
                mask: None,
                opacity: 1.,
            }))
            .chain(hair.iter().map(|image| Layer {
                image: Some(image),
                mask: None,
                opacity: 1.,
            }))
            .collect::<Vec<_>>();
        Ok(Some(self.compositor.compose(
            &gpu.device,
            &gpu.queue,
            &Recipe {
                slot,
                base,
                layers: &layers,
            },
        )?))
    }

    fn paint_face(&self, game: &GameCharacter, base: &mut PreparedTexture) -> Result<()> {
        let read = |key| self.read_texture_format(key, false);
        for layer in game.face_layers(self.assets.vfs())? {
            match layer {
                FaceLayer::Hair(hair) => apply_face_detail(base, &self.prepare_hair(&hair)?)?,
                FaceLayer::Tint {
                    overlay,
                    color,
                    opacity,
                } => {
                    apply_face_tint(base, &read(overlay)?, color, opacity)?;
                }
                FaceLayer::Overlay(paint) => {
                    let overlay = read(paint.overlay)?;
                    match paint.tint {
                        EyeTint::Solid(color) => {
                            apply_face_detail(base, &prepare_solid_eye(&overlay, color)?)?;
                        }
                        EyeTint::Masked {
                            mask,
                            opacity,
                            colors,
                        } => {
                            apply_eye_mask(base, &overlay, &read(mask)?, colors, opacity)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn clothing_fabric(&self, material: &Complate) -> Result<Option<PreparedTexture>> {
        let Some(clothing) = game_character::clothing(self.assets.vfs(), material)? else {
            return Ok(None);
        };
        let rgba = |key| self.read_texture_format(key, false);
        let image_keys: BTreeSet<_> = clothing
            .fabrics
            .iter()
            .flatten()
            .flat_map(|fabric| {
                fabric
                    .paint
                    .mask
                    .into_iter()
                    .chain(
                        fabric
                            .paint
                            .layers
                            .iter()
                            .filter_map(|(_, paint)| match paint {
                                PatternColor::Hsv { image, .. } => Some(*image),
                                PatternColor::Solid(_) => None,
                            }),
                    )
            })
            .collect();
        let images = image_keys
            .into_iter()
            .map(|key| Ok((key, rgba(key)?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let layers: [Vec<_>; 4] = std::array::from_fn(|index| {
            clothing.fabrics[index]
                .iter()
                .flat_map(|fabric| &fabric.paint.layers)
                .map(|&(channel, paint)| {
                    let paint = match paint {
                        PatternColor::Solid(rgb) => FabricColor::Solid(rgb),
                        PatternColor::Hsv { image, shift } => FabricColor::Hsv {
                            image: &images[&image],
                            shift,
                        },
                    };
                    (channel, paint)
                })
                .collect()
        });
        let fabrics = std::array::from_fn(|index| {
            clothing.fabrics[index].as_ref().map(|fabric| Fabric {
                base: fabric.paint.base,
                mask: fabric.paint.mask.map(|key| &images[&key]),
                layers: &layers[index],
                tiling: fabric.tiling,
            })
        });
        Ok(Some(prepare_fabric(
            &rgba(clothing.mask)?,
            &rgba(clothing.multiplier)?,
            clothing.overlay.map(rgba).transpose()?.as_ref(),
            &clothing
                .stencils
                .into_iter()
                .map(rgba)
                .collect::<Result<Vec<_>>>()?,
            fabrics,
        )?))
    }

    fn prepare_hair(&self, hair: &Hair) -> Result<PreparedTexture> {
        apply_hair(
            &self.read_texture_format(hair.diffuse, false)?,
            &self.read_texture_format(hair.control, false)?,
            hair.colors,
        )
    }

    fn read_texture(&self, gpu: &egui_wgpu::RenderState, key: Tgi) -> Result<PreparedTexture> {
        self.read_texture_format(
            key,
            gpu.device
                .features()
                .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
        )
    }

    fn read_texture_format(&self, key: Tgi, compressed: bool) -> Result<PreparedTexture> {
        let vfs = self.assets.vfs();
        let resource = vfs
            .get(&key)
            .with_context(|| format!("missing DDS {key}"))?;
        let bytes = vfs.read(&resource)?;
        prepare_texture(&bytes, compressed)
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
