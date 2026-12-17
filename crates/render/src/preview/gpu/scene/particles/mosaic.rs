//! Swarm's actor privacy material samples a copy of the scene, after the
//! transparent layer. It never depends on a sprite image or a depth test.

use std::sync::Mutex;

use glam::{Mat4, Vec2, Vec3};
use wgpu::{util::DeviceExt, *};

use super::{CameraView, ParticlePass, COLOR};
use crate::gpu_texture::image;

type Bounds = Option<[[f32; 3]; 2]>;
const FULL: [f32; 4] = [-1., -1., 1., 1.];

#[derive(Default)]
pub(super) struct Pass {
    bounds: Vec<Bounds>,
    cache: Mutex<Option<Pipeline>>,
}

impl ParticlePass {
    /// Replace the current frame's privacy volumes. Missing geometry uses a
    /// full-screen mask instead of leaving an unprotected frame.
    pub fn set_mosaics(&mut self, bounds: Vec<Option<[[f32; 3]; 2]>>) {
        self.mosaic.bounds = bounds;
    }

    pub(in crate::preview::gpu::scene) fn draw_mosaics(
        &self,
        device: &Device,
        encoder: &mut CommandEncoder,
        color: &TextureView,
        camera: &CameraView,
    ) {
        self.mosaic.encode(device, encoder, color, camera);
    }

    /// Reproject the posed meshes using the photograph's independent camera.
    pub fn cover_photo(
        (device, queue): (&Device, &Queue),
        color: &TextureView,
        camera: &CameraView,
        bounds: Vec<Option<[[f32; 3]; 2]>>,
    ) {
        if bounds.is_empty() {
            return;
        }
        let photo = Pass {
            bounds,
            ..Default::default()
        };
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
            label: Some("Photo privacy"),
        });
        photo.encode(device, &mut encoder, color, camera);
        queue.submit([encoder.finish()]);
    }
}

/// Perspective projection of a convex box is bounded by its corners when
/// every corner has positive W. Crossing the eye plane requires full cover.
fn rectangle(matrix: Mat4, bounds: Bounds, size: Vec2) -> Option<[f32; 4]> {
    let Some([min, max]) = bounds else {
        return Some(FULL);
    };
    let (mut lo, mut hi) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
    let mut front = 0;
    for corner in 0..8 {
        let point = Vec3::from_array(std::array::from_fn(|axis| {
            if corner & (1 << axis) == 0 {
                min[axis]
            } else {
                max[axis]
            }
        }));
        let clip = matrix * point.extend(1.);
        if !clip.is_finite() {
            return Some(FULL);
        }
        if clip.w > 0. {
            front += 1;
            let ndc = clip.truncate().truncate() / clip.w;
            if !ndc.is_finite() {
                return Some(FULL);
            }
            lo = lo.min(ndc);
            hi = hi.max(ndc);
        }
    }
    if front == 0 {
        return None;
    }
    if front < 8 {
        return Some(FULL);
    }
    // Cover raster rounding and neighbouring filtered samples.
    let pad = Vec2::splat(4.) / size;
    lo = (lo - pad).max(Vec2::NEG_ONE);
    hi = (hi + pad).min(Vec2::ONE);
    lo.cmplt(hi).all().then_some([lo.x, lo.y, hi.x, hi.y])
}

impl Pass {
    fn encode(
        &self,
        device: &Device,
        encoder: &mut CommandEncoder,
        color: &TextureView,
        camera: &CameraView,
    ) {
        if self.bounds.is_empty() {
            return;
        }
        let source = color.texture();
        let size = [source.width(), source.height()];
        let pixels = Vec2::new(size[0] as f32, size[1] as f32);
        let matrix = Mat4::from_cols_array_2d(&camera.matrix);
        let mut rects = Vec::new();
        for &bounds in &self.bounds {
            if let Some(rect) = rectangle(matrix, bounds, pixels) {
                if rect == FULL {
                    rects.clear();
                    rects.push(rect);
                    break;
                }
                rects.push(rect);
            }
        }
        if rects.is_empty() {
            return;
        }
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pipeline = cache.get_or_insert_with(|| Pipeline::new(device, size));
        if pipeline.copy.size() != source.size() {
            (pipeline.copy, pipeline.binding) =
                Pipeline::background(device, &pipeline.render, size);
        }
        let instances = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("Swarm privacy rectangles"),
            contents: bytemuck::cast_slice(&rects),
            usage: BufferUsages::VERTEX,
        });
        encoder.copy_texture_to_texture(
            source.as_image_copy(),
            pipeline.copy.as_image_copy(),
            source.size(),
        );
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("Swarm actor mosaic"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: color,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipeline.render);
        pass.set_bind_group(0, &pipeline.binding, &[]);
        pass.set_vertex_buffer(0, instances.slice(..));
        pass.draw(0..4, 0..rects.len() as u32);
    }
}

struct Pipeline {
    render: RenderPipeline,
    copy: Texture,
    binding: BindGroup,
}

impl Pipeline {
    fn new(device: &Device, size: [u32; 2]) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Swarm privacy material"),
            source: ShaderSource::Wgsl(include_str!("mosaic.wgsl").into()),
        });
        let render = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("Swarm privacy composite"),
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[Some(VertexBufferLayout {
                    array_stride: 16,
                    step_mode: VertexStepMode::Instance,
                    attributes: &vertex_attr_array![0 => Float32x4],
                })],
            },
            primitive: PrimitiveState {
                topology: PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(COLOR.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let (copy, binding) = Self::background(device, &render, size);
        Self {
            render,
            copy,
            binding,
        }
    }

    fn background(
        device: &Device,
        pipeline: &RenderPipeline,
        size: [u32; 2],
    ) -> (Texture, BindGroup) {
        let copy = image(
            device,
            size,
            COLOR,
            TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
        );
        let binding = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Swarm privacy source"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(&copy.create_view(&Default::default())),
            }],
        });
        (copy, binding)
    }
}

#[test]
fn cover_is_conservative_for_motion_missing_data_and_the_eye_plane() {
    let box_at = |z: f32| Some([[-0.5, -0.25, z - 0.5], [0.5, 0.25, z + 0.5]]);
    let size = Vec2::splat(16.);
    assert_eq!(rectangle(Mat4::IDENTITY, None, size), Some(FULL));
    assert_eq!(
        rectangle(Mat4::IDENTITY, box_at(0.), size),
        Some([-0.75, -0.5, 0.75, 0.5])
    );
    let projection = Mat4::perspective_rh(1., 1., 0.1, 10.);
    assert_eq!(rectangle(projection, box_at(0.), size), Some(FULL));
    assert_eq!(rectangle(projection, box_at(2.), size), None);
}
