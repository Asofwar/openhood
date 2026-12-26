use std::{cell::OnceCell, sync::mpsc, time::Duration};

use super::sea::WaterKind;
use super::*;
use crate::preview::ViewFrustum;

const HIT: TextureFormat = TextureFormat::Rgba32Uint;
const INSTANCE: u32 = 1 << 31;

/// A reference into the very same scene batches as the color pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickedGeometry {
    Surface {
        index: usize,
        part: usize,
    },
    /// Absolute index into the shared transform stream, including the batch offset.
    Instance(usize),
    /// Full scene owner of a pick-only Swarm sprite.
    Particle(u64),
}

/// Position in the renderer's scene space before conversion to game coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickSample {
    pub geometry: PickedGeometry,
    pub position: [f32; 3],
}

enum Hits {
    Pixel([u32; 4]),
    Coverage(std::collections::BTreeMap<u32, [u8; 4]>),
}

/// How long an answer may stay out after the device wait is over.
const PATIENCE: Duration = Duration::from_secs(5);

/// The answer that the map callback of one submission sends.
///
/// The window shares the device with the render worker, and wgpu runs a callback on the
/// thread whose poll or submission collected it, after releasing its locks. A device wait
/// on this thread can therefore end while the other one still has to run the callback.
struct Readback {
    answer: mpsc::Receiver<Result<Hits>>,
    hits: OnceCell<Result<Hits>>,
}

impl Readback {
    fn channel() -> (mpsc::Sender<Result<Hits>>, Self) {
        let (send, answer) = mpsc::channel();
        let hits = OnceCell::new();
        (send, Self { answer, hits })
    }

    /// Wait for the callback. A dropped callback is an error at once, a stuck one after
    /// `patience`. The inner result is that of the map.
    fn wait(&self, patience: Duration) -> Result<&Result<Hits>> {
        if let Some(hits) = self.hits.get() {
            return Ok(hits);
        }
        let answer = self.answer.recv_timeout(patience)?;
        Ok(self.hits.get_or_init(|| answer))
    }
}

/// Bounds of fragments passing both alpha and depth tests, in screen bytes.
fn coverage_bounds(bytes: &[u8]) -> Hits {
    let mut bounds = std::collections::BTreeMap::<u32, [u8; 4]>::new();
    for (index, pixel) in bytes.as_chunks::<16>().0.iter().enumerate() {
        let id = u32::from_ne_bytes([pixel[12], pixel[13], pixel[14], pixel[15]]);
        if id == 0 {
            continue;
        }
        let (x, y) = (index as u8, (index >> 8) as u8);
        let rect = bounds.entry(id).or_insert([x, y, x, y]);
        rect[0] = rect[0].min(x);
        rect[1] = rect[1].min(y);
        rect[2] = rect[2].max(x);
        rect[3] = rect[3].max(y);
    }
    Hits::Coverage(bounds)
}

/// Replays the visible geometry at the pointed pixel. All attachments,
/// pipelines and the 16-byte readback live across requests, outside the idle path.
pub struct ScenePicker {
    color: TextureView,
    depth: TextureView,
    readback: Buffer,
    pending: Option<Readback>,
    surfaces: Vec<PickedGeometry>,
    crop: Buffer,
    binding: BindGroup,
    pipelines: Pipelines,
}

struct Pipelines {
    surface: RenderPipeline,
    baked: RenderPipeline,
    instance: RenderPipeline,
    atlas: RenderPipeline,
    fullbright_surface: RenderPipeline,
    fullbright_instance: RenderPipeline,
    water: RenderPipeline,
    particle: RenderPipeline,
}

impl ScenePicker {
    /// Create lazily on first input, using the scene's material and view layouts.
    pub fn new(device: &Device, preview: &PreviewRenderer) -> Self {
        Self::with_side(device, preview, 1)
    }

    /// The photographic extent uses one sample per representable screen byte.
    pub fn for_coverage(device: &Device, preview: &PreviewRenderer) -> Self {
        Self::with_side(device, preview, 256)
    }

    fn with_side(device: &Device, preview: &PreviewRenderer, side: u32) -> Self {
        let crop = device.create_buffer(&BufferDescriptor {
            label: Some("Pick viewport"),
            size: 48,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Pick viewport layout"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: BufferSize::new(48),
                },
                count: None,
            }],
        });
        let binding = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Pick viewport"),
            layout: &layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: crop.as_entire_binding(),
            }],
        });
        let color = image(
            device,
            [side; 2],
            HIT,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        );
        let depth = image(device, [side; 2], DEPTH, TextureUsages::RENDER_ATTACHMENT);
        Self {
            color: color.create_view(&Default::default()),
            depth: depth.create_view(&Default::default()),
            readback: device.create_buffer(&BufferDescriptor {
                label: Some("Scene pick result"),
                size: 16 * u64::from(side).pow(2),
                usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            pending: None,
            surfaces: Vec::new(),
            crop,
            binding,
            pipelines: Pipelines::new(device, preview, &layout),
        }
    }

    /// Call immediately after drawing these batches, before any other view rewrites
    /// the shared camera or instance buffers. The caller's normal device poll completes
    /// the readback, and must come before the answer is read or the next view is submitted.
    /// The pointer uses normalized coordinates from the upper left.
    pub fn submit(
        &mut self,
        gpu: (&Device, &Queue),
        preview: &PreviewRenderer,
        view: (&CameraView, [u32; 2], Option<&SceneProbe>),
        scene: &SceneBatches<'_>,
        cursor: [f32; 2],
    ) -> Result<()> {
        self.submit_with_particles(gpu, preview, view, scene, cursor, None)
    }

    /// Include dedicated Swarm pick masks in the same one-pixel depth pass.
    pub fn submit_with_particles(
        &mut self,
        (device, queue): (&Device, &Queue),
        preview: &PreviewRenderer,
        (camera, size, probe): (&CameraView, [u32; 2], Option<&SceneProbe>),
        scene: &SceneBatches<'_>,
        [u, v]: [f32; 2],
        particles: Option<&ParticlePass>,
    ) -> Result<()> {
        if let Some(previous) = &self.pending {
            // Its callback also unmaps the buffer that this view is copied to.
            let _ = previous
                .wait(PATIENCE)
                .context("previous pick still pending")?;
        }
        ensure!(
            (0.0..1.0).contains(&u) && (0.0..1.0).contains(&v) && !size.contains(&0),
            "invalid pick viewport"
        );
        let [width, height] = size.map(|pixels| pixels as f32);
        let center = |value: f32, pixels: f32| ((value * pixels).floor() + 0.5) / pixels;
        let coverage = self.color.texture().width() > 1;
        let crop = if coverage {
            [0., 0., 1., 1.]
        } else {
            [
                2.0 * center(u, width) - 1.0,
                1.0 - 2.0 * center(v, height),
                width,
                height,
            ]
        };
        let [x, y, z] = camera.eye();
        // Intersect the two clip-space planes x/w=u and y/w=v in scene space.
        let mut m = glam::Mat4::from_cols_array_2d(&camera.matrix).transpose();
        let horizontal = m.x_axis - crop[0] * m.w_axis;
        let vertical = m.y_axis - crop[1] * m.w_axis;
        let ray = horizontal
            .truncate()
            .cross(vertical.truncate())
            .extend(if coverage { 1. } else { 0. })
            .to_array();
        m.x_axis = horizontal * crop[2];
        m.y_axis = vertical * crop[3];
        let frustum = ViewFrustum::from_projection(m.transpose().to_cols_array_2d());
        queue.write_buffer(
            &self.crop,
            0,
            bytemuck::bytes_of(&[crop, [x, y, z, 1.0], ray]),
        );
        self.surfaces.clear();
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = scene::color_pass(
                &mut encoder,
                &self.color,
                &self.depth,
                "Scene pick",
                Color::TRANSPARENT,
                None,
            );
            pass.set_bind_group(0, &preview.view, &[]);
            pass.set_bind_group(2, &self.binding, &[]);
            let mut draw = PickDraw {
                pass,
                preview,
                pipelines: &self.pipelines,
                slots: &mut self.surfaces,
                frustum,
                gamma: camera.gamma_curve().is_some(),
                bloom: camera.bloom_high_resolution().is_some(),
                probe: probe.and_then(SceneProbe::captured_cube).is_some(),
            };
            draw.scene(scene)?;
            if let Some(particles) = particles {
                particles.draw_masks(&mut draw.pass, &self.pipelines.particle, |owner| {
                    register(draw.slots, PickedGeometry::Particle(owner))
                })?;
            }
        }
        let color = self.color.texture();
        encoder.copy_texture_to_buffer(
            color.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: TexelCopyBufferLayout {
                    bytes_per_row: coverage.then(|| color.width() * 16),
                    ..Default::default()
                },
            },
            color.size(),
        );
        let (send, pending) = Readback::channel();
        self.pending = Some(pending);
        let pixel = self.readback.clone();
        encoder.map_buffer_on_submit(&self.readback, MapMode::Read, .., move |status| {
            let result = status.map_err(anyhow::Error::from).and_then(|()| {
                let words = pixel.slice(..).get_mapped_range().map(|v| {
                    if coverage {
                        coverage_bounds(&v)
                    } else {
                        Hits::Pixel(bytemuck::pod_read_unaligned(&v))
                    }
                });
                pixel.unmap();
                Ok(words?)
            });
            let _ = send.send(result);
        });
        queue.submit([encoder.finish()]);
        Ok(())
    }

    /// Decode the readback of a completed device wait. An empty sample is distinct from a failed map.
    pub fn sample(&self) -> Result<Option<PickSample>> {
        let Some(pending) = &self.pending else {
            return Ok(None);
        };
        let Hits::Pixel(words) = pending
            .wait(PATIENCE)
            .context("pick is still pending")?
            .as_ref()
            .map_err(|error| anyhow::anyhow!("read scene pick: {error}"))?
        else {
            anyhow::bail!("coverage does not contain a cursor position")
        };
        decode(*words, &self.surfaces)
    }

    /// Visit rectangles as inclusive [left, top, right, bottom] in the 0..=255 grid.
    pub fn visit_coverage(&self, mut visit: impl FnMut(PickedGeometry, [u8; 4])) -> Result<()> {
        let Some(pending) = &self.pending else {
            return Ok(());
        };
        let Hits::Coverage(rows) = pending
            .wait(PATIENCE)
            .context("coverage is still pending")?
            .as_ref()
            .map_err(|e| anyhow::anyhow!("read scene coverage: {e}"))?
        else {
            anyhow::bail!("cursor sample does not contain scene coverage")
        };
        for (&id, &bounds) in rows {
            if let Some(hit) = decode([0, 0, 0, id], &self.surfaces)? {
                visit(hit.geometry, bounds);
            }
        }
        Ok(())
    }
}

fn decode([x, y, z, key]: [u32; 4], slots: &[PickedGeometry]) -> Result<Option<PickSample>> {
    if key == 0 {
        return Ok(None);
    }
    let geometry = if key & INSTANCE != 0 {
        PickedGeometry::Instance((key & !INSTANCE) as usize)
    } else {
        *slots
            .get((key - 1) as usize)
            .context("unknown picked surface")?
    };
    let position = [x, y, z].map(f32::from_bits);
    ensure!(
        position.into_iter().all(f32::is_finite),
        "invalid pick position"
    );
    Ok(Some(PickSample { geometry, position }))
}

#[test]
fn coverage_unites_surviving_fragments_without_the_background() {
    let mut pixels = vec![[0u32; 4]; 512];
    pixels[1][3] = INSTANCE;
    pixels[256 + 4][3] = INSTANCE;
    pixels[255][3] = 7;
    let Hits::Coverage(rects) = coverage_bounds(bytemuck::cast_slice(&pixels)) else {
        panic!()
    };
    assert_eq!(rects.len(), 2);
    assert_eq!(rects[&INSTANCE], [1, 0, 4, 1]);
    assert_eq!(rects[&7], [255, 0, 255, 0]);
}

enum Stream {
    Surface(usize),
    Instances(Range<u32>),
}

struct PickDraw<'a, 'pass> {
    pass: RenderPass<'pass>,
    preview: &'a PreviewRenderer,
    pipelines: &'a Pipelines,
    slots: &'a mut Vec<PickedGeometry>,
    frustum: Option<ViewFrustum>,
    gamma: bool,
    bloom: bool,
    probe: bool,
}

impl PickDraw<'_, '_> {
    fn scene(&mut self, scene: &SceneBatches<'_>) -> Result<()> {
        // Preserve the color pass order for equal-depth fragments.
        for mirrors in [false, true] {
            for (index, batch) in scene.surfaces.iter().enumerate() {
                if (mirrors && batch.mesh.mirrors.is_none())
                    || !self.visible(batch.mesh, &Instance::IDENTITY)
                {
                    continue;
                }
                self.mesh(
                    batch.mesh,
                    batch.parts,
                    Stream::Surface(index),
                    mirrors,
                    false,
                )?;
            }
            if let Some(objects) = &scene.objects {
                self.pass
                    .set_vertex_buffer(1, objects.buffer.buffer.slice(..));
                if let Some(atlas) = &objects.buffer.billboards {
                    self.pass.set_vertex_buffer(2, atlas.slice(..));
                }
                for batch in objects.batches {
                    if batch.opacity <= 0. || (mirrors && batch.mesh.mirrors.is_none()) {
                        continue;
                    }
                    // Trim both ends without changing absolute instance indices.
                    let mut range = batch.instances.clone();
                    ensure!(
                        range.end as usize <= objects.transforms.len(),
                        "invalid pick instance range"
                    );
                    let visible =
                        |i: &u32| self.visible(batch.mesh, &objects.transforms[*i as usize]);
                    let Some(first) = range.find(visible) else {
                        continue;
                    };
                    let last = range.rfind(visible).unwrap_or(first);
                    self.mesh(
                        batch.mesh,
                        None,
                        Stream::Instances(first..last + 1),
                        mirrors,
                        objects.buffer.billboards.is_some(),
                    )?;
                }
            }
        }
        for (index, batch) in scene.surfaces.iter().enumerate() {
            // The kind of hit of a lot's own water is not established, so the
            // ground below it still answers.
            if let Some(sea) = batch
                .mesh
                .sea_surface
                .as_ref()
                .filter(|sea| matches!(sea.kind, WaterKind::Sea))
            {
                self.pass.set_pipeline(&self.pipelines.water);
                self.pass.set_bind_group(1, &sea.binding, &[]);
                self.bind(batch.mesh);
                for (part, range) in batch.mesh.draws.iter().enumerate() {
                    if batch.parts.is_none_or(|parts| parts.contains(&part)) {
                        self.draw(range, &Stream::Surface(index), part)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn visible(&self, mesh: &GpuMesh, instance: &Instance) -> bool {
        // The uploaded bounds apply only to immutable vertices. Animated meshes
        // must use the actual compute output even far outside their rest bounds.
        mesh.vertex.usage().contains(BufferUsages::STORAGE)
            || self.frustum.as_ref().is_none_or(|frustum| {
                frustum.sphere_visible(
                    instance.transform_point(mesh.center.to_array()),
                    instance.transform_radius(mesh.radius),
                )
            })
    }

    fn bind(&mut self, mesh: &GpuMesh) {
        self.pass.set_vertex_buffer(0, mesh.vertex.slice(..));
        self.pass
            .set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
    }

    fn mesh(
        &mut self,
        mesh: &GpuMesh,
        parts: Option<&[usize]>,
        stream: Stream,
        mirrors: bool,
        atlas: bool,
    ) -> Result<()> {
        if mesh.sea_surface.is_some() {
            return Ok(());
        }
        let p = self.pipelines;
        let surface = matches!(stream, Stream::Surface(_));
        if mirrors {
            let Some(mirror) = mesh
                .mirrors
                .as_ref()
                .filter(|m| self.probe || m.cube.is_some())
            else {
                return Ok(());
            };
            self.bind(mesh);
            self.pass
                .set_pipeline(if surface { &p.surface } else { &p.instance });
            self.pass.set_bind_group(1, &self.preview.neutral, &[]);
            for &part in &mirror.ordinals {
                if parts.is_none_or(|parts| parts.contains(&part)) {
                    self.draw(&mesh.draws[part], &stream, part)?;
                }
            }
            return Ok(());
        }
        self.bind(mesh);
        let regular = if surface {
            if mesh.is_baked_lot {
                &p.baked
            } else {
                &p.surface
            }
        } else if atlas {
            &p.atlas
        } else {
            &p.instance
        };
        let special = self.gamma
            && !(surface && (mesh.is_terrain || mesh.terrain_paint.is_some() || mesh.is_baked_lot));
        let mut part = |part: usize| -> Result<()> {
            let range = mesh.draws.get(part).context("unknown pick part")?;
            if !mesh.catches_pointer(part) {
                return Ok(());
            }
            let fullbright = mesh
                .fullbright
                .as_ref()
                .filter(|_| special)
                .and_then(|m| m.parts[part].as_ref());
            let (pipeline, binding) = if let Some(fullbright) = fullbright {
                (
                    if surface {
                        &p.fullbright_surface
                    } else {
                        &p.fullbright_instance
                    },
                    fullbright,
                )
            } else if let Some(binding) = mesh
                .interior_lightmaps
                .as_ref()
                .filter(|_| special)
                .and_then(|m| m.parts[part].as_ref())
            {
                (if surface { &p.surface } else { &p.instance }, binding)
            } else {
                (regular, self.preview.solid_binding(mesh, part, self.bloom))
            };
            self.pass.set_pipeline(pipeline);
            self.pass.set_bind_group(1, binding, &[]);
            self.draw(range, &stream, part)
        };
        match parts {
            Some(parts) => parts.iter().copied().try_for_each(&mut part),
            None => (0..mesh.draws.len()).try_for_each(part),
        }
    }

    fn draw(&mut self, range: &Range<u32>, stream: &Stream, part: usize) -> Result<()> {
        if range.is_empty() {
            return Ok(());
        }
        let instances = match stream {
            Stream::Surface(index) => register(
                self.slots,
                PickedGeometry::Surface {
                    index: *index,
                    part,
                },
            )?,
            Stream::Instances(instances) => {
                ensure!(instances.end <= INSTANCE, "instance pick key overflow");
                instances.clone()
            }
        };
        self.pass.draw_indexed(range.clone(), 0, instances);
        Ok(())
    }
}

fn register(slots: &mut Vec<PickedGeometry>, geometry: PickedGeometry) -> Result<Range<u32>> {
    slots.push(geometry);
    let slot = u32::try_from(slots.len())?;
    ensure!(slot < INSTANCE, "scene pick key overflow");
    Ok(slot..slot + 1)
}

impl Pipelines {
    fn new(device: &Device, preview: &PreviewRenderer, crop: &BindGroupLayout) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Scene picking"),
            source: ShaderSource::Wgsl(
                concat!(
                    include_str!("../preview.wgsl"),
                    include_str!("picking.wgsl")
                )
                .into(),
            ),
        });
        let layout = |material| {
            device.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("Scene picking"),
                bind_group_layouts: &[Some(&preview.view_layout), Some(material), Some(crop)],
                immediate_size: 0,
            })
        };
        let regular = layout(&preview.material_layout);
        let sea = layout(&preview.sea_layout);
        let particle = layout(&ParticlePass::atlas_layout(device));
        let pipeline = |layout, vertex, fragment, buffers: &[Option<VertexBufferLayout<'_>>]| {
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some(fragment),
                layout: Some(layout),
                vertex: VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: PrimitiveState::default(),
                depth_stencil: Some(DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: MultisampleState::default(),
                fragment: Some(FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(ColorTargetState {
                        format: HIT,
                        blend: None,
                        write_mask: ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let meshes = vertex_layouts(true);
        let mesh =
            |layout, vertex, fragment, count| pipeline(layout, vertex, fragment, &meshes[..count]);
        Self {
            surface: mesh(&regular, "pick_surface", "pick_material", 1),
            baked: mesh(&regular, "pick_surface", "pick_baked", 1),
            instance: mesh(&regular, "pick_instance", "pick_material", 2),
            atlas: mesh(&regular, "pick_atlas", "pick_material", 3),
            fullbright_surface: mesh(&regular, "pick_surface", "pick_fullbright", 1),
            fullbright_instance: mesh(&regular, "pick_instance", "pick_fullbright", 2),
            water: mesh(&sea, "pick_sea", "pick_water", 1),
            particle: pipeline(
                &particle,
                "pick_sprite",
                "pick_mask",
                &[Some(ParticlePass::vertex_layout())],
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_waited_for_and_kept() -> Result<()> {
        let (send, readback) = Readback::channel();
        let callback = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            send.send(Ok(Hits::Pixel([7; 4])))
        });
        for _ in 0..2 {
            let hits = readback.wait(PATIENCE)?;
            assert!(matches!(hits, Ok(Hits::Pixel([7, 7, 7, 7]))));
        }
        callback.join().expect("callback thread")?;
        Ok(())
    }

    #[test]
    fn a_callback_that_never_answers_is_an_error_and_not_an_endless_wait() {
        let cause = |readback: &Readback, patience| {
            let error = readback.wait(patience).err().expect("no answer was sent");
            error.downcast_ref::<mpsc::RecvTimeoutError>().copied()
        };
        let (send, readback) = Readback::channel();
        let stuck = cause(&readback, Duration::from_millis(1));
        assert_eq!(stuck, Some(mpsc::RecvTimeoutError::Timeout));
        drop(send);
        let dropped = cause(&readback, Duration::MAX);
        assert_eq!(dropped, Some(mpsc::RecvTimeoutError::Disconnected));
    }

    #[test]
    fn a_failed_map_keeps_its_own_error() -> Result<()> {
        let (send, readback) = Readback::channel();
        send.send(Err(anyhow::anyhow!("map failed")))?;
        let error = readback.wait(PATIENCE)?.as_ref().err().context("a hit")?;
        assert_eq!(error.to_string(), "map failed");
        Ok(())
    }

    #[test]
    fn surface_slots_do_not_alias_instances_or_the_clear_value() -> Result<()> {
        let slot = PickedGeometry::Surface { index: 9, part: 0 };
        assert_eq!(decode([0; 4], &[slot])?, None);
        assert_eq!(decode([0, 0, 0, 1], &[slot])?.unwrap().geometry, slot);
        assert!(decode([0, 0, 0, 2], &[slot]).is_err());
        assert_eq!(
            decode([0, 0, 0, INSTANCE], &[slot])?.unwrap().geometry,
            PickedGeometry::Instance(0)
        );
        assert!(decode([f32::NAN.to_bits(), 0, 0, INSTANCE], &[]).is_err());
        Ok(())
    }
}
