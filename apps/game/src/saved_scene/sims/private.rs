//! Private interaction-menu models use the live controllers, without a lot
//! placement, a world camera or a thumbnail pose.
use std::time::{Duration, Instant};

use super::*;
use abi::{
    UiSimCameraV1, UiSimHeadV1, UiSimSceneV2, UiSimViewV2, VisitUiSimFrameV1, VisitUiSimFrameV2,
};
use glam::Quat;
use oh_formats::audio_tuning::name_hash;
use oh_render::preview::{CameraView, HeadDraw, HeadPipeline, RenderTarget};

#[cfg(test)]
mod installed;
#[cfg(test)]
mod tests;

pub(in crate::saved_scene) type Images = BTreeMap<u32, wgpu::TextureView>;

#[derive(Clone, Copy)]
enum Visitor {
    Menu(VisitUiSimFrameV1),
    Scene(VisitUiSimFrameV2),
}

#[derive(Clone, Copy)]
pub(in crate::saved_scene) struct Source {
    frame: Visitor,
    light: abi::ReadLightRigV1,
}

pub(in crate::saved_scene) fn load(library: &libloading::Library) -> Result<Source> {
    // SAFETY: the scene worker holds the library for both synchronous calls.
    Ok(Source {
        frame: unsafe {
            if let Ok(visit) = library.get::<VisitUiSimFrameV2>(abi::UI_SIM_SYMBOL_V2) {
                Visitor::Scene(*visit)
            } else {
                Visitor::Menu(
                    *library
                        .get::<VisitUiSimFrameV1>(abi::UI_SIM_SYMBOL_V1)
                        .context("find the private Sim frame visitor")?,
                )
            }
        },
        light: *unsafe { library.get::<abi::ReadLightRigV1>(abi::LIGHT_RIG_SYMBOL_V1) }
            .context("find object lighting")?,
    })
}

extern "system" fn accept_head(
    context: *mut c_void,
    actor: *const SimActorV2,
    head: *const UiSimHeadV1,
) {
    // SAFETY: the V1 visitor lends a single immutable descriptor.
    let Some(head) = (unsafe { head.as_ref() }) else {
        return receive(context, actor, Some(std::ptr::null()));
    };
    let scene = UiSimSceneV2 {
        head: *head,
        view: UiSimViewV2 {
            mode: abi::UI_FRAME_MENU,
            ..Default::default()
        },
    };
    receive(context, actor, Some(&scene));
}

extern "system" fn accept_scene(
    context: *mut c_void,
    actor: *const SimActorV2,
    scene: *const UiSimSceneV2,
) {
    receive(context, actor, Some(scene));
}

#[derive(PartialEq)]
struct Stamp {
    handle: u32,
    guid: u64,
    scene: UiSimSceneV2,
    light: u32,
    samples: Vec<SimSampleV1>,
}

struct Window {
    target: RenderTarget,
    drawn: Vec<Stamp>,
}

#[derive(Default)]
pub(super) struct Cache {
    actors: BTreeMap<u32, (Actor, GpuMesh)>,
    windows: BTreeMap<u32, Window>,
    pipeline: Option<HeadPipeline>,
    lights: BTreeMap<u32, Option<wgpu::BindGroup>>,
    /// Models of windows that could not be drawn, and when to try them again.
    failed: BTreeMap<u32, Instant>,
}

/// A window that failed composes its Sims again only after this pause, because
/// that holds up the frame.
const PAUSE: Duration = Duration::from_secs(10);

impl Cache {
    fn pauses(&self, handle: u32) -> bool {
        self.failed
            .get(&handle)
            .is_some_and(|again| Instant::now() < *again)
    }
}

fn camera(head: Vec3, fit: UiSimCameraV1, size: [f32; 2]) -> Result<CameraView> {
    let edge = Vec3::splat(fit.half_edge);
    let corner = head + edge;
    let target = (corner + (head - edge)) * 0.5 + Vec3::Y * fit.lift;
    let radius = corner.distance(target);
    let fov = fit.horizontal_fov.to_radians();
    let depths = fit.depths;
    // Fit the square first. Only the final projection uses the window aspect.
    let distance = (fit.scale * radius / (fov * 0.5).sin()).max(radius + depths[0]);
    let eye = target + Vec3::Z * distance;
    CameraView::look_at_with_horizontal_fov(
        eye.to_array(),
        target.to_array(),
        size[0] / size[1],
        depths,
        fov,
    )
}

fn scene_camera(anchor: Vec3, scene: UiSimSceneV2) -> Result<CameraView> {
    let UiSimSceneV2 { head, view } = scene;
    let fit = head.camera;
    if view.mode == abi::UI_FRAME_MENU {
        return camera(anchor, fit, head.size);
    }
    let (target, corner) = match view.mode {
        abi::UI_FRAME_HEAD => (
            anchor + Vec3::Y * fit.lift,
            anchor + Vec3::splat(fit.half_edge),
        ),
        abi::UI_FRAME_ALL | abi::UI_FRAME_BOUND => {
            let [min, max] = view.bounds.map(Vec3::from_array);
            ((min + max) * 0.5, max)
        }
        _ => anyhow::bail!("invalid Sim scene framing mode"),
    };
    let aspect = head.size[0] / head.size[1];
    let fov = fit.horizontal_fov.to_radians();
    let half_angle = ((0.5 * fov).tan() / aspect.max(1.)).atan();
    let radius = target.distance(corner);
    let distance = (view.zoom * radius / half_angle.sin()).max(radius + fit.depths[0]);
    let [yaw, pitch, roll] = view.angles;
    let rotation =
        Quat::from_rotation_z(roll) * Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch);
    let eye = target + (rotation * Vec3::Z) * distance;
    CameraView::look_at_with_horizontal_fov(
        eye.to_array(),
        target.to_array(),
        aspect,
        fit.depths,
        fov,
    )?
    .with_up_axis((rotation * Vec3::Y).to_array())
}

impl Scene {
    pub(in crate::saved_scene) fn prepare_heads(
        &mut self,
        source: Source,
        vfs: &Vfs,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<Images> {
        self.prepare_heads_with(
            |need, sink, context| match source.frame {
                Visitor::Menu(visit) => visit(Some(need), Some(accept_head), context),
                Visitor::Scene(visit) => visit(Some(need), Some(sink), context),
            },
            |guid| (source.light)(guid),
            vfs,
            gpu,
            preview,
        )
    }

    pub(super) fn prepare_heads_with(
        &mut self,
        source: impl FnOnce(abi::NeedSimModelV1, abi::UiSimSinkV2, *mut c_void) -> i32,
        light_for: impl Fn(u64) -> u32,
        vfs: &Vfs,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<Images> {
        let cache = &mut self.private;
        let mut collector = Collector {
            has_root: &|_| false,
            active: &|handle, guid| {
                cache
                    .actors
                    .get(&handle)
                    .is_some_and(|(a, _)| a.guid == guid)
                    || cache.pauses(handle)
            },
            inputs: BTreeMap::new(),
            heads: Vec::new(),
            stats: Stats::default(),
            error: None,
        };
        let count = source(
            need_model,
            accept_scene,
            std::ptr::from_mut(&mut collector).cast(),
        );
        if let Some(error) = collector.error {
            return Err(error);
        }
        ensure!(
            usize::try_from(count).ok() == Some(collector.stats.placed),
            "incomplete private Sim frame"
        );
        let mut inputs = collector.inputs;
        let heads = collector.heads;
        cache.actors.retain(|id, _| inputs.contains_key(id));
        cache.failed.retain(|id, _| inputs.contains_key(id));
        let mut images = BTreeMap::new();
        if inputs.is_empty() {
            cache.windows.clear();
            return Ok(images);
        }
        let pipelines = Pipelines::get(&mut self.pipelines, gpu.0)?;
        for group in heads.chunk_by(|a, b| a.1.head.window == b.1.head.window) {
            let window = group[0].1.head.window;
            // A window that cannot be drawn keeps its last picture.
            if !group.iter().any(|(handle, _)| cache.pauses(*handle)) {
                let drawn = cache.draw_window(
                    group,
                    &mut inputs,
                    (pipelines, &self.crowd),
                    &light_for,
                    vfs,
                    gpu,
                    preview,
                );
                for (handle, _) in group {
                    let Err(error) = &drawn else {
                        cache.failed.remove(handle);
                        continue;
                    };
                    let again = Instant::now() + PAUSE;
                    if cache.failed.insert(*handle, again).is_none() {
                        eprintln!("Sim model {handle} of a window cannot be drawn: {error:#}");
                    }
                }
            }
            if let Some(held) = cache.windows.get(&window) {
                let previous = images.insert(window, held.target.color.clone());
                ensure!(previous.is_none(), "disjoint menu scene records");
            }
        }
        cache.windows.retain(|id, _| images.contains_key(id));
        Ok(images)
    }
}

impl Cache {
    /// Draws the Sims of one window, if anything about them changed.
    #[allow(clippy::too_many_arguments)]
    fn draw_window(
        &mut self,
        group: &[(u32, UiSimSceneV2)],
        inputs: &mut BTreeMap<u32, Input>,
        (pipelines, crowd): (&Pipelines, &crowd::Crowd),
        light_for: &impl Fn(u64) -> u32,
        vfs: &Vfs,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<()> {
        if self.pipeline.is_none() {
            let lights = oh_ui::lot_data::installed::pie_menu_lights(vfs)?;
            self.pipeline = Some(HeadPipeline::new(gpu.0, preview, &lights));
        }
        let pipeline = self.pipeline.as_ref().context("missing menu pipeline")?;
        let first = group[0].1.head;
        let extent = first
            .extent
            .map(|n| n.min(gpu.0.limits().max_texture_dimension_2d));
        let mut stamp = Vec::with_capacity(group.len());
        for &(handle, scene) in group {
            let head = scene.head;
            let input = inputs.remove(&handle).context("orphan head descriptor")?;
            ensure!(
                first.size == head.size && first.extent == head.extent,
                "changing menu viewport"
            );
            if let Some(model) = input.model {
                let model = model?.unpack(vfs)?;
                let built = match crowd.worn(model.appearance.outfit()) {
                    Some(colors) => {
                        let (actor, mesh, _) =
                            pipelines.bind(input.guid, model, &colors, gpu, preview)?;
                        (actor, mesh)
                    }
                    None => {
                        pipelines.upload_for_extent(input.guid, model, vfs, gpu, preview, extent)?
                    }
                };
                self.actors.insert(handle, built);
            }
            let light = light_for(input.guid);
            if light != 0 {
                if let std::collections::btree_map::Entry::Vacant(entry) = self.lights.entry(light)
                {
                    let profile = oh_ui::lot_data::installed::custom_head_lights(vfs, light)?;
                    entry.insert(profile.map(|v| pipeline.bind_lights(gpu.0, &v)));
                }
            }
            stamp.push(Stamp {
                light,
                handle,
                guid: input.guid,
                scene,
                samples: input.pose.samples,
            });
        }
        let window = self.windows.entry(first.window).or_insert_with(|| Window {
            target: RenderTarget::new(gpu.0, extent),
            drawn: Vec::new(),
        });
        if window.target.size != extent {
            window.target = RenderTarget::new(gpu.0, extent);
            window.drawn.clear();
        }
        if window.drawn != stamp {
            let mut view = None;
            let mut draws = Vec::with_capacity(group.len());
            for item in &stamp {
                let (actor, mesh) = self
                    .actors
                    .get(&item.handle)
                    .context("missing menu actor")?;
                let rig = &actor.rig;
                let pie = item.scene.head.pie;
                let pose = abi::pose::sample_pie_pose(
                    &rig.skeleton,
                    &item.samples,
                    &rig.adjustments,
                    |key| read(vfs, key),
                    pie,
                )?;
                let flags = item.scene.head.age_gender_species;
                if view.is_none() {
                    let anchor = rig
                        .skeleton
                        .slot(name_hash("b__Head__"))
                        .map_or(Vec3::ZERO, |slot| pose.world()[slot].w_axis.truncate());
                    view = Some(scene_camera(anchor, item.scene)?);
                }
                let mut palette = pose.skinning().to_vec();
                palette.push(Mat4::IDENTITY);
                pipelines
                    .skinning
                    .dispatch(gpu.0, gpu.1, &actor.skin, &palette)?;
                draws.push(HeadDraw {
                    lights: self.lights.get(&item.light).and_then(Option::as_ref),
                    mesh,
                    skin: &actor.skin,
                    radius: if item.scene.view.mode == abi::UI_FRAME_MENU {
                        pie.radius
                    } else {
                        -1.
                    },
                    fade_y: pie.fade_y,
                    fade_z: pie.fade_z,
                    pet: !matches!(flags & 0xcf00, 0 | 0x100),
                });
            }
            pipeline.draw(
                preview,
                gpu,
                &window.target,
                &view.context("missing head camera")?,
                &draws,
            )?;
            window.drawn = stamp;
        }
        Ok(())
    }
}
