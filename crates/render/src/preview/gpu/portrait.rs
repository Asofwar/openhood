//! Bounded register programs used by the installed portrait materials.
//! Only straight-line arithmetic and two texture samplers are supported. The
//! coat of a pet has two more, for the strands and the depth of its layers.
//! Source tokens never become executable code or shader source.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u32)]
pub enum PortraitSurface {
    Skin,
    Eyes,
    Ghost,
    GhostHair,
    GhostEyes,
    GhostHorse,
    GhostFur,
    /// Living skin under the light of a studio. It needs no installed program.
    WarmSkin,
}

const MAX_OPS: usize = 64;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct PortraitProgram {
    header: [u32; 4],
    pub eye: [f32; 4],
    pub noise: [f32; 4],
    constants: [[f32; 4]; 16],
    ops: [[u32; 8]; MAX_OPS],
}

fn register(token: u32) -> (u32, usize) {
    (
        (token >> 28 & 7) | (token >> 8 & 24),
        (token & 2047) as usize,
    )
}

fn operand(token: u32, samplers: usize) -> bool {
    token & 0x2000 == 0
        && token >> 24 & 15 <= 1
        && match register(token) {
            (0 | 1 | 3, slot) => slot < 8,
            (2, slot) => slot < 16,
            (10, slot) => slot < samplers,
            _ => false,
        }
}

impl PortraitProgram {
    pub fn warm_skin() -> Self {
        let mut program: Self = bytemuck::Zeroable::zeroed();
        program.header[1] = PortraitSurface::WarmSkin as u32;
        program
    }

    pub fn uses_probe(&self) -> bool {
        self.header[3] == 3
    }

    /// The caller supplies the light/material registers. Literal declarations
    /// have precedence, including shaders that replace the entire light bank.
    pub fn set_constant(&mut self, slot: usize, value: [f32; 4]) {
        if slot < self.constants.len() && self.header[2] & (1 << slot) == 0 {
            self.constants[slot] = value;
        }
    }

    pub fn parse(data: &[u8], surface: PortraitSurface) -> Option<Self> {
        use bytemuck::Zeroable;
        let word = |src: &[u8]| -> Option<u32> { Some(u32::from_le_bytes(*src.first_chunk()?)) };
        if data.get(..4)? != b"PSHD"
            || word(data.get(4..)?)? as usize != data.len().checked_sub(8)?
            || word(data.get(8..)?)? >> 16 != 0xffff
        {
            return None;
        }
        let mut rest = data.get(12..)?;
        let mut result = Self::zeroed();
        result.header[1] = surface as u32;
        let coat = surface == PortraitSurface::GhostFur;
        let samplers = if coat { 4 } else { 2 };
        let mut color = 0;
        while !rest.is_empty() {
            let header = word(rest)?;
            let code = header & 65535;
            let n = if code == 65534 {
                header >> 16 & 32767
            } else {
                header >> 24 & 15
            } as usize;
            let inputs = rest.get(4..4 + n * 4)?;
            rest = rest.get(4 + n * 4..)?;
            match code {
                65535 => return (color & 7 == 7).then_some(result),
                31 if n == 2 => {
                    if register(word(&inputs[4..])?) == (10, 0) {
                        result.header[3] = word(inputs)? >> 27 & 15;
                    }
                    continue;
                }
                0 | 65534 => continue,
                81 if n == 5 => {
                    let (kind, index) = register(word(inputs)?);
                    if kind != 2 {
                        return None;
                    }
                    let dst = result.constants.get_mut(index)?;
                    for (value, bits) in dst.iter_mut().zip(inputs[4..].as_chunks::<4>().0) {
                        *value = f32::from_bits(word(bits)?);
                        if !value.is_finite() {
                            return None;
                        }
                    }
                    result.header[2] |= 1 << index;
                    continue;
                }
                _ => {}
            }
            let required = match code {
                65 => 1,
                1 | 6 | 7 | 36 => 2,
                2 | 5 | 8 | 66 => 3,
                32 if coat => 3,
                4 | 18 | 88 | 90 => 4,
                _ => return None,
            };
            if n != required {
                return None;
            }
            let op = result.ops.get_mut(result.header[0] as usize)?;
            op[0] = code;
            for (dst, bytes) in op[1..].iter_mut().zip(inputs.as_chunks::<4>().0) {
                *dst = word(bytes)?;
            }
            match register(op[1]) {
                (0, 0..=7) => {}
                (8, 0) if code != 65 => color |= op[1] >> 16 & 15,
                _ => return None,
            }
            if !op[2..=n]
                .iter()
                .copied()
                .all(|token| operand(token, samplers))
                || code == 66 && register(op[3]).0 != 10
            {
                return None;
            }
            result.header[0] += 1;
        }
        None
    }
}

/// The inputs of one part with a surface of its own.
pub(super) struct Effect {
    pub(super) binding: BindGroup,
    surface: u32,
}

pub(super) struct Pipeline {
    render: RenderPipeline,
    /// Eyes also take the vertices before the pose, which tell where they look.
    eyes: RenderPipeline,
    warm: RenderPipeline,
    parameters: BindGroupLayout,
    probe: std::sync::OnceLock<TextureView>,
    unused_cube: TextureView,
}

impl Pipeline {
    pub(super) fn of(&self, effect: &Effect) -> &RenderPipeline {
        if effect.surface == PortraitSurface::Eyes as u32 {
            &self.eyes
        } else if effect.surface == PortraitSurface::WarmSkin as u32 {
            &self.warm
        } else {
            &self.render
        }
    }

    fn new(device: &Device, renderer: &PreviewRenderer) -> Self {
        let parameters = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Portrait surface inputs"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: BufferSize::new(size_of::<PortraitProgram>() as u64),
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 2,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::Cube,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Portrait surface layout"),
            bind_group_layouts: &[
                Some(&renderer.view_layout),
                Some(&renderer.material_layout),
                Some(&parameters),
            ],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Portrait surface"),
            source: ShaderSource::Wgsl(
                concat!(
                    include_str!("../preview.wgsl"),
                    "\n",
                    include_str!("eyes.wgsl"),
                    "\n",
                    include_str!("portrait.wgsl")
                )
                .into(),
            ),
        });
        let with_vertices = |entry, layouts: &[_], fragment| {
            vertex_pipeline(
                &SampledDevice::single(device),
                &layout,
                &shader,
                PrimitiveTopology::TriangleList,
                (entry, layouts),
                fragment,
                ColorWrites::ALL,
            )
        };
        let plain = |fragment| with_vertices(vertex_entry(false), &vertex_layouts(false), fragment);
        let render = plain("portrait_surface");
        let warm = plain("warm_skin");
        let eyes = OccultSurface::BrightEyes;
        let eyes = with_vertices(eyes.entries().1, &eyes.vertex_layouts(), "portrait_surface");
        // Non-probe materials share the layout without triggering a VFS read.
        let unused_cube = cube_texture_view(&device.create_texture(&TextureDescriptor {
            label: Some("Unused portrait cube"),
            size: Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 6,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        }));
        Self {
            render,
            eyes,
            warm,
            parameters,
            probe: Default::default(),
            unused_cube,
        }
    }
}

impl PreviewRenderer {
    /// A private photo scene uses the installed CAS probe independently
    /// of the active lot's time of day and room illumination.
    pub fn prepare_portrait_probe(
        &self,
        device: &Device,
        queue: &Queue,
        load: impl FnOnce() -> Result<PreparedCube>,
    ) -> Result<()> {
        let pipeline = self.portrait.get_or_init(|| Pipeline::new(device, self));
        if pipeline.probe.get().is_none() {
            let cube = upload_cube_texture(device, queue, &load()?)?;
            pipeline.probe.get_or_init(|| cube_texture_view(&cube));
        }
        Ok(())
    }

    /// Bindings belong to the temporary portrait mesh. World and menu draws
    /// continue using the same, unmodified character textures.
    pub fn set_portrait_effect(
        &self,
        device: &Device,
        mesh: &mut GpuMesh,
        part: usize,
        program: &PortraitProgram,
        noise: Option<&GpuImage>,
    ) -> Result<()> {
        ensure!(part < mesh.draws.len(), "unknown portrait part");
        let pipeline = self.portrait.get_or_init(|| Pipeline::new(device, self));
        let probe = if program.uses_probe() {
            pipeline
                .probe
                .get()
                .context("missing portrait diffuse probe")?
        } else {
            &pipeline.unused_cube
        };
        let mut program = *program;
        let surface = program.header[1];
        let skin = [PortraitSurface::Skin, PortraitSurface::WarmSkin]
            .iter()
            .any(|&kind| kind as u32 == surface);
        let garment = mesh.part_images[part]
            .filter(|_| skin)
            .and_then(|index| mesh.materials.composed.get(index)?.garment())
            .map(|garment| garment.create_view(&Default::default()));
        if skin {
            // Tells the shader whether the pattern is what covers the skin.
            program.noise = [f32::from(garment.is_some()), 0., 0., 0.];
        }
        let buffer = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("Portrait registers"),
            contents: bytemuck::bytes_of(&program),
            usage: BufferUsages::UNIFORM,
        });
        let binding = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Portrait surface"),
            layout: &pipeline.parameters,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(
                        (garment.as_ref())
                            .or(noise.map(|image| &image.view))
                            .unwrap_or(&self.neutral_view),
                    ),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::TextureView(probe),
                },
            ],
        });
        mesh.portrait.resize_with(mesh.draws.len(), || None);
        mesh.portrait[part] = Some(Effect { binding, surface });
        Ok(())
    }
}

impl GpuMesh {
    /// Gives every part its own material back in portraits.
    pub fn clear_portrait_effects(&mut self) {
        self.portrait.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn literal_registers_survive_the_light_setup() {
        let mut data = b"PSHD".to_vec();
        for word in [
            44u32,
            0xffff0200,
            0x05000051,
            0xa00f0000,
            0,
            0,
            0,
            1f32.to_bits(),
            0x02000001,
            0x800f0800,
            0xa0e40000,
            0xffff,
        ] {
            data.extend(word.to_le_bytes());
        }
        let mut program = PortraitProgram::parse(&data, PortraitSurface::Eyes).unwrap();
        program.set_constant(0, [2.; 4]);
        program.set_constant(1, [3.; 4]);
        assert_eq!(program.constants[0], [0., 0., 0., 1.]);
        assert_eq!(program.constants[1], [3.; 4]);
        data[36] = 0xff;
        assert!(PortraitProgram::parse(&data, PortraitSurface::Eyes).is_none());
    }

    #[test]
    fn only_a_coat_has_strands_and_a_power() {
        let program = |sampler: u32| {
            let words = [
                0xffff0200u32,
                0x03000042,
                0x800f0000,
                0xb0e40000,
                0xa0e40800 | sampler,
                0x03000020,
                0x800f0000,
                0x80000000,
                0x80000000,
                0x02000001,
                0x800f0800,
                0x80e40000,
                0xffff,
            ];
            let mut data = b"PSHD".to_vec();
            data.extend((words.len() as u32 * 4).to_le_bytes());
            data.extend(words.into_iter().flat_map(u32::to_le_bytes));
            data
        };
        assert!(PortraitProgram::parse(&program(3), PortraitSurface::GhostFur).is_some());
        assert!(PortraitProgram::parse(&program(4), PortraitSurface::GhostFur).is_none());
        assert!(PortraitProgram::parse(&program(1), PortraitSurface::GhostHorse).is_none());
    }
}
