use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    io::{self, Write},
    panic::{catch_unwind, AssertUnwindSafe},
};

use anyhow::{ensure, Context, Result};
use oh_render::preview::{
    wgpu, CameraView, ParticleBlend, ParticlePass, ParticleSprite, ParticleVelocityBasis,
    PixelLayout, PreparedTexture, PreviewRenderer, SceneLight,
};
use oh_scriptcore::particle_frame::{
    ParticleFluidV1, ParticleImageV1, ParticlePacketV1, ParticlePacketV2, ParticlePacketV3,
    ParticlePacketV4, SetParticleViewV1, VisitParticleFrameV1, VisitParticleFrameV2,
    VisitParticleFrameV3, VisitParticleFrameV4, VisitParticleFrameV5, VisitParticleFrameV6,
    VisitParticleFrameV7, VisitParticleFrameV8, SET_VIEW_SYMBOL_V1, SYMBOL_V1, SYMBOL_V2,
    SYMBOL_V3, SYMBOL_V4, SYMBOL_V5, SYMBOL_V6, SYMBOL_V7, SYMBOL_V8,
};
use oh_ui::lot_data::viewer::OpenLot;
use oh_world::particles::RibbonQuad;

mod images;
mod models;
mod projection;
use projection::Projection;

#[derive(Clone, Copy)]
pub(super) struct Source {
    reader: Reader,
    set_view: Option<SetParticleViewV1>,
}

#[derive(Clone, Copy)]
enum Reader {
    V1(VisitParticleFrameV1),
    V2(VisitParticleFrameV2),
    V3(VisitParticleFrameV3),
    V4(VisitParticleFrameV4),
    V5(VisitParticleFrameV5),
    V6(VisitParticleFrameV6),
    V7(VisitParticleFrameV7),
    V8(VisitParticleFrameV8),
}

impl Source {
    pub(super) fn load(library: &libloading::Library) -> Result<Self> {
        // SAFETY: the ScriptCore DLL defines these versioned function signatures.
        unsafe {
            let reader = if let Ok(visitor) = library.get::<VisitParticleFrameV8>(SYMBOL_V8) {
                Reader::V8(*visitor)
            } else if let Ok(visitor) = library.get::<VisitParticleFrameV7>(SYMBOL_V7) {
                Reader::V7(*visitor)
            } else if let Ok(visitor) = library.get::<VisitParticleFrameV6>(SYMBOL_V6) {
                Reader::V6(*visitor)
            } else if let Ok(visitor) = library.get::<VisitParticleFrameV5>(SYMBOL_V5) {
                Reader::V5(*visitor)
            } else if let Ok(visitor) = library.get::<VisitParticleFrameV4>(SYMBOL_V4) {
                Reader::V4(*visitor)
            } else if let Ok(visitor) = library.get::<VisitParticleFrameV3>(SYMBOL_V3) {
                Reader::V3(*visitor)
            } else if let Ok(visitor) = library.get::<VisitParticleFrameV2>(SYMBOL_V2) {
                Reader::V2(*visitor)
            } else {
                Reader::V1(
                    *library
                        .get::<VisitParticleFrameV1>(SYMBOL_V1)
                        .context("find the live particle frame visitor")?,
                )
            };
            let set_view = library
                .get::<SetParticleViewV1>(SET_VIEW_SYMBOL_V1)
                .ok()
                .map(|f| *f);
            Ok(Self { reader, set_view })
        }
    }
}

#[derive(Default)]
pub(super) struct SceneParticles {
    gpu: Option<ParticlePass>,
    mosaic_targets: BTreeSet<u64>,
    models: models::Cache,
    images: images::Cache,
    telemetry: FrameTelemetry,
    reported_states: BTreeSet<(bool, bool, bool, bool)>,
    traced_lots: BTreeSet<u64>,
    traced_lights: BTreeSet<(u64, u64, &'static str)>,
}

#[derive(Default)]
struct FrameTelemetry {
    available: bool,
    submitted: usize,
    unsupported: usize,
    unresolved: bool,
}

impl SceneParticles {
    pub(super) fn photo_mosaics(&self, sims: &super::sims::Scene) -> Vec<Option<[[f32; 3]; 2]>> {
        sims.mosaic_bounds(&self.mosaic_targets)
    }

    pub(super) fn prepare(
        &mut self,
        source: Source,
        lot_id: u64,
        (lot, sims): (&mut OpenLot, &super::sims::Scene),
        camera: &CameraView,
        light: SceneLight,
        (device, queue, preview): (&wgpu::Device, &wgpu::Queue, &PreviewRenderer),
    ) -> Result<Option<&ParticlePass>> {
        let actors = &sims.particle_anchors;
        if let (Some(set_view), Some(([x, y, z], [dx, dy, dz]))) =
            (source.set_view, lot.camera_world_view(camera))
        {
            // The next simulation update selects its LOD using this world-space eye.
            set_view(x, y, z, dx, dy, dz);
        }
        static TRACE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
            std::env::var_os("OPENHOOD_PARTICLE_TRACE").is_some_and(|v| v == "1")
        });
        let trace = *TRACE && !self.traced_lots.contains(&lot_id);
        let toward_sun = glam::Vec3::from_array(light.toward_light).normalize_or_zero();
        let sun = (toward_sun.to_array(), camera.sun_color());
        let light = projection::exterior_light(camera, light);
        let glints = RefCell::new(BTreeMap::new());
        let rigs = RefCell::new(BTreeMap::new());
        let projection = Projection {
            camera_axes: ParticleVelocityBasis::camera_axes(camera)?,
            forward: camera.direction().into(),
            local_vector: &|v| lot.world_vector_to_lot(v),
            light_at: &|position, parent| {
                if parent == 0 {
                    return light.filter(|_| lot.uses_minspec_exterior_particle_light(position));
                }
                // Resolve each rig once per frame, including a pending model or light.
                rigs.borrow_mut()
                    .entry(parent)
                    .or_insert_with(|| {
                        projection::attached_light(lot, parent, actors.get(&parent).copied(), light)
                    })
                    .0
            },
            glint_at: &|position, parent| {
                let glint = || {
                    let actor = actors.get(&parent).copied();
                    projection::glint(lot, (position, parent), actor, sun)
                };
                if parent == 0 {
                    return glint();
                }
                *glints.borrow_mut().entry(parent).or_insert_with(glint)
            },
        };
        let mut frame = match Frame::read(
            source.reader,
            lot_id,
            trace,
            projection,
            &|world, require_inside| lot.particle_position(world, require_inside),
        )? {
            Some(frame) => frame,
            None if !self.mosaic_targets.is_empty() => Frame {
                mosaic_targets: self.mosaic_targets.clone(),
                unresolved_emitters: true,
                ..Default::default()
            },
            None => {
                self.telemetry = FrameTelemetry::default();
                return Ok(None);
            }
        };
        self.images
            .resolve(&mut frame, lot, sims, (device, queue, preview))?;
        let draws = self
            .models
            .prepare(lot.asset_vfs(), (device, queue, preview), &mut frame)?;
        self.mosaic_targets = frame.mosaic_targets;
        let mosaics = sims.mosaic_bounds(&self.mosaic_targets);
        let submitted = frame.sprites.len() + frame.masks.len() + draws.len() + mosaics.len();
        self.telemetry = FrameTelemetry {
            available: true,
            submitted,
            unsupported: frame.unsupported,
            unresolved: frame.unresolved_emitters,
        };
        if *TRACE {
            for (parent, (_, state)) in rigs.into_inner() {
                if self.traced_lights.insert((lot_id, parent, state)) {
                    let _ = writeln!(
                        io::stdout().lock(),
                        "PARTICLE_LIGHT lot={lot_id:016X} parent={parent:016X} state={state}"
                    );
                }
            }
        }
        if !frame.traced.is_empty() && self.traced_lots.insert(lot_id) {
            let mut out = io::stdout().lock();
            for ((owner, texture, supported), count) in &frame.traced {
                let _ = writeln!(out, "PARTICLE_LOT lot={lot_id:016X} owner={owner:016X} primary={texture:016X} supported={supported} count={count}");
            }
        }
        if submitted == 0 && self.gpu.is_none() {
            return Ok(None);
        }
        let gpu = self.gpu.get_or_insert_with(|| ParticlePass::new(device));
        gpu.set_mosaics(mosaics);
        gpu.prepare_models(device, queue, draws)?;
        gpu.prepare_with_masks(
            device,
            queue,
            camera,
            &frame.sprites,
            &frame.masks,
            &frame.images,
        )?;
        gpu.keep_for_mirrors(frame.sprites);
        Ok((submitted != 0).then_some(gpu))
    }

    pub(super) fn report_completed(&mut self, lot_id: u64) {
        let FrameTelemetry {
            available,
            submitted,
            unsupported,
            unresolved,
        } = self.telemetry;
        if self
            .reported_states
            .insert((available, submitted != 0, unsupported != 0, unresolved))
        {
            let _ = writeln!(io::stdout().lock(), "BOOT_STAGE\tSaved particle frame (lot {lot_id:016X}, available {available}, GPU submitted {submitted}, unsupported {unsupported}, unresolved emitters {unresolved})");
        }
    }
}

/// Owned image data and live particles for one published scene frame.
#[derive(Default)]
struct Frame {
    traced: BTreeMap<(u64, u64, bool), usize>,
    mosaic_targets: BTreeSet<u64>,
    sprites: Vec<ParticleSprite>,
    masks: Vec<(u64, ParticleSprite)>,
    models: Vec<models::Placed>,
    images: BTreeMap<(u32, u32, u64), PreparedTexture>,
    requests: BTreeMap<(u32, u32, u64), oh_scriptcore::ui_image_frame::UiImageV1>,
    unsupported: usize,
    unresolved_emitters: bool,
}

struct Collector<'a> {
    trace: bool,
    projection: Projection<'a>,
    lot_id: u64,
    frame: Frame,
    error: Option<anyhow::Error>,
    visited: usize,
    local_position: &'a dyn Fn([f32; 3], bool) -> Option<[f32; 3]>,
}

impl Frame {
    fn read(
        reader: Reader,
        lot_id: u64,
        trace: bool,
        projection: Projection<'_>,
        local_position: &dyn Fn([f32; 3], bool) -> Option<[f32; 3]>,
    ) -> Result<Option<Self>> {
        let mut collector = Collector {
            trace,
            projection,
            lot_id,
            frame: Self::default(),
            error: None,
            visited: 0,
            local_position,
        };
        let context = (&mut collector as *mut Collector<'_>).cast();
        let count = match reader {
            Reader::V1(read) => read(Some(visit), context),
            Reader::V2(read) => read(Some(visit_v2), context),
            Reader::V3(read) => read(Some(visit_v3), context),
            Reader::V4(read) => read(Some(visit_v4), context),
            Reader::V5(read) => read(Some(visit_v4), Some(models::visit), context),
            Reader::V6(read) => read(Some(visit_v5), Some(models::visit), context),
            Reader::V7(read) => read(
                Some(visit_v6),
                Some(models::visit),
                Some(visit_mosaic),
                context,
            ),
            Reader::V8(read) => read(
                Some(visit_v7),
                Some(models::visit),
                Some(visit_mosaic),
                context,
            ),
        };
        if let Some(error) = collector.error {
            return Err(error);
        }
        if count == -1 && collector.visited == 0 {
            return Ok(None);
        }
        if count == -2 {
            collector.frame.unresolved_emitters = true;
            return Ok(Some(collector.frame));
        }
        ensure!(
            usize::try_from(count).ok() == Some(collector.visited),
            "incomplete native particle visit"
        );
        Ok(Some(collector.frame))
    }
}

extern "C" fn visit_mosaic(context: *mut c_void, actor: u64) {
    receive(context, |state| {
        state.frame.mosaic_targets.insert(actor);
        Ok(())
    });
}

extern "C" fn visit(context: *mut c_void, packet: *const ParticlePacketV1) {
    receive(context, |state| {
        // SAFETY: the synchronous visitor borrows this V1 packet for one call.
        let packet = unsafe { packet.as_ref() }.context("null native particle packet")?;
        state.push(packet, None, 0, None, (None, None), -1)
    });
}

extern "C" fn visit_v2(context: *mut c_void, packet: *const ParticlePacketV2) {
    receive(context, |state| {
        // SAFETY: the synchronous visitor borrows this V2 packet for one call.
        let packet = unsafe { packet.as_ref() }.context("null native particle packet")?;
        state.push(&packet.base, Some(packet), 0, None, (None, None), -1)
    });
}

extern "C" fn visit_v3(context: *mut c_void, packet: *const ParticlePacketV3) {
    receive(context, |state| {
        // SAFETY: the synchronous visitor borrows this V3 packet for one call.
        let packet = unsafe { packet.as_ref() }.context("null native particle packet")?;
        state.push(
            &packet.base.base,
            Some(&packet.base),
            packet.attached_to,
            None,
            (None, None),
            -1,
        )
    });
}

extern "C" fn visit_v4(context: *mut c_void, packet: *const ParticlePacketV4) {
    visit_v5(context, packet, std::ptr::null())
}

extern "C" fn visit_v5(
    context: *mut c_void,
    packet: *const ParticlePacketV4,
    image: *const ParticleImageV1,
) {
    visit_v6(context, packet, image, -1)
}

extern "C" fn visit_v6(
    context: *mut c_void,
    packet: *const ParticlePacketV4,
    image: *const ParticleImageV1,
    batch_id: i32,
) {
    visit_v7(context, packet, image, batch_id, std::ptr::null())
}

extern "C" fn visit_v7(
    context: *mut c_void,
    packet: *const ParticlePacketV4,
    image: *const ParticleImageV1,
    batch_id: i32,
    fluid: *const ParticleFluidV1,
) {
    receive(context, |state| {
        // SAFETY: the synchronous visitor borrows this V4 packet for one call.
        let packet = unsafe { packet.as_ref() }.context("null native particle packet")?;
        ensure!(packet.ribbon <= 1, "invalid native particle shape");
        let v3 = &packet.base;
        state.push(
            &v3.base.base,
            Some(&v3.base),
            v3.attached_to,
            (packet.ribbon == 1).then_some(&packet.quad),
            // SAFETY: V6 to V8 borrow each descriptor for this call or pass null.
            unsafe { (image.as_ref(), fluid.as_ref()) },
            batch_id,
        )
    });
}

fn receive(context: *mut c_void, push: impl FnOnce(&mut Collector<'_>) -> Result<()>) {
    // SAFETY: our reader makes synchronous calls with the collector supplied by Frame::read.
    let state = unsafe { &mut *context.cast::<Collector<'_>>() };
    state.visited += 1;
    if state.error.is_some() {
        return;
    }
    let result = catch_unwind(AssertUnwindSafe(|| push(state)));
    state.error = match result {
        Ok(result) => result.err(),
        Err(_) => Some(anyhow::anyhow!("particle packet visitor panicked")),
    };
}

/// Copies an RGBA image that the DLL lends for the current callback.
fn native_image(size: [u32; 2], pixels: *const u8, len: usize) -> Result<PreparedTexture> {
    let row_pitch = size[0]
        .checked_mul(4)
        .context("particle texture pitch overflow")?;
    let bytes = usize::try_from(u64::from(row_pitch) * u64::from(size[1]))?;
    ensure!(
        bytes > 0 && bytes <= isize::MAX as usize && bytes == len && !pixels.is_null(),
        "invalid native RGBA particle texture"
    );
    // SAFETY: the DLL guarantees a readable RGBA span for this callback only.
    let data = unsafe { std::slice::from_raw_parts(pixels, bytes) }.to_vec();
    Ok(PreparedTexture {
        data,
        size,
        row_pitch,
        layout: PixelLayout::Rgba8,
    })
}

/// Set for the groups with `noReflection` in their effect, such as the glints
/// of the crystal over a Sim.
const NO_REFLECTION: u16 = 0x20;

impl Collector<'_> {
    fn push(
        &mut self,
        packet: &ParticlePacketV1,
        v2: Option<&ParticlePacketV2>,
        parent: u64,
        quad: Option<&RibbonQuad>,
        (image, fluid): (Option<&ParticleImageV1>, Option<&ParticleFluidV1>),
        batch_id: i32,
    ) -> Result<()> {
        if packet.lot_id != 0 && self.lot_id != packet.lot_id {
            return Ok(());
        }
        let Some(position) = (self.local_position)(packet.position, packet.lot_id == 0) else {
            return Ok(());
        };
        let draw = self
            .projection
            .project(packet, v2, fluid, position, parent)?;
        if self.trace {
            *self
                .frame
                .traced
                .entry((packet.owner, packet.primary, draw.is_some()))
                .or_default() += 1;
        }
        let Some(draw) = draw else {
            self.frame.unsupported += 1;
            return Ok(());
        };
        let key = if let Some(image) = image {
            let Some(key) = self.frame.override_image(image)? else {
                return Ok(());
            };
            key
        } else {
            (packet.texture_type, packet.texture_group, packet.primary)
        };
        ensure!(
            packet
                .color
                .into_iter()
                .chain(packet.size)
                .chain(packet.uv)
                .chain([packet.rotation])
                .all(f32::is_finite),
            "nonfinite native particle appearance"
        );
        if image.is_none() {
            if let std::collections::btree_map::Entry::Vacant(entry) = self.frame.images.entry(key)
            {
                let size = [packet.width, packet.height];
                entry.insert(native_image(size, packet.pixels, packet.pixel_bytes)?);
            }
        }
        if let (ParticleBlend::Fluid(shown), Some(material)) = (&draw.blend, fluid) {
            if let std::collections::btree_map::Entry::Vacant(entry) =
                self.frame.images.entry(shown.normal)
            {
                let size = [material.normal_width, material.normal_height];
                entry.insert(native_image(
                    size,
                    material.normal_pixels,
                    material.normal_pixel_bytes,
                )?);
            }
        }
        let ribbon = if let Some(quad) = quad {
            let mut vertices = [([0.; 3], [0.; 4]); 4];
            for (i, vertex) in vertices.iter_mut().enumerate() {
                let point = (self.local_position)(quad.corners[i], false)
                    .context("invalid ribbon position")?;
                ensure!(
                    point.into_iter().chain(quad.colors[i]).all(f32::is_finite),
                    "nonfinite native ribbon vertex"
                );
                *vertex = (point, quad.colors[i]);
            }
            Some(vertices)
        } else {
            None
        };
        let sprite = ParticleSprite {
            key,
            batch_id,
            blend: draw.blend,
            ribbon,
            position,
            size: packet.size,
            rotation: packet.rotation,
            velocity_basis: draw.basis,
            light: draw.light,
            uv: packet.uv,
            color: packet.color,
            reflected: packet.flags & NO_REFLECTION == 0,
        };
        if packet.flags & 0x80 != 0 {
            self.frame.masks.push((packet.owner, sprite));
        } else {
            self.frame.sprites.push(sprite);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_scriptcore::particle_frame::{ParticleVisitorV1, ParticleVisitorV2, ParticleVisitorV3};

    fn projection() -> Projection<'static> {
        Projection {
            camera_axes: [[-1., 0., 0.], [0., 1., 0.]],
            forward: glam::Vec3::NEG_Z,
            local_vector: &|v| v,
            light_at: &|_, _| None,
            glint_at: &|_, _| ([0., 1., 0.], [0.5; 3]),
        }
    }

    fn sprite(pixels: &[u8; 4]) -> ParticlePacketV1 {
        ParticlePacketV1 {
            owner: 9,
            lot_id: 1,
            primary: 0x7944_5694_8d5d_8ef7,
            secondary: u64::MAX,
            texture_group: 0,
            texture_type: oh_formats::types::DDS,
            position: [1., 2., 3.],
            color: [1., 0.7, 0.4, 0.5],
            size: [0.1; 2],
            rotation: 0.,
            uv: [0., 0., 1., 1.],
            sort_offset: 0.,
            mode_word: 0,
            mode_byte: 0,
            flags: 1,
            layer: 0,
            format: 0,
            mode: 0xc4,
            buffer: 0,
            width: 1,
            height: 1,
            pixels: pixels.as_ptr(),
            pixel_bytes: 4,
        }
    }

    extern "C" fn partial_frame(visitor: Option<ParticleVisitorV1>, context: *mut c_void) -> isize {
        let pixels = [200, 100, 50, 150];
        let mut packet = sprite(&pixels);
        let visit = visitor.expect("test visitor");
        visit(context, &packet);
        packet.primary = 42;
        visit(context, &packet);
        packet.lot_id = 2;
        visit(context, &packet);
        packet.lot_id = 0;
        visit(context, &packet);
        -2
    }

    #[test]
    fn retains_resolved_particles_and_pixels_after_a_partial_visit() -> Result<()> {
        let frame = Frame::read(
            Reader::V1(partial_frame),
            1,
            true,
            projection(),
            &|world, require_inside| {
                (!require_inside).then_some([world[0] - 1., world[1], world[2]])
            },
        )?
        .context("expected a partial frame")?;
        assert!(frame.unresolved_emitters);
        assert_eq!(frame.traced.values().sum::<usize>(), 2);
        assert_eq!(frame.traced[&(9, 42, false)], 1);
        assert_eq!(frame.unsupported, 1);
        assert_eq!(frame.sprites.len(), 1);
        let sprite = &frame.sprites[0];
        assert_eq!(sprite.position, [0., 2., 3.]);
        assert_eq!(frame.images[&sprite.key].data, [200, 100, 50, 150]);
        Ok(())
    }

    #[test]
    fn picking_preserves_owner_and_emitter_axes_without_lighting_or_color() -> Result<()> {
        extern "C" fn masks(visitor: Option<ParticleVisitorV2>, context: *mut c_void) -> isize {
            let visit = visitor.unwrap();
            let pixels = [11, 22, 33, 44];
            let mut base = sprite(&pixels);
            base.flags = 0x80;
            base.owner = (1 << 56) | 9;
            base.mode = 0xc0;
            base.rotation = 1.2;
            let mut packet = ParticlePacketV2 {
                base,
                velocity: [0.; 3],
                velocity_stretch: 0.,
                align_mode: 1,
                emitter_axes: [[0., 0., 1.], [0., 1., 0.]],
            };
            visit(context, &packet);
            packet.base.owner = 9;
            visit(context, &packet);
            packet.base.flags |= 0x4000;
            visit(context, &packet);
            3
        }
        let mut view = projection();
        view.local_vector = &|p| glam::Vec3::new(p.z, p.y, -p.x);
        let frame = Frame::read(Reader::V2(masks), 1, false, view, &|p, _| Some(p))?
            .context("expected masks")?;
        assert!(frame.sprites.is_empty());
        assert_eq!(frame.unsupported, 1);
        assert_eq!(frame.images.len(), 1);
        assert_eq!(frame.masks.len(), 2);
        assert_eq!(frame.masks[0].0, (1 << 56) | 9);
        assert_eq!(frame.masks[1].0, 9);
        let mask = &frame.masks[0].1;
        assert_eq!(mask.rotation, 1.2);
        assert_eq!(
            mask.velocity_basis.as_ref().unwrap().axes,
            [[1., 0., 0.], [0., 1., 0.]]
        );
        assert_eq!(mask.light, None);
        Ok(())
    }

    /// The rows of a burning object: flames in layer four, smoke, and the
    /// additive group that only answers the cursor.
    #[test]
    fn a_fire_draws_its_flames_and_smoke_and_keeps_the_pickable_glow_out_of_sight() -> Result<()> {
        extern "C" fn fire(visitor: Option<ParticleVisitorV2>, context: *mut c_void) -> isize {
            let visit = visitor.unwrap();
            let pixels = [11, 22, 33, 44];
            let mut packet = ParticlePacketV2 {
                base: sprite(&pixels),
                velocity: [0.; 3],
                velocity_stretch: 0.,
                align_mode: 0,
                emitter_axes: [[1., 0., 0.], [0., 1., 0.]],
            };
            for (mode, flags, layer, sort_offset) in [
                (0xc4, 1, 4, 100.),
                (0xc4, 1, 4, 200.),
                (0xc0, 1, 0, 10.),
                (0xc4, 0x81, 0, 300.),
                (0xc4, 1, 0, f32::NAN),
            ] {
                packet.base.mode = mode;
                packet.base.flags = flags;
                packet.base.layer = layer;
                packet.base.sort_offset = sort_offset;
                visit(context, &packet);
            }
            5
        }
        let frame = Frame::read(Reader::V2(fire), 1, false, projection(), &|p, _| Some(p))?
            .context("expected a fire")?;
        let blends: Vec<_> = frame.sprites.iter().map(|s| s.blend).collect();
        use ParticleBlend::{Additive, Alpha};
        assert_eq!(blends, [Additive, Additive, Alpha]);
        assert!(frame.sprites.iter().all(|s| s.reflected));
        assert_eq!((frame.masks.len(), frame.unsupported), (1, 1));
        Ok(())
    }

    #[test]
    fn mirrors_leave_out_the_groups_that_ask_for_it() -> Result<()> {
        extern "C" fn crystal(visitor: Option<ParticleVisitorV2>, context: *mut c_void) -> isize {
            let visit = visitor.unwrap();
            let pixels = [11, 22, 33, 44];
            let mut packet = ParticlePacketV2 {
                base: sprite(&pixels),
                velocity: [0.; 3],
                velocity_stretch: 0.,
                align_mode: 0,
                emitter_axes: [[1., 0., 0.], [0., 1., 0.]],
            };
            for flags in [1, 0x21] {
                packet.base.flags = flags;
                visit(context, &packet);
            }
            2
        }
        let frame = Frame::read(Reader::V2(crystal), 1, false, projection(), &|p, _| Some(p))?
            .context("expected the glints")?;
        let reflected: Vec<_> = frame.sprites.iter().map(|s| s.reflected).collect();
        assert_eq!(reflected, [true, false]);
        Ok(())
    }

    /// The rows of `thoughtBalloonThumbnail`: the bubble and the picture in it.
    #[test]
    fn a_thought_balloon_has_its_bubble_behind_the_picture() -> Result<()> {
        extern "C" fn balloon(visitor: Option<ParticleVisitorV2>, context: *mut c_void) -> isize {
            let visit = visitor.unwrap();
            let pixels = [11, 22, 33, 44];
            let mut packet = ParticlePacketV2 {
                base: sprite(&pixels),
                velocity: [0.; 3],
                velocity_stretch: 0.,
                align_mode: 0,
                emitter_axes: [[1., 0., 0.], [0., 1., 0.]],
            };
            for (mode, layer) in [(0xc3, 0), (0xc0, 4)] {
                packet.base.mode = mode;
                packet.base.flags = 0x21;
                packet.base.layer = layer;
                packet.base.sort_offset = 5.;
                visit(context, &packet);
            }
            2
        }
        let frame = Frame::read(Reader::V2(balloon), 1, false, projection(), &|p, _| Some(p))?
            .context("expected a balloon")?;
        let blends: Vec<_> = frame.sprites.iter().map(|s| s.blend).collect();
        assert_eq!(blends, [ParticleBlend::Cutout, ParticleBlend::Alpha]);
        assert_eq!(frame.unsupported, 0);
        Ok(())
    }

    /// The foam of a toothbrush: a material whose flags would ask for a light.
    #[test]
    fn a_refractive_sprite_brings_its_normal_map_and_the_light_of_its_place() -> Result<()> {
        extern "C" fn foam(
            visitor: Option<oh_scriptcore::particle_frame::ParticleVisitorV7>,
            _: Option<oh_scriptcore::particle_frame::TimedModelVisitorV1>,
            _: Option<oh_scriptcore::particle_frame::MosaicVisitorV1>,
            context: *mut c_void,
        ) -> isize {
            let visit = visitor.unwrap();
            let (pixels, normal) = ([11, 22, 33, 44], [128, 128, 255, 255]);
            let mut base = sprite(&pixels);
            (base.mode, base.flags, base.primary) = (0xd0, 0, 5);
            let packet = ParticlePacketV4 {
                base: ParticlePacketV3 {
                    base: ParticlePacketV2 {
                        base,
                        velocity: [0.; 3],
                        velocity_stretch: 0.,
                        align_mode: 0,
                        emitter_axes: [[1., 0., 0.], [0., 1., 0.]],
                    },
                    attached_to: 0,
                },
                ribbon: 0,
                quad: Default::default(),
            };
            let material = ParticleFluidV1 {
                normal_instance: 6,
                normal_width: 1,
                normal_height: 1,
                normal_pixels: normal.as_ptr(),
                normal_pixel_bytes: 4,
                alpha_cutoff: 0.1,
                clip_alpha_opacity: 0.2,
                specular_scale: 0.3,
                refraction_distortion_scale: 15.,
                edge_darkening: -0.5,
                multiply_value: 1.5,
                additive_value: 0.05,
            };
            visit(context, &packet, std::ptr::null(), -1, &material);
            // A material of another shader is still left out.
            visit(context, &packet, std::ptr::null(), -1, std::ptr::null());
            2
        }
        let frame = Frame::read(Reader::V8(foam), 1, false, projection(), &|p, _| Some(p))?
            .context("expected foam")?;
        let normal = (oh_formats::types::DDS, 0, 6);
        let blends: Vec<_> = frame.sprites.iter().map(|s| s.blend).collect();
        assert_eq!(
            blends,
            [ParticleBlend::Fluid(oh_render::preview::ParticleFluid {
                normal,
                alpha_cutoff: 0.1,
                opacity: 0.2,
                distortion: 15.,
                highlight: 0.3,
                edge_darkening: -0.5,
                multiply: 1.5,
                add: 0.05,
                light: ([0., 1., 0.], [0.5; 3]),
            })]
        );
        assert_eq!(frame.unsupported, 1);
        assert_eq!(frame.images[&normal].data, [128, 128, 255, 255]);
        assert_eq!(frame.images[&frame.sprites[0].key].data, [11, 22, 33, 44]);
        Ok(())
    }

    /// Build arrows, target markers, dark fairy dust and puddle splashes.
    #[test]
    fn every_read_draw_mode_keeps_its_blending() -> Result<()> {
        extern "C" fn modes(visitor: Option<ParticleVisitorV2>, context: *mut c_void) -> isize {
            let visit = visitor.unwrap();
            let pixels = [11, 22, 33, 44];
            let mut packet = ParticlePacketV2 {
                base: sprite(&pixels),
                velocity: [0.; 3],
                velocity_stretch: 0.,
                align_mode: 0,
                emitter_axes: [[1., 0., 0.], [0., 1., 0.]],
            };
            for (mode, argument) in [
                (0xc1, 0.),
                (0xc2, 0.),
                (0xc5, 0.),
                (0xc6, 0.),
                (0xcb, 0.125),
                (0xd1, 0.),
                // An opacity that is no number, and modes without a reading.
                (0xcb, f32::NAN),
                (0xc7, 0.),
                (0xd0, 0.),
            ] {
                packet.base.mode = mode;
                packet.base.mode_word = f32::to_bits(argument);
                visit(context, &packet);
            }
            9
        }
        let frame = Frame::read(Reader::V2(modes), 1, false, projection(), &|p, _| Some(p))?
            .context("expected sprites")?;
        let blends: Vec<_> = frame.sprites.iter().map(|s| s.blend).collect();
        use ParticleBlend::*;
        assert_eq!(
            blends,
            [
                AlphaBehind,
                AlphaOnTop,
                AdditiveBehind,
                AdditiveOnTop,
                Clipped(0.125),
                Subtractive
            ]
        );
        assert_eq!(frame.unsupported, 3);
        Ok(())
    }

    #[test]
    fn v2_selects_the_camera_draw_by_orientation_and_material_across_images() -> Result<()> {
        extern "C" fn mixed(visitor: Option<ParticleVisitorV2>, context: *mut c_void) -> isize {
            let visit = visitor.expect("test visitor");
            let pixels = [11, 22, 33, 44];
            let mut packet = ParticlePacketV2 {
                base: sprite(&pixels),
                velocity: [1., 2., 3.],
                velocity_stretch: 0.,
                align_mode: 0,
                emitter_axes: [[1., 0., 0.], [0., 1., 0.]],
            };
            packet.base.primary = 42;
            packet.base.uv = [0.25, 0., 0.5, 1.];
            packet.base.rotation = 0.75;
            visit(context, &packet);
            packet.base.primary = 43;
            let other = [55, 66, 77, 88];
            packet.base.pixels = other.as_ptr();
            visit(context, &packet);
            // Unsupported draw rows must be rejected before touching image data.
            packet.base = sprite(&pixels);
            packet.base.pixels = std::ptr::null();
            packet.align_mode = 8;
            visit(context, &packet);
            packet.align_mode = 0;
            packet.base.mode = 0xc7;
            visit(context, &packet);
            packet.base.mode = 0xc4;
            packet.base.flags = 0;
            visit(context, &packet);
            5
        }

        let frame = Frame::read(Reader::V2(mixed), 1, false, projection(), &|p, _| Some(p))?
            .context("expected an available V2 frame")?;
        assert!(frame.traced.is_empty());
        assert_eq!(frame.unsupported, 3);
        assert_eq!(frame.sprites.len(), 2);
        assert_eq!(frame.images.len(), 2);
        let first = &frame.sprites[0];
        assert_eq!(first.key.2, 42);
        assert_eq!(first.uv, [0.25, 0., 0.5, 1.]);
        assert_eq!(first.rotation, 0.75);
        assert_eq!(frame.images[&first.key].data, [11, 22, 33, 44]);
        assert_eq!(frame.images[&frame.sprites[1].key].data, [55, 66, 77, 88]);
        Ok(())
    }

    #[test]
    fn v3_lights_an_entire_attached_group_by_its_parent_even_across_room_boundaries() -> Result<()>
    {
        extern "C" fn mixed(visitor: Option<ParticleVisitorV3>, context: *mut c_void) -> isize {
            let visit = visitor.expect("test visitor");
            let pixels = [11, 22, 33, 44];
            let mut packet = ParticlePacketV3 {
                base: ParticlePacketV2 {
                    base: sprite(&pixels),
                    velocity: [0.; 3],
                    velocity_stretch: 0.,
                    align_mode: 0,
                    emitter_axes: [[1., 0., 0.], [0., 1., 0.]],
                },
                attached_to: 0x1_0000_0002,
            };
            packet.base.base.flags = 0;
            visit(context, &packet);
            packet.base.base.position = [8., -1., 7.];
            visit(context, &packet);
            packet.attached_to = 2;
            visit(context, &packet);
            3
        }
        let projection = Projection {
            light_at: &|_, parent| (parent == 0x1_0000_0002).then_some([0.1, 0.2, 0.3]),
            ..projection()
        };
        let frame = Frame::read(Reader::V3(mixed), 1, true, projection, &|p, _| Some(p))?
            .context("expected an available V3 frame")?;
        assert_eq!(frame.unsupported, 1);
        assert_eq!(frame.sprites.len(), 2);
        for sprite in frame.sprites {
            assert_eq!(sprite.light, Some([0.1, 0.2, 0.3]));
        }
        Ok(())
    }

    #[test]
    fn v7_discerns_batch_ids_without_changing_texture_or_owner() -> Result<()> {
        extern "C" fn mixed(
            visitor: Option<oh_scriptcore::particle_frame::ParticleVisitorV6>,
            _: Option<oh_scriptcore::particle_frame::TimedModelVisitorV1>,
            mosaic: Option<oh_scriptcore::particle_frame::MosaicVisitorV1>,
            context: *mut c_void,
        ) -> isize {
            let visit = visitor.unwrap();
            let pixels = [255; 4];
            let mut packet = ParticlePacketV4 {
                base: ParticlePacketV3 {
                    base: ParticlePacketV2 {
                        base: sprite(&pixels),
                        velocity: [0.; 3],
                        velocity_stretch: 0.,
                        align_mode: 0,
                        emitter_axes: [[0.; 3]; 2],
                    },
                    attached_to: 15,
                },
                ribbon: 0,
                quad: RibbonQuad::default(),
            };
            for batch in [7, -5] {
                visit(context, &packet, std::ptr::null(), batch);
            }
            // PickParticle uses the alpha draw mode, unlike the additive sprites.
            packet.base.base.base.mode = 0xc0;
            packet.base.base.base.flags = 0x80;
            visit(context, &packet, std::ptr::null(), 17);
            mosaic.unwrap()(context, 0x8765_4321_fedc_ba98);
            4
        }
        let frame =
            Frame::read(Reader::V7(mixed), 1, false, projection(), &|p, _| Some(p))?.unwrap();
        assert_eq!(
            frame.mosaic_targets,
            BTreeSet::from([0x8765_4321_fedc_ba98])
        );
        assert_eq!(frame.unsupported, 0);
        assert_eq!(frame.images.len(), 1);
        assert_eq!(frame.sprites.len(), 2);
        assert!(frame
            .sprites
            .iter()
            .all(|sprite| sprite.blend == ParticleBlend::Additive));
        assert_eq!(frame.sprites[0].key, frame.sprites[1].key);
        assert_eq!(
            [frame.sprites[0].batch_id, frame.sprites[1].batch_id],
            [7, -5]
        );
        assert_eq!(frame.masks.len(), 1);
        let (owner, mask) = &frame.masks[0];
        assert_eq!((*owner, mask.batch_id), (9, 17));
        assert_eq!(mask.key, frame.sprites[0].key);
        assert_eq!(mask.blend, ParticleBlend::Alpha);
        Ok(())
    }

    #[test]
    fn v6_keeps_the_authored_draw_and_copies_overridden_images_during_the_visit() -> Result<()> {
        use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
        use oh_scriptcore::ui_image_frame::{UiImageKeyV1, UiImageV1};
        extern "C" fn mixed(
            visitor: Option<oh_scriptcore::particle_frame::ParticleVisitorV5>,
            _: Option<oh_scriptcore::particle_frame::TimedModelVisitorV1>,
            context: *mut c_void,
        ) -> isize {
            let visit = visitor.unwrap();
            let pixels = [255; 4];
            let mut packet = ParticlePacketV4 {
                base: ParticlePacketV3 {
                    base: ParticlePacketV2 {
                        base: sprite(&pixels),
                        velocity: [0.; 3],
                        velocity_stretch: 0.,
                        align_mode: 0,
                        emitter_axes: [[0.; 3]; 2],
                    },
                    attached_to: 15,
                },
                ribbon: 0,
                quad: RibbonQuad::default(),
            };
            visit(context, &packet, std::ptr::null());
            let mut png = Vec::new();
            PngEncoder::new(&mut png)
                .write_image(&[25, 50, 75, 128], 1, 1, ExtendedColorType::Rgba8)
                .unwrap();
            let mut image = ParticleImageV1 {
                image: UiImageV1 {
                    thumbnail_state: 2,
                    key: UiImageKeyV1 {
                        type_id: 1,
                        group: 2,
                        instance: 3,
                    },
                    ..Default::default()
                },
                bytes: png.as_ptr(),
                len: png.len(),
            };
            visit(context, &packet, &image);
            png.fill(0);
            packet.base.base.base.flags = 0x80;
            packet.base.base.base.mode = 0xc0;
            image.image.thumbnail_state = 3;
            image.image.key.instance = 4;
            image.bytes = std::ptr::null();
            image.len = 0;
            visit(context, &packet, &image);
            image.image.thumbnail_state = 0;
            image.image.key = UiImageKeyV1 {
                type_id: oh_formats::types::DDS,
                group: 12,
                instance: 5,
            };
            visit(context, &packet, &image);
            image.image.key.instance = 0;
            visit(context, &packet, &image);
            5
        }
        let mut frame =
            Frame::read(Reader::V6(mixed), 1, false, projection(), &|p, _| Some(p))?.unwrap();
        assert!(frame.sprites.iter().all(|sprite| sprite.batch_id == -1));
        assert_eq!(frame.sprites.len(), 2);
        assert_eq!(frame.images[&frame.sprites[0].key].data, [255; 4]);
        assert_eq!(frame.sprites[1].key, (1, 2, 3));
        assert_eq!(frame.images[&(1, 2, 3)].data, [25, 50, 75, 128]);
        assert_eq!(frame.masks.len(), 2);
        assert_eq!(frame.requests[&(1, 2, 4)].thumbnail_state, 3);
        assert_eq!(
            frame.requests[&(oh_formats::types::DDS, 12, 5)].thumbnail_state,
            0
        );
        frame.discard_missing();
        assert!(frame.masks.is_empty());
        assert!(frame.unresolved_emitters);
        assert_eq!(frame.sprites.len(), 2);
        Ok(())
    }

    #[test]
    fn v4_preserves_trail_vertices_and_mix_order_in_lot_space() -> Result<()> {
        extern "C" fn mixed(
            visitor: Option<oh_scriptcore::particle_frame::ParticleVisitorV4>,
            context: *mut c_void,
        ) -> isize {
            let visit = visitor.unwrap();
            let pixels = [255; 4];
            let mut packet = ParticlePacketV4 {
                base: ParticlePacketV3 {
                    base: ParticlePacketV2 {
                        base: sprite(&pixels),
                        velocity: [0.; 3],
                        velocity_stretch: 0.,
                        align_mode: 0,
                        emitter_axes: [[0.; 3]; 2],
                    },
                    attached_to: 15,
                },
                ribbon: 0,
                quad: RibbonQuad::default(),
            };
            visit(context, &packet);
            packet.base.base.base.mode = 0xc0;
            packet.base.base.base.flags = 0;
            packet.ribbon = 1;
            packet.quad.corners = [[0., 0., 1.], [0., 1., 1.], [2., 0., 1.], [2., 1., 1.]];
            packet.quad.colors = [[1.; 4], [1.; 4], [0.25; 4], [0.25; 4]];
            visit(context, &packet);
            packet.ribbon = 0;
            visit(context, &packet);
            for layer in [1, 3] {
                packet.base.base.base.layer = layer;
                visit(context, &packet);
            }
            packet.base.base.base.flags = 1;
            packet.base.base.base.layer = 2;
            visit(context, &packet);
            6
        }
        let projection = Projection {
            light_at: &|_, parent| (parent == 15).then_some([0.5; 3]),
            ..projection()
        };
        let frame = Frame::read(Reader::V4(mixed), 1, false, projection, &|[x, y, z], _| {
            Some([z + 1., y, -x])
        })?
        .context("missing mixed frame")?;
        assert_eq!(frame.unsupported, 0);
        assert_eq!(frame.images.len(), 1);
        assert_eq!(frame.sprites.len(), 6);
        assert_eq!(frame.sprites[0].blend, ParticleBlend::Additive);
        assert_eq!(frame.sprites[5].blend, ParticleBlend::Alpha);
        assert!(frame.sprites[5].light.is_none());
        assert_eq!(frame.sprites[1].blend, ParticleBlend::Alpha);
        assert_eq!(frame.sprites[2].blend, ParticleBlend::Alpha);
        assert_eq!(frame.sprites[1].light, Some([0.5; 3]));
        let strip = frame.sprites[1].ribbon.context("missing ribbon")?;
        assert_eq!(strip[0], ([2., 0., 0.], [1.; 4]));
        assert_eq!(strip[3], ([2., 1., -2.], [0.25; 4]));
        assert!(frame.sprites[2].ribbon.is_none());
        Ok(())
    }

    #[test]
    fn a_picture_on_the_ground_is_drawn_without_a_known_light() -> Result<()> {
        extern "C" fn ground(
            visitor: Option<oh_scriptcore::particle_frame::ParticleVisitorV4>,
            context: *mut c_void,
        ) -> isize {
            let pixels = [255; 4];
            let mut base = sprite(&pixels);
            base.mode = 0xc3;
            let packet = ParticlePacketV4 {
                base: ParticlePacketV3 {
                    base: ParticlePacketV2 {
                        base,
                        velocity: [0.; 3],
                        velocity_stretch: 0.,
                        align_mode: 0,
                        emitter_axes: [[0.; 3]; 2],
                    },
                    attached_to: 0,
                },
                ribbon: 1,
                quad: RibbonQuad {
                    corners: [[0., 0., 0.], [0., 0., 1.], [1., 0., 0.], [1., 0., 1.]],
                    colors: [[1.; 4]; 4],
                },
            };
            visitor.unwrap()(context, &packet);
            1
        }
        let frame = Frame::read(Reader::V4(ground), 1, false, projection(), &|at, _| {
            Some(at)
        })?
        .context("missing ground frame")?;
        assert_eq!((frame.sprites.len(), frame.unsupported), (1, 0));
        let strip = &frame.sprites[0];
        assert_eq!(strip.blend, ParticleBlend::Cutout);
        assert!(strip.light.is_none() && strip.ribbon.is_some());
        Ok(())
    }

    #[test]
    fn v2_projects_velocity_and_rotates_the_local_frame_without_translation() -> Result<()> {
        let pixels = [255; 4];
        let mut packet = ParticlePacketV2 {
            base: sprite(&pixels),
            velocity: [1., 2., 3.],
            velocity_stretch: 0.25,
            align_mode: 5,
            emitter_axes: [[1., 0., 0.], [0., 1., 0.]],
        };
        let projection = Projection {
            local_vector: &|v| glam::Vec3::new(v.z, v.y, -v.x),
            light_at: &|p, _| (p[0] > 0.).then_some([0.2, 0.4, 0.8]),
            ..projection()
        };
        packet.base.flags = 0;
        let project = |packet: &ParticlePacketV2, x| {
            projection.project(&packet.base, Some(packet), None, [x, 0., 0.], 0)
        };
        assert!(project(&packet, -1.)?.is_none());
        let lit = project(&packet, 1.)?.context("exterior light")?;
        assert_eq!(lit.light, Some([0.2, 0.4, 0.8]));
        let basis = lit.basis.context("emitter axes")?;
        assert_eq!(basis.axes, [[0., 0., -1.], [0., 1., 0.]]);
        assert_eq!(basis.velocity, [3., 2., -1.]);
        assert_eq!(basis.stretch, 0.25);
        packet.align_mode = 1;
        packet.velocity_stretch = 0.;
        let flat = project(&packet, 1.)?.unwrap().basis.unwrap();
        assert_eq!(flat.axes, basis.axes);
        packet.align_mode = 6;
        packet.base.flags = 1;
        let upright = project(&packet, -1.)?.unwrap().basis.unwrap();
        assert_eq!(upright.axes, [[-1. / 1.1, 0., 0.], [0., 1., 0.]]);
        packet.align_mode = 0;
        packet.velocity_stretch = 0.125;
        packet.base.flags = 0x21;
        let camera = project(&packet, 1.)?.unwrap();
        assert!(camera.light.is_none());
        assert_eq!(camera.basis.unwrap().axes, projection.camera_axes);
        packet.base.flags = 0x41;
        assert!(project(&packet, 1.)?.is_none());
        Ok(())
    }

    #[test]
    #[ignore = "requires installed content, the saved Aurora Skies slot, a matching ScriptCore DLL and GPU"]
    fn publishes_actual_object_draws_in_the_selected_saved_lot() -> Result<()> {
        use crate::saved_scene::{LiveSceneSources, SavedSceneRenderer};
        use oh_scriptcore::SavedLotSelection;
        use std::{
            path::PathBuf,
            time::{Duration, Instant},
        };

        let game = PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("missing game installation")?,
        );
        let save =
            PathBuf::from(std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing save slot")?);
        let dll = std::env::var_os("OPENHOOD_NATIVE_LIBRARY").context("missing native DLL")?;
        // SAFETY: the fixture specifies the locally built ABI-compatible ScriptCore DLL.
        let library = unsafe { libloading::Library::new(dll) }?;
        let live = LiveSceneSources::load(&library)?;
        let selected = SavedLotSelection::open(&save)?;
        let mut gpu = SavedSceneRenderer::open()?;
        let started = Instant::now();
        loop {
            gpu.open_now(&game, &selected, Some(live))?;
            let frame = gpu.draw(&game, &selected, Some((live, None)))?;
            let status = &frame.status;
            if status.drawn > 0 && status.object_draw_calls > 0 {
                let (_, lot, ..) = &gpu.lots[&selected.key.instance];
                // Original Camera.PersistedData in this Aurora slot.
                let saved_eye = [965.0207, 25.39973, 1720.4142];
                let saved_target = [971.1907, 12.642595, 1720.2191];
                let camera = lot.view_from_world_pose(saved_eye, saved_target, gpu.target.size)?;
                let (eye, forward) = lot
                    .camera_world_view(&camera)
                    .context("missing saved world origin")?;
                ensure!(glam::Vec3::from_array(eye)
                    .abs_diff_eq(glam::Vec3::from_array(saved_eye), 0.001));
                let expected_forward = (glam::Vec3::from_array(saved_target)
                    - glam::Vec3::from_array(saved_eye))
                .normalize();
                ensure!(glam::Vec3::from_array(forward).abs_diff_eq(expected_forward, 0.0001));
                let local = lot
                    .particle_position(eye, false)
                    .context("invalid restored camera")?;
                for (actual, expected) in local.into_iter().zip(camera.eye()) {
                    ensure!(
                        (actual - expected).abs() < 0.001,
                        "world-space camera did not round-trip"
                    );
                }
                let local_forward = lot.world_vector_to_lot(glam::Vec3::from_array(forward));
                let expected = (glam::Vec3::from_array(camera.target())
                    - glam::Vec3::from_array(camera.eye()))
                .normalize();
                ensure!(
                    local_forward.abs_diff_eq(expected, 0.0001),
                    "world-space forward did not round-trip"
                );
                eprintln!("Saved lot {:016X}, completed frame {}, {} rendered instances in {} object draws, {} assets pending, particle reader available {}", selected.key.instance, frame.number, status.drawn, status.object_draw_calls, status.pending_resources, gpu.particles.telemetry.available);
                return Ok(());
            }
            ensure!(
                started.elapsed() < Duration::from_secs(180),
                "saved object draw timeout: {} drawn, {} draw calls, {} loading, {} pending",
                status.drawn,
                status.object_draw_calls,
                status.loading,
                status.pending_resources
            );
        }
    }
}
