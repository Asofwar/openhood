//! Private interaction-menu models use the live controllers, without a lot
//! placement, a world camera or a thumbnail pose.
use super::*;
use abi::{UiSimCameraV1, UiSimHeadV1, VisitUiSimFrameV1};
use oh_formats::audio_tuning::name_hash;
use oh_render::preview::{CameraView, HeadDraw, HeadPipeline, RenderTarget};

#[cfg(test)]
mod installed;
#[cfg(test)]
mod tests;

pub(in crate::saved_scene) type Images = BTreeMap<u32, wgpu::TextureView>;

#[derive(Clone, Copy)]
pub(in crate::saved_scene) struct Source {
    frame: VisitUiSimFrameV1,
    light: abi::ReadLightRigV1,
}

pub(in crate::saved_scene) fn load(library: &libloading::Library) -> Result<Source> {
    // SAFETY: the scene worker holds the library for both synchronous calls.
    Ok(Source {
        frame: *unsafe { library.get::<VisitUiSimFrameV1>(abi::UI_SIM_SYMBOL_V1) }
            .context("find the private Sim frame visitor")?,
        light: *unsafe { library.get::<abi::ReadLightRigV1>(abi::LIGHT_RIG_SYMBOL_V1) }
            .context("find object lighting")?,
    })
}

extern "system" fn accept_head(
    context: *mut c_void,
    actor: *const SimActorV2,
    head: *const UiSimHeadV1,
) {
    receive(context, actor, Some(head));
}

#[derive(PartialEq)]
struct Stamp {
    handle: u32,
    guid: u64,
    head: UiSimHeadV1,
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

impl Scene {
    pub(in crate::saved_scene) fn prepare_heads(
        &mut self,
        source: Source,
        vfs: &Vfs,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<Images> {
        self.prepare_heads_with(
            |need, sink, context| (source.frame)(Some(need), Some(sink), context),
            |guid| (source.light)(guid),
            vfs,
            gpu,
            preview,
        )
    }

    fn prepare_heads_with(
        &mut self,
        source: impl FnOnce(abi::NeedSimModelV1, abi::UiSimSinkV1, *mut c_void) -> i32,
        light_for: impl Fn(u64) -> u32,
        vfs: &Vfs,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<Images> {
        let cache = &mut self.private;
        let mut collector = Collector {
            vfs,
            has_root: &|_| false,
            active: &|handle, guid| {
                cache
                    .actors
                    .get(&handle)
                    .is_some_and(|(a, _)| a.guid == guid)
            },
            inputs: BTreeMap::new(),
            heads: Vec::new(),
            stats: Stats::default(),
            error: None,
        };
        let count = source(
            need_model,
            accept_head,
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
        let mut images = BTreeMap::new();
        if inputs.is_empty() {
            cache.windows.clear();
            return Ok(images);
        }
        let pipelines = Pipelines::get(&mut self.pipelines, gpu.0)?;
        if cache.pipeline.is_none() {
            let lights = oh_ui::lot_data::installed::pie_menu_lights(vfs)?;
            cache.pipeline = Some(HeadPipeline::new(gpu.0, preview, &lights));
        }
        let pipeline = cache.pipeline.as_ref().context("missing menu pipeline")?;
        for group in heads.chunk_by(|a, b| a.1.window == b.1.window) {
            let (_, first) = group[0];
            let extent = first
                .extent
                .map(|n| n.min(gpu.0.limits().max_texture_dimension_2d));
            let mut stamp = Vec::with_capacity(group.len());
            for &(handle, head) in group {
                let input = inputs.remove(&handle).context("orphan head descriptor")?;
                ensure!(
                    first.size == head.size && first.extent == head.extent,
                    "changing menu viewport"
                );
                if let Some(model) = input.model {
                    let built = pipelines.upload(input.guid, model, vfs, gpu, preview)?;
                    cache.actors.insert(handle, built);
                }
                let light = light_for(input.guid);
                if light != 0 {
                    if let std::collections::btree_map::Entry::Vacant(entry) =
                        cache.lights.entry(light)
                    {
                        let profile = oh_ui::lot_data::installed::custom_head_lights(vfs, light)?;
                        entry.insert(profile.map(|v| pipeline.bind_lights(gpu.0, &v)));
                    }
                }
                stamp.push(Stamp {
                    light,
                    handle,
                    guid: input.guid,
                    head,
                    samples: input.pose.samples,
                });
            }
            let window = cache.windows.entry(first.window).or_insert_with(|| Window {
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
                    let (actor, mesh) = cache
                        .actors
                        .get(&item.handle)
                        .context("missing menu actor")?;
                    let rig = &actor.rig;
                    let pie = item.head.pie;
                    let pose = abi::pose::sample_pie_pose(
                        &rig.skeleton,
                        &item.samples,
                        &rig.adjustments,
                        |key| read(vfs, key),
                        pie,
                    )?;
                    let flags = item.head.age_gender_species;
                    if view.is_none() {
                        let anchor = rig
                            .skeleton
                            .slot(name_hash("b__Head__"))
                            .map_or(Vec3::ZERO, |slot| pose.world()[slot].w_axis.truncate());
                        view = Some(camera(anchor, item.head.camera, first.size)?);
                    }
                    let mut palette = pose.skinning().to_vec();
                    palette.push(Mat4::IDENTITY);
                    pipelines
                        .skinning
                        .dispatch(gpu.0, gpu.1, &actor.skin, &palette)?;
                    draws.push(HeadDraw {
                        lights: cache.lights.get(&item.light).and_then(Option::as_ref),
                        mesh,
                        skin: &actor.skin,
                        radius: pie.radius,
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
            let previous = images.insert(first.window, window.target.color.clone());
            ensure!(previous.is_none(), "disjoint menu scene records");
        }
        cache.windows.retain(|id, _| images.contains_key(id));
        Ok(images)
    }
}
