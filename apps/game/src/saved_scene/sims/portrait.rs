//! Sample a requested HUD pose independently of a resident Sim's world animation.
use super::*;
use oh_formats::{audio_tuning::name_hash, morphs, types};
use oh_render::preview::{CameraView, RenderTarget};
use oh_scriptcore::thumbnail_frame::cas_view;
use oh_scriptcore::ui_image_frame::{UiImageKeyV1, UiImageV1, PRIVATE_THUMBNAIL};

#[cfg(test)]
mod tests;

const PETS: u32 = 9 << 27;
const CAMERAS: Tgi = Tgi {
    type_id: 0x1f88_6ead,
    group: 0,
    instance: 0xfc32_fec8_a22c_d8ed,
};

/// Where the camera stands for the pictures of single body parts, by the hash of
/// `thumbnail_`, age, species and part. A table of bone deltas holds the frames.
const PART_VIEWS: Tgi = Tgi {
    type_id: types::BONE_DELTA,
    group: 1,
    instance: 0x1dcc_3c9e,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::saved_scene) struct ModelId {
    pub(in crate::saved_scene) handle: u32,
    pub(in crate::saved_scene) guid: u64,
    pub(in crate::saved_scene) outfit: Tgi,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::saved_scene) struct Request {
    model: ModelId,
    world: u32,
    key: UiImageKeyV1,
    private: Option<u32>,
    age_gender: u32,
    pose: i32,
    camera: i32,
    pub(in crate::saved_scene) extent: [u32; 2],
}

impl Request {
    pub(in crate::saved_scene) fn new(layer: &UiImageV1, models: &[ModelId]) -> Option<Self> {
        if layer.thumbnail_state != 3
            || layer.source.type_id != types::SIMO
            || layer.key.type_id & !3 != 0x0580_a2cc
            || layer.key.instance != layer.source.instance
            || !matches!(layer.camera, 0 | 1)
            || !(matches!(layer.pose, 0..=5) || ghost(layer.pose).is_some())
            || layer.technique != 0
            || layer.material != 0
            || !(layer.geometry == 0 || layer.geometry == name_hash("thumbnail"))
            || layer.extent.iter().any(|n| !(1..=512).contains(n))
            || !matches!(
                layer.age_gender & 0xcf00,
                0 | 0x100 | 0x200 | 0x300 | 0x400 | 0x500 | 0x600 | 0x700
            )
        {
            return None;
        }
        let model = *models.iter().find(|m| {
            m.guid == layer.template
                && m.outfit.type_id == layer.source.type_id
                && m.outfit.group == layer.source.group
                && m.outfit.instance == layer.source.instance
        })?;
        Some(Self {
            model,
            world: layer.world,
            key: layer.key,
            private: (layer.flags & PRIVATE_THUMBNAIL != 0 || layer.live_update != 0)
                .then_some(layer.image),
            age_gender: layer.age_gender,
            pose: layer.pose,
            camera: layer.camera,
            extent: layer.extent,
        })
    }

    fn frame(&self) -> oh_scriptcore::thumbnail_frame::PortraitV1 {
        oh_scriptcore::thumbnail_frame::PortraitV1 {
            outfit: self.model.outfit.into(),
            age_gender: self.age_gender,
            index: self.pose,
            camera: self.camera,
            extent: self.extent,
            ..Default::default()
        }
    }

    pub(in crate::saved_scene) fn model(&self) -> ModelId {
        self.model
    }
}

/// The cameras that show the whole model instead of its head.
fn whole(camera: i32) -> bool {
    matches!(camera, 2 | 3)
}

/// The Sim whose model a HUD image needs, if the window has to render it.
pub(in crate::saved_scene) fn subject(layer: &UiImageV1) -> Option<u64> {
    (layer.thumbnail_state == 3 && layer.source.type_id == types::SIMO && layer.template != 0)
        .then_some(layer.template)
}

/// Past the six moods the index of a thumbnail names the ghost of a death.
fn ghost(index: i32) -> Option<u16> {
    matches!(index, 6..=31).then(|| (index - 5) as u16)
}

/// The scripts draw the pose of a ghost by lot among a few calm ones. This is
/// always the first of them, so that a portrait can be kept and compared.
fn clip(flags: u32, pose: i32, exists: impl Fn(&Tgi) -> bool) -> Result<Tgi> {
    let age = flags & 0x7f;
    let age_prefix = match age {
        1 => "b",
        2 => "p",
        4 => "c",
        _ => "a",
    };
    let species = match flags & 0xcf00 {
        0 | 0x100 => "",
        0x200 => "h",
        0x300 => "c",
        0x400 => "d",
        0x500 if age <= 4 => "d",
        0x500 => "l",
        0x600 => "b",
        0x700 => "r",
        _ => anyhow::bail!("unsupported portrait species"),
    };
    let human = species.is_empty();
    let dead = ghost(pose).is_some();
    let (wanted, fallback) = if human {
        let wanted = match pose {
            0 => "portraitPose_neutral_x",
            1 => "portraitPose_happy_x",
            2 => "portraitPose_sad_x",
            3 => "portraitPose_angry_x",
            4 => "portraitPose_stressed_x",
            5 => "portraitPose_uncomfortable_x",
            _ if dead && age == 2 => "simbin_simPose_01_smile01_x",
            _ if dead => "simbin_simPose_neural01",
            _ => anyhow::bail!("unsupported Sim portrait pose"),
        };
        (wanted, "solo_thumbnailPose_standing_x")
    } else {
        let wanted = match pose {
            0 => "petNeeds_facePose_neutral_x",
            1 => "petNeeds_facePose_happy_x",
            2 | 4 | 5 => "petNeeds_facePose_unhappy_x",
            3 => "petNeeds_facePose_angry_x",
            _ if dead && matches!(flags & 0xcf00, 0x200..=0x500) => "simbin_simPose_neutral01",
            _ if dead => "petNeeds_facePose_neutral_x",
            _ => anyhow::bail!("unsupported pet portrait pose"),
        };
        (wanted, "petNeeds_facePose_neutral_x")
    };
    let key = |suffix: &str| -> Result<Tgi> {
        let name = format!("{age_prefix}{species}_{suffix}");
        Ok(Tgi {
            type_id: types::CLIP,
            group: if human { 0 } else { PETS },
            instance: abi::clip_instance_from_name(&name).context("invalid portrait CLIP name")?,
        })
    };
    if !human || age != 1 {
        let requested = key(wanted)?;
        if exists(&requested) {
            return Ok(requested);
        }
    }
    let key = key(fallback)?;
    ensure!(exists(&key), "portrait clip and fallback unavailable");
    Ok(key)
}

fn camera_section(flags: u32, camera: i32) -> (Tgi, String) {
    let species = match flags & 0xcf00 {
        0x200 => "Horse",
        0x300 => "Cat",
        0x400 => "Dog",
        0x500 => "LittleDog",
        0x600 => "Deer",
        0x700 => "Raccoon",
        _ => return (CAMERAS, "DefaultSimHead".into()),
    };
    let age = if flags & 0x7f == 4 { "Child" } else { "Adult" };
    let bust = if camera == 1 && !matches!(flags & 0xcf00, 0x600 | 0x700) {
        "Bust"
    } else {
        ""
    };
    (
        Tgi {
            group: PETS,
            ..CAMERAS
        },
        format!("{species}{age}Head{bust}"),
    )
}

fn vector<const N: usize>(value: &str) -> Result<[f32; N]> {
    let mut values = value
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .context("invalid camera vector")?
        .split(',');
    let mut result = [0.; N];
    for n in &mut result {
        *n = values
            .next()
            .context("short camera vector")?
            .trim()
            .parse::<f32>()?;
        ensure!(n.is_finite(), "non-finite camera vector");
    }
    ensure!(values.next().is_none(), "long camera vector");
    Ok(result)
}

struct Lens {
    scale: f32,
    direction: Vec3,
    offset: Vec3,
    fov: f32,
    near: [f32; 2],
    far: [f32; 2],
    fit: bool,
}

fn lens(ini: &[u8], section: u32) -> Result<Option<Lens>> {
    let mut active = false;
    let mut found = false;
    let mut scale = 1f32;
    let mut direction = Vec3::NEG_ONE;
    let mut up = Vec3::Y;
    let mut offset = Vec3::ZERO;
    let mut fov = 12f32;
    let mut near = [0.1, 1.0];
    let mut far = [1.1, 1000.0];
    // What a section does not name has the value of the game.
    let mut fit = true;
    for line in std::str::from_utf8(ini)?
        .trim_start_matches('\u{feff}')
        .lines()
    {
        let line = line.split(';').next().unwrap_or_default().trim();
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            active = name_hash(name.trim()) == section;
            found |= active;
        } else if active {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim().to_ascii_lowercase().as_str() {
                "view" => direction = Vec3::from_array(vector(value)?),
                "up" => up = Vec3::from_array(vector(value)?),
                "position" => offset = Vec3::from_array(vector(value)?),
                "fov" => fov = value.parse()?,
                "scalemodifier" => scale = value.parse()?,
                "nearcliprange" => near = vector(value)?,
                "farcliprange" => far = vector(value)?,
                "positionfromscale" => fit = value.eq_ignore_ascii_case("true"),
                "type" => ensure!(
                    value.eq_ignore_ascii_case("perspective"),
                    "unsupported portrait projection"
                ),
                _ => {}
            }
        }
    }
    if !found {
        return Ok(None);
    }
    ensure!(
        scale.is_finite() && scale > 0. && up == Vec3::Y && near[0] <= near[1] && far[0] <= far[1],
        "invalid portrait camera {section}"
    );
    let direction = direction.try_normalize().context("invalid camera view")?;
    let fov = if fov == 0. { 25. } else { fov }.to_radians();
    Ok(Some(Lens {
        scale,
        direction,
        offset,
        fov,
        near,
        far,
        fit,
    }))
}

/// The camera sections of the installation, those of the latest game pack first.
/// A section of a later pack takes the place of the same one before it.
fn camera_files(vfs: &Vfs) -> Result<Vec<Vec<u8>>> {
    vfs.instance_matches(CAMERAS.type_id, CAMERAS.instance)
        .iter()
        .map(|entry| Ok(vfs.read(entry)?.to_vec()))
        .collect()
}

fn installed_lens<F: AsRef<[u8]>>(files: &[F], section: u32) -> Result<Option<Lens>> {
    for file in files {
        if let Some(lens) = lens(file.as_ref(), section)? {
            return Ok(Some(lens));
        }
    }
    Ok(None)
}

/// The keys of the camera of a part, the most exact first: for the age and the
/// kind or the gender, for the age alone, and for any body.
fn part_keys(flags: u32, part: &str) -> [u32; 3] {
    let kind = match (flags & 0xcf00, flags & 0x3000) {
        (0x200, _) => "h",
        (0x300, _) => "c",
        (0x400, _) => "d",
        (0x500, _) => "l",
        (0x600, _) => "b",
        (0x700, _) => "r",
        (0 | 0x100, 0x2000) => "f",
        // A part for both genders asks for the camera of a man.
        (0 | 0x100, 0x1000 | 0x3000) => "m",
        _ => "u",
    };
    let age = match flags & 0x7f {
        old if old & 0x70 != 0 => "a",
        baby if baby & 1 != 0 => "b",
        toddler if toddler & 2 != 0 => "p",
        child if child & 4 != 0 => "c",
        teen if teen & 8 != 0 => "t",
        _ => "u",
    };
    [(age, kind), (age, "u"), ("u", "u")]
        .map(|(age, kind)| name_hash(&format!("thumbnail_{age}{kind}{part}")))
}

/// The camera of a part of the catalogue. The section with its name gives the
/// lens, or else the one that fits any part into the picture. The table of part
/// views then puts the camera to the place made for the part.
fn part_lens<F: AsRef<[u8]>>(files: &[F], views: &[u8], keys: &[u32]) -> Result<Lens> {
    let mut named = None;
    for &key in keys {
        named = installed_lens(files, key)?;
        if named.is_some() {
            break;
        }
    }
    let mut lens = match named {
        Some(lens) => lens,
        None => installed_lens(files, name_hash("DefaultCASPart"))?
            .context("missing camera DefaultCASPart")?,
    };
    let views = morphs::parse_bone_deltas(views)?;
    let view = keys
        .iter()
        .find_map(|&key| views.iter().find(|view| view.hash == key));
    if let Some(view) = view {
        lens.fit = false;
        lens.offset = view.translation.into();
        lens.direction = (Quat::from_array(view.rotation) * Vec3::NEG_Z)
            .try_normalize()
            .context("invalid part view")?;
    }
    Ok(lens)
}

/// The cameras `Body` and `Side`. A person has a section of its own for the
/// body. An animal stands before the camera of the part `All`.
fn whole_lens<F: AsRef<[u8]>>(flags: u32, camera: i32, files: &[F], views: &[u8]) -> Result<Lens> {
    let section = |name: &str| {
        installed_lens(files, name_hash(name))?.with_context(|| format!("missing camera {name}"))
    };
    if camera == 3 {
        ensure!(flags & 0x200 != 0, "no side camera for species {flags:08X}");
        let age = if flags & 0x7f == 4 { "Child" } else { "Adult" };
        return section(&format!("Horse{age}SideView"));
    }
    match flags & 0xcf00 {
        0 | 0x100 => section("DefaultSimBody"),
        0x200..=0x700 => part_lens(files, views, &part_keys(flags, "All")[..1]),
        _ => anyhow::bail!("no body camera for species {flags:08X}"),
    }
}

fn camera(ini: &[u8], section: &str, jaw: Vec3, size: [u32; 2]) -> Result<CameraView> {
    // The head camera fits a cube with 0.15-unit half edges around the animated jaw.
    camera_for_radius(ini, section, jaw, size, Vec3::splat(0.15).length())
}

fn camera_for_radius(
    ini: &[u8],
    section: &str,
    jaw: Vec3,
    size: [u32; 2],
    radius: f32,
) -> Result<CameraView> {
    let lens = lens(ini, name_hash(section))?.context("missing portrait camera")?;
    ensure!(lens.fit, "expected a fitted portrait camera");
    let target = if section.eq_ignore_ascii_case("DefaultSimHead") {
        jaw
    } else {
        jaw + lens.offset
    };
    lens.view(target, radius, size)
}

impl Lens {
    /// A fitted camera cuts close to the part. A placed one shows all between
    /// its widest limits, as the body around a part may stand closer.
    fn depths(&self, distance: f32, radius: f32) -> [f32; 2] {
        if !self.fit {
            return [self.near[0], self.far[1]];
        }
        [
            ((distance - radius) * 0.99).clamp(self.near[0], self.near[1]),
            ((distance + radius) * 1.01).clamp(self.far[0], self.far[1]),
        ]
    }

    fn view(&self, center: Vec3, radius: f32, size: [u32; 2]) -> Result<CameraView> {
        let (eye, target, distance) = if self.fit {
            let distance = radius / (0.5 * self.fov).sin() * self.scale;
            (center - self.direction * distance, center, distance)
        } else {
            (
                self.offset,
                self.offset + self.direction,
                (center - self.offset).dot(self.direction),
            )
        };
        let depths = self.depths(distance, radius);
        CameraView::look_at_with_horizontal_fov(
            eye.into(),
            target.into(),
            size[0] as f32 / size[1] as f32,
            depths,
            self.fov,
        )
    }
}

pub(in crate::saved_scene) mod elsewhere;
pub(in crate::saved_scene) mod group;
mod occult;
mod packed;
pub(in crate::saved_scene) use packed::Packed;

struct SampleVertex([f32; 3], oh_render::preview::Influence);

// Some catalog items, such as makeup, are material overlays and have no
// triangles of their own. In that case use the matching underlying body.
fn catalog_vertices(model: &model::Model, body: u32) -> Vec<SampleVertex> {
    let mut selected = vec![false; model.mesh.vertices.len()];
    let has_category = |id| {
        model
            .appearance
            .materials
            .iter()
            .any(|material| material.category == id)
    };
    let category = if body == 0 || has_category(body) {
        body
    } else if matches!(body,1..=3|10..=12|16..=23|26..=31|35|38) && has_category(3) {
        3
    } else {
        0
    };
    for (material, range) in model.appearance.materials.iter().zip(&model.mesh.parts) {
        if category != 0 && material.category != category {
            continue;
        }
        for &index in &model.mesh.triangles[range.start as usize..range.end as usize] {
            selected[index as usize] = true;
        }
    }
    model
        .mesh
        .vertices
        .iter()
        .zip(&model.influences)
        .zip(selected)
        .filter_map(|((vertex, &influence), include)| {
            include.then_some(SampleVertex(vertex.position, influence))
        })
        .collect()
}

fn catalog_bounds(vertices: &[SampleVertex], palette: &[Mat4]) -> Result<(Vec3, f32)> {
    let mut low = Vec3::splat(f32::INFINITY);
    let mut high = Vec3::splat(f32::NEG_INFINITY);
    for SampleVertex(position, influence) in vertices {
        let point = Vec3::from_array(
            influence
                .posed_position(*position, palette)
                .context("CAS thumbnail joint outside palette")?,
        );
        ensure!(point.is_finite(), "invalid CAS thumbnail vertex");
        low = low.min(point);
        high = high.max(point);
    }
    let radius = (high - low).length() * 0.5;
    ensure!(
        radius.is_finite() && radius > 0.,
        "empty CAS thumbnail selection"
    );
    Ok(((high + low) * 0.5, radius))
}

impl Scene {
    fn prepared(
        actor: &Actor,
        pipelines: &Pipelines,
        vfs: &Vfs,
        request: oh_scriptcore::thumbnail_frame::PortraitV1,
        gpu: Gpu<'_>,
        catalog: Option<&[SampleVertex]>,
    ) -> Result<(CameraView, Skinning)> {
        let key = if let Some(pose) = request.pose.key() {
            pose
        } else {
            // Chosen by the rule the clip is then read by.
            clip(request.age_gender, request.index, |key| {
                vfs.find(key).is_some()
            })?
        };
        let sample = SimSampleV1 {
            clip_instance: key.instance,
            clip_group: key.group,
            weight: 1.,
            ..Default::default()
        };
        let rig = &actor.rig;
        let pose = abi::pose::sample_pose(&rig.skeleton, &[sample], &rig.adjustments, |key| {
            read(vfs, key)
        })?;
        let mut palette = pose.skinning().to_vec();
        palette.push(Mat4::IDENTITY);
        let view = if let Some(vertices) = catalog {
            let (center, radius) = catalog_bounds(vertices, &palette)?;
            let (files, views) = (camera_files(vfs)?, read(vfs, PART_VIEWS)?);
            let flags = request.age_gender;
            let lens = match cas_view(request.camera) {
                Some(view) => part_lens(&files, &views, &part_keys(flags, view.part))?,
                None => whole_lens(flags, request.camera, &files, &views)?,
            };
            lens.view(center, radius, request.extent)?
        } else {
            let joint = rig
                .skeleton
                .slot(name_hash("b__Jaw__"))
                .context("no jaw in portrait rig")?;
            let jaw = pose.world()[joint].w_axis.truncate();
            let (key, section) = camera_section(request.age_gender, request.camera);
            camera(&read(vfs, key)?, &section, jaw, request.extent)?
        };
        let skin = pipelines.skinning.separate_pose(gpu.0, &actor.skin);
        pipelines.skinning.dispatch(gpu.0, gpu.1, &skin, &palette)?;
        Ok((view, skin))
    }

    pub(in crate::saved_scene) fn export_portrait(
        &mut self,
        request: oh_scriptcore::thumbnail_frame::PortraitV1,
        bytes: &[u8],
        packed: Option<&Packed>,
        server: &oh_assets::AssetServer,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<Vec<u8>> {
        let key = request.outfit.key().context("missing portrait outfit")?;
        let vfs = server.vfs();
        let model = if let Some(packed) = packed {
            packed.unpack(vfs)?
        } else {
            let outfit = oh_formats::sim_presets::parse_simo(bytes)?;
            let character = oh_assets::game_character::from_outfit(vfs, key, outfit)?;
            let selected =
                oh_assets::character_assembly::request_installed(server, &character.spec)?;
            while selected.is_pending() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let scene = selected.scene().context("outfit assembly did not finish")?;
            abi::with_model(&character, bytes, &scene, request.rig.key(), vfs, |data| {
                // SAFETY: The local model visitor owns all borrowed components for this call.
                unsafe { model::Model::copy(data, vfs) }
            })??
        };
        let pipelines = Pipelines::get(&mut self.pipelines, gpu.0)?;
        let catalog = cas_view(request.camera)
            .map(|view| view.body)
            .or_else(|| whole(request.camera).then_some(0))
            .map(|body| catalog_vertices(&model, body));
        let [low, high, flags] = request.occult;
        let mut model = model;
        let shaders = std::mem::take(&mut model.shaders);
        let style = occult::Style {
            state: u32::from_le_bytes([low, high, flags, 0]),
            shaders: &shaders,
        };
        let (actor, mut mesh) =
            pipelines.upload_for_extent(key.instance, model, vfs, gpu, preview, request.extent)?;
        let (view, skin) =
            Self::prepared(&actor, pipelines, vfs, request, gpu, catalog.as_deref())?;
        style.apply(
            &mut mesh,
            profile(request.age_gender),
            &view,
            vfs,
            gpu,
            preview,
        )?;
        let target = RenderTarget::new(gpu.0, request.extent);
        preview.draw_portrait(gpu.0, gpu.1, &target, &mesh, &skin, &view)?;
        readback(gpu, &target)
    }

    pub(in crate::saved_scene) fn publish_models(&self, models: &mut Vec<ModelId>) {
        models.clear();
        models.extend(self.actors.iter().map(|(&handle, actor)| ModelId {
            handle,
            guid: actor.guid,
            outfit: actor.outfit,
        }));
    }

    pub(in crate::saved_scene) fn portrait(
        &self,
        request: Request,
        lot: &mut OpenLot,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<Vec<u8>> {
        let model = request.model;
        let actor = self
            .actors
            .get(&model.handle)
            .filter(|a| a.guid == model.guid && a.outfit == model.outfit)
            .context("portrait model is no longer resident")?;
        let pipelines = self.pipelines.as_ref().context("missing Sim pipelines")?;
        let (view, skin) = Self::prepared(
            actor,
            pipelines,
            lot.asset_vfs(),
            request.frame(),
            gpu,
            None,
        )?;
        let (mesh, vfs) = lot
            .actor_mesh_and_assets(model.handle)
            .context("missing portrait geometry")?;
        draw(&request, actor, mesh, (&view, &skin), vfs, gpu, preview)
    }
}

fn profile(age_gender: u32) -> &'static str {
    if matches!(age_gender & 0xcf00, 0 | 0x100) {
        "ThumbnailSim"
    } else {
        "ThumbnailPet"
    }
}

/// Draws the model of a Sim on a lot, for a dead one with the look of its
/// ghost. The model has its own look back afterwards.
fn draw(
    request: &Request,
    actor: &Actor,
    mesh: &mut GpuMesh,
    (view, skin): (&CameraView, &Skinning),
    vfs: &Vfs,
    gpu: Gpu<'_>,
    preview: &PreviewRenderer,
) -> Result<Vec<u8>> {
    let target = RenderTarget::new(gpu.0, request.extent);
    let dressed = ghost(request.pose).map_or(Ok(()), |kind| {
        let style = occult::Style::ghost(kind, &actor.shaders);
        style.apply(mesh, profile(request.age_gender), view, vfs, gpu, preview)
    });
    let drawn =
        dressed.and_then(|()| preview.draw_portrait(gpu.0, gpu.1, &target, mesh, skin, view));
    mesh.clear_portrait_effects();
    drawn?;
    readback(gpu, &target)
}

// The UI may apply several original masks to one render. Read RGBA once,
// respecting the transfer row pitch even for small or non-square portraits.
pub(in crate::saved_scene) fn readback(
    (device, queue): Gpu<'_>,
    target: &RenderTarget,
) -> Result<Vec<u8>> {
    let [width, height] = target.size;
    let row = width * 4;
    let pitch = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Offscreen RGBA pixels"),
        mapped_at_creation: false,
        size: u64::from(pitch) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    let texture = target.color.texture();
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &output,
            layout: wgpu::TexelCopyBufferLayout {
                bytes_per_row: Some(pitch),
                ..Default::default()
            },
        },
        texture.size(),
    );
    let (tx, rx) = std::sync::mpsc::channel();
    encoder.map_buffer_on_submit(&output, wgpu::MapMode::Read, .., move |status| {
        let _ = tx.send(status);
    });
    let submission = queue.submit([encoder.finish()]);
    device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: None,
    })?;
    rx.recv()??;
    let data = output.slice(..).get_mapped_range()?;
    let mut pixels = Vec::with_capacity((row * height) as usize);
    for line in data.chunks_exact(pitch as usize) {
        pixels.extend_from_slice(&line[..row as usize]);
    }
    Ok(pixels)
}
