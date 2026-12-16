//! Group photographs own a short-lived scene. Models are copied on the
//! calling thread before the GPU worker receives the message.
use super::*;
use crate::saved_scene::{SceneRequest, REQUESTS};
use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use oh_assets::catalog::Catalog;
use oh_scriptcore::thumbnail_frame::{GroupPortraitV1, PortraitMemberV1, PortraitPlacementV1};
use oh_ui::viewer_data::{load_thumbnail, TextureOptions};

struct Member {
    model: Packed,
    pose: Option<Tgi>,
    placement: Mat4,
}

struct Backdrop {
    key: Tgi,
    placement: Mat4,
    geometry: u32,
    material: u32,
}

pub(in crate::saved_scene) struct Request {
    camera: u32,
    extent: [u32; 2],
    members: Vec<Member>,
    backdrop: Option<Backdrop>,
}

fn placement(p: PortraitPlacementV1) -> Result<Mat4> {
    let offset = Vec3::from_array(p.offset);
    ensure!(
        offset.is_finite() && p.yaw.is_finite(),
        "invalid portrait placement"
    );
    Ok(Mat4::from_translation(offset) * Mat4::from_rotation_y(p.yaw))
}

unsafe extern "system" fn receive(context: *mut c_void, member: *const PortraitMemberV1) -> i32 {
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<()> {
        // SAFETY: submit lends its vector exclusively to the synchronous visitor.
        let members = unsafe { context.cast::<Vec<Member>>().as_mut() }.context("missing group")?;
        // SAFETY: The immutable member and every model stream live through this visit.
        let member = unsafe { member.as_ref() }.context("missing portrait member")?;
        let source = unsafe { member.model.as_ref() }.context("missing portrait model")?;
        let model = unsafe { Packed::capture(source)? };
        members.push(Member {
            model,
            pose: member.pose.key(),
            placement: placement(member.placement)?,
        });
        Ok(())
    }));
    i32::from(matches!(result, Ok(Ok(()))))
}

fn submit(frame: &GroupPortraitV1) -> Result<Vec<u8>> {
    let mut members = Vec::<Member>::new();
    // SAFETY: frame is borrowed from the synchronous DLL producer. Only the
    // receiver touches the collection until this single traversal returns.
    let count = unsafe {
        (frame.visit)(
            frame.context,
            std::ptr::from_mut(&mut members).cast(),
            receive,
        )
    };
    ensure!(
        usize::try_from(count).ok() == Some(members.len())
            && (count > 0 || (frame.kind == 1 && frame.backdrop.key().is_some())),
        "incomplete portrait group"
    );
    let camera = match (frame.camera, frame.kind) {
        (0, 2) => name_hash("DefaultHousehold"),
        (0, 1 | 9) => name_hash("DefaultObject"),
        (0, _) => anyhow::bail!("picture has no selected camera"),
        (hash, _) => hash,
    };
    let backdrop = match frame.backdrop.key() {
        Some(key) => Some(Backdrop {
            key,
            placement: placement(frame.placement)?,
            geometry: frame.geometry_id,
            material: frame.material_id,
        }),
        None => None,
    };
    let request = Request {
        camera,
        extent: frame.extent,
        members,
        backdrop,
    };
    let sender = REQUESTS
        .lock()
        .ok()
        .and_then(|active| active.as_ref().map(|r| r.sender.clone()))
        .context("no renderer for a group portrait")?;
    let (reply, result) = std::sync::mpsc::channel();
    sender
        .send(SceneRequest::GroupPortrait(request, reply))
        .context("submit group portrait")?;
    result.recv().context("receive group portrait")?
}

/// # Safety
/// The request and its visitor belong to the calling DLL and live until
/// return. The caller lends two independent writable output buffers.
pub(in crate::saved_scene) unsafe extern "system" fn produce(
    request: *const GroupPortraitV1,
    rgba: *mut u8,
    bytes: usize,
    png: *mut u8,
    capacity: usize,
) -> usize {
    if rgba.is_null() || png.is_null() {
        return 0;
    }
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<usize> {
        // SAFETY: The request is immutably borrowed for this callback.
        let frame = unsafe { request.as_ref() }.context("missing group portrait request")?;
        let [width, height] = frame.extent;
        ensure!(
            (1..=512).contains(&width)
                && (1..=512).contains(&height)
                && bytes == (width * height * 4) as usize,
            "invalid group output extent"
        );
        let pixels = submit(frame)?;
        ensure!(pixels.len() == bytes, "incomplete group portrait readback");
        let mut data = Vec::new();
        PngEncoder::new(&mut data).write_image(&pixels, width, height, ExtendedColorType::Rgba8)?;
        ensure!(data.len() <= capacity, "short group PNG output");
        // SAFETY: Both checked outputs are separate from the owned source vectors.
        unsafe {
            rgba.copy_from_nonoverlapping(pixels.as_ptr(), pixels.len());
            png.copy_from_nonoverlapping(data.as_ptr(), data.len());
        }
        Ok(data.len())
    }));
    match result {
        Ok(Ok(size)) => size,
        Ok(Err(error)) => {
            let _ = writeln!(io::stderr().lock(), "Group portrait failed: {error:#}");
            0
        }
        Err(_) => 0,
    }
}

fn group_lens(vfs: &Vfs, hash: u32) -> Result<Lens> {
    for entry in vfs.instance_matches(CAMERAS.type_id, CAMERAS.instance) {
        let bytes = vfs.read(&entry)?;
        if let Some(settings) = lens(&bytes, hash)? {
            return Ok(settings);
        }
    }
    anyhow::bail!("missing group camera {hash:08X}")
}

fn backdrop(
    object: Backdrop,
    vfs: &Vfs,
    gpu: Gpu<'_>,
    preview: &PreviewRenderer,
) -> Result<(GpuMesh, Vec3, Vec3)> {
    // Geometry and materials need no string tables. This works for VPXY,
    // OBJD and direct MODL assignments even after the temporary object dies.
    let catalog = Catalog::with_localization(vfs, &Default::default());
    let options = TextureOptions {
        bc: gpu
            .0
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
        max_dimension: gpu.0.limits().max_texture_dimension_2d,
    };
    let model = load_thumbnail(
        vfs,
        &catalog,
        object.key,
        object.geometry,
        object.material,
        options,
    )?;
    let mut lod = model
        .lods
        .into_iter()
        .next()
        .context("missing portrait backdrop geometry")?;
    for v in &mut lod.mesh.vertices {
        v.position = object
            .placement
            .transform_point3(v.position.into())
            .to_array();
        v.normal = object
            .placement
            .transform_vector3(v.normal.into())
            .to_array();
    }
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for &index in &lod.mesh.triangles {
        let position = Vec3::from_array(lod.mesh.vertices[index as usize].position);
        min = min.min(position);
        max = max.max(position);
    }
    lod.mesh.center = ((min + max) * 0.5).to_array();
    lod.mesh.radius = (max - min).length() * 0.5;
    let images = preview.upload_images(gpu.0, gpu.1, &model.images);
    Ok((
        preview.upload(gpu.0, &lod.mesh, &images, &lod.materials)?,
        min,
        max,
    ))
}

impl Scene {
    pub(in crate::saved_scene) fn group_portrait(
        &mut self,
        request: Request,
        lot: &OpenLot,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<Vec<u8>> {
        let vfs = lot.asset_vfs();
        let camera = group_lens(vfs, request.camera)?;
        let mut models = Vec::with_capacity(request.members.len() + 1);
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for member in request.members {
            let pipelines = Pipelines::get(&mut self.pipelines, gpu.0)?;
            let model = member.model.unpack(vfs)?;
            let sample = member.pose.map(|pose| SimSampleV1 {
                clip_instance: pose.instance,
                clip_group: pose.group,
                weight: 1.,
                ..Default::default()
            });
            let palette = model
                .rig
                .palette(vfs, sample.as_slice(), &[], &[], member.placement)?;
            for (vertex, influence) in model.mesh.vertices.iter().zip(&model.influences) {
                let position = influence.position(vertex.position, &palette)?;
                min = min.min(position);
                max = max.max(position);
            }
            let id = model.appearance.character.outfit_key.instance;
            let (actor, mesh) =
                pipelines.upload_for_extent(id, model, vfs, gpu, preview, request.extent)?;
            pipelines
                .skinning
                .dispatch(gpu.0, gpu.1, &actor.skin, &palette)?;
            models.push((mesh, Some(actor.skin)));
        }
        if let Some(object) = request.backdrop {
            let (mesh, lower, upper) = backdrop(object, vfs, gpu, preview)?;
            if models.is_empty() {
                min = lower;
                max = upper;
            }
            models.push((mesh, None));
        }
        let center = (min + max) * 0.5;
        let radius = (max - min).length() * 0.5;
        let view = camera.view(center, radius, request.extent)?;
        let draws = models
            .iter()
            .map(|(mesh, skin)| (mesh, skin.as_ref()))
            .collect::<Vec<_>>();
        let target = RenderTarget::new(gpu.0, request.extent);
        preview.draw_group_portrait(gpu.0, gpu.1, &target, &draws, &view)?;
        readback(gpu, &target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_camera_uses_its_eye_and_direction_even_for_an_off_center_group() -> Result<()> {
        let ini = b"[Studio]\nPositionFromScale=false\nPosition=(2,1,3)\nView=(0,0,-2)\nFOV=45\n";
        let camera = lens(ini, name_hash("studio"))?.context("missing studio")?;
        let view = camera.view(Vec3::new(1., 0., 0.), 2., [256, 128])?;
        assert_eq!(view.eye(), [2., 1., 3.]);
        assert_eq!(view.target(), [2., 1., 2.]);
        assert!(lens(ini, name_hash("other"))?.is_none());
        Ok(())
    }

    #[test]
    fn actor_rotation_precedes_its_slot_translation() -> Result<()> {
        let transform = placement(PortraitPlacementV1 {
            offset: [2., 1., -1.],
            yaw: std::f32::consts::FRAC_PI_2,
        })?;
        assert!(transform
            .transform_point3(Vec3::Z)
            .abs_diff_eq(Vec3::new(3., 1., -1.), 1e-5));
        assert!(placement(PortraitPlacementV1 {
            yaw: f32::NAN,
            ..Default::default()
        })
        .is_err());
        Ok(())
    }
}
