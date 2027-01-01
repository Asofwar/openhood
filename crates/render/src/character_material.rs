use std::sync::{Arc, Mutex};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use wgpu::{util::DeviceExt, *};

mod block;
mod eyes;
mod fabric;
mod hsv;
mod pelt;
mod skin;
mod tattoo;
pub use eyes::{apply_eye_mask, apply_face_detail, apply_face_tint, prepare_solid_eye};
pub use fabric::{apply_hat, prepare_fabric, Fabric, FabricColor};
pub use hsv::HsvVolume;
pub use pelt::{apply_animal_body, apply_hair, paint_pelt, Marking, PeltLayer};
pub use skin::{enlarge_plain_skin, prepare_skin_tone};
pub use tattoo::{apply_tattoo, TattooLayer};

use crate::{
    gpu_texture::{image, image_with_mips, upload_levels},
    preview::{PixelLayout, PreparedTexture},
};

/// The compositor has no room for another map. It has again once others are
/// released, unlike with an error of the material itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BudgetExceeded;

impl std::fmt::Display for BudgetExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("character material texture budget exceeded")
    }
}

impl std::error::Error for BudgetExceeded {}

/// Texture interpretation used for a composed map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Map {
    /// sRGB color input and output with linear-light blending.
    Color,
    /// Linear numeric channels, such as scalar material properties.
    LinearData,
}

/// Identifies the particular part, material variant and map targeted by a recipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MaterialSlot {
    pub part: Tgi,
    pub variant: Option<u16>,
    pub map: Map,
}

/// An optional overlay. Mask red is interpreted as linear coverage.
#[derive(Clone, Copy)]
pub struct Layer<'a> {
    pub image: Option<&'a PreparedTexture>,
    pub mask: Option<&'a PreparedTexture>,
    pub opacity: f32,
}

/// An independently authored material and its ordered overlays.
pub struct Recipe<'a> {
    pub slot: MaterialSlot,
    pub base: &'a PreparedTexture,
    pub layers: &'a [Layer<'a>],
}

/// An optional image that was absent and left the material unchanged.
#[derive(Debug, PartialEq, Eq)]
pub struct SkippedLayer {
    pub index: usize,
}

/// Sampleable texture bound to a character part's material slot.
pub struct ComposedMaterial {
    output: ComposedTexture,
    slot: MaterialSlot,
    /// What covers the skin, for maps of [`Compositor::compose_skin`].
    garment: Option<Arc<Garment>>,
}

/// The coverage of the layers over skin, at half the size of its map.
struct Garment {
    texture: Texture,
    _allocation: Arc<Allocation>,
}

/// Sampleable composition output and its live GPU budget reservation.
pub struct ComposedTexture {
    texture: Texture,
    skipped: Vec<SkippedLayer>,
    _allocation: Arc<Allocation>,
}

impl ComposedTexture {
    /// Borrows the composition's output texture.
    pub fn texture(&self) -> &Texture {
        &self.texture
    }
}

/// How many levels a composed color map of this size has. The original halves
/// its maps down to a width of 32 texels.
fn color_levels([width, _]: [u32; 2]) -> u32 {
    width.max(1).ilog2().saturating_sub(4).max(1)
}

/// The bytes of a composed color map with its smaller levels. `packed` tells
/// whether the device reads BC3, see [`ComposedMaterial::is_packed`].
pub fn color_map_bytes(size: [u32; 2], packed: bool) -> usize {
    block::bytes(size, block::format(size, packed))
}

pub(crate) struct Composition<'a> {
    pub size: [u32; 2],
    pub map: Map,
    pub base: &'a PreparedTexture,
    pub layers: &'a [Layer<'a>],
    pub vertex_masks: bool,
    /// Whether the output gets the smaller levels of a map of a character.
    pub reduced: bool,
    /// The base is opaque skin, whose layers are wanted apart from it too.
    pub skin: bool,
}

impl ComposedMaterial {
    /// Returns the part, variant and map this texture supplies.
    pub fn slot(&self) -> MaterialSlot {
        self.slot
    }

    /// Borrows the output texture while its budget reservation remains live.
    pub fn texture(&self) -> &Texture {
        self.output.texture()
    }

    /// Whether this map is kept in BC3.
    pub fn is_packed(&self) -> bool {
        self.texture().format().is_compressed()
    }

    /// The coverage of what lies over the skin in red, if this map has skin.
    pub fn garment(&self) -> Option<&Texture> {
        self.garment.as_deref().map(|garment| &garment.texture)
    }

    /// Lists optional layers omitted because their image was absent.
    pub fn skipped(&self) -> &[SkippedLayer] {
        &self.output.skipped
    }
}

/// Executes alpha composition and accounts for live GPU texture payloads.
pub struct Compositor {
    layer: RenderPipeline,
    color: RenderPipeline,
    reduce: RenderPipeline,
    data: RenderPipeline,
    bare_skin: RenderPipeline,
    skin: RenderPipeline,
    garment: RenderPipeline,
    reduce_garment: RenderPipeline,
    packer: Option<block::Packer>,
    budget: usize,
    resident: Arc<Mutex<usize>>,
}

impl Compositor {
    /// Creates the composition pipelines and their shared texture budget.
    pub fn new(device: &Device, budget_bytes: usize) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Character material compositor"),
            source: ShaderSource::Wgsl(include_str!("character_material.wgsl").into()),
        });
        Self {
            layer: pipeline(
                device,
                &shader,
                "layer",
                TextureFormat::Rgba16Float,
                Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            ),
            color: pipeline(
                device,
                &shader,
                "resolve",
                TextureFormat::Rgba8UnormSrgb,
                None,
            ),
            data: pipeline(device, &shader, "resolve", TextureFormat::Rgba8Unorm, None),
            reduce: pipeline(
                device,
                &shader,
                "reduce",
                TextureFormat::Rgba8UnormSrgb,
                None,
            ),
            bare_skin: pipeline(
                device,
                &shader,
                "bare_skin",
                TextureFormat::Rgba16Float,
                Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            ),
            skin: pipeline(
                device,
                &shader,
                "resolve_skin",
                TextureFormat::Rgba8UnormSrgb,
                None,
            ),
            garment: pipeline(device, &shader, "garment", TextureFormat::R8Unorm, None),
            reduce_garment: pipeline(
                device,
                &shader,
                "reduce_garment",
                TextureFormat::R8Unorm,
                None,
            ),
            packer: block::Packer::new(device),
            budget: budget_bytes,
            resident: Arc::new(Mutex::new(0)),
        }
    }

    /// The same, but it keeps color maps as they are drawn, to compare with.
    pub fn unpacked(device: &Device, budget_bytes: usize) -> Self {
        Self {
            packer: None,
            ..Self::new(device, budget_bytes)
        }
    }

    /// Reports output payloads and temporary textures in flight.
    pub fn resident_bytes(&self) -> usize {
        *self.resident.lock().unwrap()
    }

    /// The most that [`Self::resident_bytes`] can report.
    pub fn budget_bytes(&self) -> usize {
        self.budget
    }

    /// Queues source-over composition and returns an owned, straight-alpha texture.
    pub fn compose(
        &self,
        device: &Device,
        queue: &Queue,
        recipe: &Recipe<'_>,
    ) -> Result<ComposedMaterial> {
        self.compose_slot(device, queue, recipe, false)
    }

    /// Composes a color map over opaque skin and keeps apart what covers the
    /// skin. The colors are those of [`Self::compose`].
    pub fn compose_skin(
        &self,
        device: &Device,
        queue: &Queue,
        recipe: &Recipe<'_>,
    ) -> Result<ComposedMaterial> {
        ensure!(recipe.slot.map == Map::Color, "skin has a color map");
        self.compose_slot(device, queue, recipe, true)
    }

    fn compose_slot(
        &self,
        device: &Device,
        queue: &Queue,
        recipe: &Recipe<'_>,
        skin: bool,
    ) -> Result<ComposedMaterial> {
        let (output, garment) = self.compose_parts(
            device,
            queue,
            &Composition {
                size: recipe.base.size,
                map: recipe.slot.map,
                base: recipe.base,
                layers: recipe.layers,
                vertex_masks: false,
                reduced: recipe.slot.map == Map::Color,
                skin,
            },
        )?;
        Ok(ComposedMaterial {
            output,
            slot: recipe.slot,
            garment: garment.map(Arc::new),
        })
    }

    pub(crate) fn compose_texture(
        &self,
        device: &Device,
        queue: &Queue,
        recipe: &Composition<'_>,
    ) -> Result<ComposedTexture> {
        Ok(self.compose_parts(device, queue, recipe)?.0)
    }

    fn compose_parts(
        &self,
        device: &Device,
        queue: &Queue,
        recipe: &Composition<'_>,
    ) -> Result<(ComposedTexture, Option<Garment>)> {
        validate(device, recipe.base)?;
        validate_size(device, recipe.size)?;
        let mut skipped = Vec::new();
        let mut sources = vec![(recipe.base, None, 1.0)];
        let pixels = (recipe.size[0] as usize)
            .checked_mul(recipe.size[1] as usize)
            .context("texture area overflow")?;
        let (drawn_bytes, packer) = if recipe.reduced {
            let format = block::format(recipe.size, self.packer.is_some());
            let packer = self.packer.as_ref().filter(|_| format.is_compressed());
            (
                color_map_bytes(recipe.size, false),
                packer.zip(Some(format)),
            )
        } else {
            let bytes = pixels
                .checked_mul(4)
                .context("output texture size overflow")?;
            (bytes, None)
        };
        let mut temporary_bytes = pixels
            .checked_mul(8)
            .context("intermediate texture size overflow")?;
        temporary_bytes = checked_add(temporary_bytes, recipe.base.data.len())?;
        for (index, layer) in recipe.layers.iter().enumerate() {
            let Some(data) = layer.image else {
                skipped.push(SkippedLayer { index });
                continue;
            };
            ensure!(
                (0.0..=1.0).contains(&layer.opacity),
                "invalid opacity for layer {index}"
            );
            validate(device, data)?;
            temporary_bytes = checked_add(temporary_bytes, data.data.len())?;
            if let Some(mask) = layer.mask {
                validate(device, mask)?;
                temporary_bytes = checked_add(temporary_bytes, mask.data.len())?;
            }
            sources.push((data, layer.mask, layer.opacity));
        }
        let output_bytes = match packer {
            Some((_, format)) => {
                let bytes = block::bytes(recipe.size, format);
                // The map as it is drawn, and its blocks on their way.
                temporary_bytes = checked_add(temporary_bytes, drawn_bytes + 2 * bytes)?;
                bytes
            }
            None => drawn_bytes,
        };
        let temporary = self.reserve(temporary_bytes)?;
        let allocation = Arc::new(self.reserve(output_bytes)?);
        let half = halved(recipe.size);
        let garment_allocation = if recipe.skin {
            Some(self.reserve_garment(half)?)
        } else {
            None
        };
        let srgb = recipe.map == Map::Color;
        let intermediate = image(
            device,
            recipe.size,
            TextureFormat::Rgba16Float,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        );
        let (format, pipeline) = if recipe.skin {
            (TextureFormat::Rgba8UnormSrgb, &self.skin)
        } else if srgb {
            (TextureFormat::Rgba8UnormSrgb, &self.color)
        } else {
            (TextureFormat::Rgba8Unorm, &self.data)
        };
        let levels = if recipe.reduced {
            color_levels(recipe.size)
        } else {
            1
        };
        let drawn = image_with_mips(
            device,
            recipe.size,
            format,
            TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC,
            levels,
        );
        let base = if recipe.skin {
            &self.bare_skin
        } else {
            &self.layer
        };
        // Each pipeline has a layout of its own.
        let layouts = [base, &self.layer].map(|pipeline| pipeline.get_bind_group_layout(0));
        let bindings = sources
            .into_iter()
            .enumerate()
            .map(|(index, source)| {
                layer_binding(
                    device,
                    queue,
                    &layouts[index.min(1)],
                    source,
                    srgb,
                    recipe.vertex_masks,
                )
            })
            .collect::<Vec<_>>();
        let middle_view = intermediate.create_view(&Default::default());
        let output_view = level_view(&drawn, 0);
        let resolve = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Character material resolve binding"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[texture_binding(0, &middle_view)],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let (first, layers) = bindings.split_at(1);
        draw(
            &mut encoder,
            &middle_view,
            &[(base, first), (&self.layer, layers)],
        );
        draw(&mut encoder, &output_view, &[(pipeline, &[resolve])]);
        self.draw_levels(device, &mut encoder, &drawn);
        let output = match packer {
            Some((packer, format)) => {
                let packed = block::map(device, recipe.size, format);
                packer.pack(device, &mut encoder, &drawn, &packed);
                packed
            }
            None => drawn,
        };
        let garment = garment_allocation.map(|allocation| {
            let source = &middle_view;
            draw_garment(
                device,
                &mut encoder,
                &self.garment,
                source,
                half,
                allocation,
            )
        });
        queue.submit([encoder.finish()]);
        let submitted_output = (
            allocation.clone(),
            garment.as_ref().map(|garment| garment._allocation.clone()),
        );
        queue.on_submitted_work_done(move || drop((temporary, submitted_output)));
        let output = ComposedTexture {
            texture: output,
            skipped,
            _allocation: allocation,
        };
        Ok((output, garment))
    }

    /// Produce a separately bindable half-size map from a composed color slot.
    /// RGB is filtered in linear light with coverage from the straight-alpha source.
    /// What covers the skin is reduced with it.
    pub fn downsample(
        &self,
        device: &Device,
        queue: &Queue,
        source: &ComposedMaterial,
    ) -> Result<ComposedMaterial> {
        ensure!(
            source.slot.map == Map::Color,
            "expected a character color texture"
        );
        let input = source.texture();
        let size = halved([input.width(), input.height()]);
        let format = block::format(size, source.is_packed());
        let allocation = Arc::new(self.reserve(block::bytes(size, format))?);
        let garment = match &source.garment {
            Some(garment) => {
                let size = halved([garment.texture.width(), garment.texture.height()]);
                Some((garment, size, self.reserve_garment(size)?))
            }
            None => None,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        let texture = if format.is_compressed() {
            let texture = block::map(device, size, format);
            block::copy_smaller(&mut encoder, input, &texture);
            texture
        } else {
            let texture = image_with_mips(
                device,
                size,
                format,
                TextureUsages::RENDER_ATTACHMENT
                    | TextureUsages::TEXTURE_BINDING
                    | TextureUsages::COPY_SRC,
                color_levels(size),
            );
            let views = [level_view(input, 0), level_view(&texture, 0)];
            self.draw_reduced(device, &mut encoder, &views);
            self.draw_levels(device, &mut encoder, &texture);
            texture
        };
        let garment = garment.map(|(source, size, allocation)| {
            let view = source.texture.create_view(&Default::default());
            let pipeline = &self.reduce_garment;
            Arc::new(draw_garment(
                device,
                &mut encoder,
                pipeline,
                &view,
                size,
                allocation,
            ))
        });
        queue.submit([encoder.finish()]);
        let submitted = (
            source.output._allocation.clone(),
            allocation.clone(),
            source.garment.clone(),
            garment.clone(),
        );
        queue.on_submitted_work_done(move || drop(submitted));
        Ok(ComposedMaterial {
            slot: source.slot,
            garment,
            output: ComposedTexture {
                texture,
                skipped: source
                    .skipped()
                    .iter()
                    .map(|layer| SkippedLayer { index: layer.index })
                    .collect(),
                _allocation: allocation,
            },
        })
    }

    /// Fills the smaller levels of a color map, each from the one before.
    fn draw_levels(&self, device: &Device, encoder: &mut CommandEncoder, map: &Texture) {
        for level in 1..map.mip_level_count() {
            let views = [level - 1, level].map(|level| level_view(map, level));
            self.draw_reduced(device, encoder, &views);
        }
    }

    fn draw_reduced(
        &self,
        device: &Device,
        encoder: &mut CommandEncoder,
        [source, target]: &[TextureView; 2],
    ) {
        let binding = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Reduce character color"),
            layout: &self.reduce.get_bind_group_layout(0),
            entries: &[texture_binding(0, source)],
        });
        draw(encoder, target, &[(&self.reduce, &[binding])]);
    }

    fn reserve_garment(&self, [width, height]: [u32; 2]) -> Result<Arc<Allocation>> {
        Ok(Arc::new(self.reserve(width as usize * height as usize)?))
    }

    fn reserve(&self, bytes: usize) -> Result<Allocation> {
        let mut resident = self.resident.lock().unwrap();
        *resident = resident
            .checked_add(bytes)
            .filter(|&new| new <= self.budget)
            .ok_or(BudgetExceeded)?;
        Ok(Allocation {
            bytes,
            resident: self.resident.clone(),
        })
    }
}

struct Allocation {
    bytes: usize,
    resident: Arc<Mutex<usize>>,
}

impl Drop for Allocation {
    fn drop(&mut self) {
        *self.resident.lock().unwrap() -= self.bytes;
    }
}

/// The size of the next smaller map, and of the garment over a map of skin.
fn halved(size: [u32; 2]) -> [u32; 2] {
    size.map(|edge| (edge / 2).max(1))
}

fn level_view(texture: &Texture, level: u32) -> TextureView {
    texture.create_view(&TextureViewDescriptor {
        base_mip_level: level,
        mip_level_count: Some(1),
        ..Default::default()
    })
}

fn draw_garment(
    device: &Device,
    encoder: &mut CommandEncoder,
    pipeline: &RenderPipeline,
    source: &TextureView,
    size: [u32; 2],
    allocation: Arc<Allocation>,
) -> Garment {
    let texture = image(
        device,
        size,
        TextureFormat::R8Unorm,
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC,
    );
    let binding = device.create_bind_group(&BindGroupDescriptor {
        label: Some("Garment coverage binding"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[texture_binding(0, source)],
    });
    let view = texture.create_view(&Default::default());
    draw(encoder, &view, &[(pipeline, &[binding])]);
    Garment {
        texture,
        _allocation: allocation,
    }
}

fn pipeline(
    device: &Device,
    shader: &ShaderModule,
    entry: &str,
    format: TextureFormat,
    blend: Option<BlendState>,
) -> RenderPipeline {
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("Character composition pass"),
        layout: None,
        vertex: VertexState {
            module: shader,
            entry_point: Some("triangle"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                format,
                blend,
                write_mask: ColorWrites::ALL,
            })],
        }),
        primitive: PrimitiveState::default(),
        depth_stencil: None,
        multisample: MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn draw(
    encoder: &mut CommandEncoder,
    view: &TextureView,
    steps: &[(&RenderPipeline, &[BindGroup])],
) {
    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
        color_attachments: &[Some(RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load: LoadOp::Clear(Color::TRANSPARENT),
                store: StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    for (pipeline, bindings) in steps {
        pass.set_pipeline(pipeline);
        for binding in *bindings {
            pass.set_bind_group(0, binding, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

fn layer_binding(
    device: &Device,
    queue: &Queue,
    layout: &BindGroupLayout,
    source: (&PreparedTexture, Option<&PreparedTexture>, f32),
    srgb: bool,
    vertex_masks: bool,
) -> BindGroup {
    let (data, mask, opacity) = source;
    // The passes read the full level only, so a source needs no smaller ones.
    let upload =
        |data, srgb| upload_levels(device, queue, data, srgb, &[]).create_view(&Default::default());
    let color = upload(data, srgb);
    let mask_view = mask.map(|mask| upload(mask, false));
    let mask_mode = if mask.is_some() {
        1 + u32::from(vertex_masks)
    } else {
        0
    };
    let parameters = device.create_buffer_init(&util::BufferInitDescriptor {
        label: Some("Character layer parameters"),
        contents: bytemuck::cast_slice(&[opacity.to_bits(), mask_mode, 0, 0]),
        usage: BufferUsages::UNIFORM,
    });
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("Character layer binding"),
        layout,
        entries: &[
            texture_binding(0, &color),
            texture_binding(1, mask_view.as_ref().unwrap_or(&color)),
            BindGroupEntry {
                binding: 2,
                resource: parameters.as_entire_binding(),
            },
        ],
    })
}

fn texture_binding(binding: u32, view: &TextureView) -> BindGroupEntry<'_> {
    BindGroupEntry {
        binding,
        resource: BindingResource::TextureView(view),
    }
}

fn validate_size(device: &Device, [width, height]: [u32; 2]) -> Result<()> {
    let limit = device.limits().max_texture_dimension_2d;
    ensure!(
        width > 0 && height > 0 && width <= limit && height <= limit,
        "texture dimensions exceed device limits"
    );
    Ok(())
}

fn validate(device: &Device, texture: &PreparedTexture) -> Result<()> {
    validate_size(device, texture.size)?;
    let [width, height] = texture.size;
    let (pitch, rows) = match texture.layout {
        PixelLayout::Rgba8 => (width.checked_mul(4).context("RGBA pitch overflow")?, height),
        layout => {
            ensure!(
                device.features().contains(Features::TEXTURE_COMPRESSION_BC),
                "BC texture requires device support"
            );
            ensure!(
                width.is_multiple_of(4) && height.is_multiple_of(4),
                "BC texture needs block-aligned dimensions"
            );
            (
                width / 4
                    * if matches!(layout, PixelLayout::Bc1) {
                        8
                    } else {
                        16
                    },
                height / 4,
            )
        }
    };
    ensure!(
        pitch == texture.row_pitch
            && (pitch as usize).checked_mul(rows as usize) == Some(texture.data.len()),
        "texture payload size does not match its layout"
    );
    Ok(())
}

fn checked_add(left: usize, right: usize) -> Result<usize> {
    left.checked_add(right).context("texture budget overflow")
}
