use anyhow::{ensure, Result};
use glam::{Mat3, Mat4, Vec3, Vec4};
use wgpu::{util::DeviceExt, *};

use super::{GpuMaterials, GpuMesh, PreparedMesh, PreviewRenderer};

const WORKGROUP_SIZE: u32 = 64;

/// Four validated joint slots with normalized nonnegative weights.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::NoUninit)]
pub struct Influence {
    joints: [u32; 4],
    weights: [f32; 4],
}

impl Influence {
    /// Project a single catalog vertex with the same normalized weights as
    /// the GPU. Used to fit a thumbnail before submitting the character draw.
    pub fn posed_position(&self, position: [f32; 3], palette: &[Mat4]) -> Option<[f32; 3]> {
        if self.weights == [0.; 4] {
            return Some(position);
        }
        let mut point = Vec4::ZERO;
        let vertex = Vec4::new(position[0], position[1], position[2], 1.);
        for (joint, weight) in self.joints.into_iter().zip(self.weights) {
            if weight > 0. {
                point += (*palette.get(joint as usize)? * vertex) * weight;
            }
        }
        Some(point.truncate().to_array())
    }

    /// Joints contributing to this vertex's position, including a rigid binding.
    pub fn active_joints(&self) -> impl Iterator<Item = usize> {
        self.joints
            .into_iter()
            .zip(self.weights)
            .filter_map(|(slot, weight)| (weight > 0.).then_some(slot as usize))
    }

    /// Validates every slot and normalizes positive weights. All zeros preserve the vertex.
    pub fn new(joints: [u32; 4], weights: [f32; 4], joint_count: usize) -> Result<Self> {
        ensure!(
            joints.iter().all(|&slot| (slot as usize) < joint_count),
            "joint slot outside skinning palette"
        );
        ensure!(
            weights
                .iter()
                .all(|weight| weight.is_finite() && *weight >= 0.),
            "skinning weights must be finite and nonnegative"
        );
        let total: f64 = weights.iter().map(|&weight| f64::from(weight)).sum();
        let weights = if total > 0. {
            weights.map(|weight| (f64::from(weight) / total) as f32)
        } else {
            weights
        };
        Ok(Self { joints, weights })
    }

    /// Evaluate one skinned position for fitting cameras to a captured pose.
    pub fn position(&self, vertex: [f32; 3], palette: &[Mat4]) -> Result<Vec3> {
        let vertex = Vec3::from_array(vertex);
        let mut result = Vec3::ZERO;
        if self.weights == [0.; 4] {
            return Ok(vertex);
        }
        for (joint, weight) in self.joints.into_iter().zip(self.weights) {
            if weight > 0. {
                let matrix = palette
                    .get(joint as usize)
                    .ok_or_else(|| anyhow::anyhow!("joint outside camera palette"))?;
                result += matrix.transform_point3(vertex) * weight;
            }
        }
        ensure!(result.is_finite(), "invalid skinned position");
        Ok(result)
    }
}

#[test]
fn camera_positions_share_normalized_influences_and_rigid_vertices() -> Result<()> {
    let influence = Influence::new([0, 1, 1, 0], [2., 2., 0., 0.], 2)?;
    let palette = [Mat4::IDENTITY, Mat4::from_translation(2. * Vec3::X)];
    assert_eq!(
        influence.position([0., 1., 0.], &palette)?,
        Vec3::new(1., 1., 0.)
    );
    assert!(influence.position([0.; 3], &palette[..1]).is_err());
    let rigid = Influence::new([0; 4], [0.; 4], 1)?;
    assert_eq!(rigid.position([0., 1., 0.], &palette)?, Vec3::Y);
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct JointMatrices {
    position: [f32; 16],
    normal: [f32; 16],
}

/// GPU buffers for a mesh with immutable source geometry and a replaceable pose.
pub struct Skinning {
    bindings: BindGroup,
    inputs: [Buffer; 2],
    palette: Buffer,
    output: Buffer,
    joint_count: usize,
    workgroups: u32,
}

impl Skinning {
    /// Returns the deformed vertex buffer for GPU consumers and diagnostics.
    pub fn vertices(&self) -> &Buffer {
        &self.output
    }

    pub(super) fn source(&self) -> &Buffer {
        &self.inputs[0]
    }
}

/// Computes a single vertex stream shared by standard preview, scene color and scene shadows.
pub struct SkinningPipeline(ComputePipeline);

impl SkinningPipeline {
    /// Creates the skinning compute pipeline if the requested device can run it.
    pub fn new(device: &Device) -> Result<Self> {
        let limits = device.limits();
        ensure!(
            limits.max_compute_workgroup_size_x >= WORKGROUP_SIZE
                && limits.max_compute_invocations_per_workgroup >= WORKGROUP_SIZE
                && limits.max_storage_buffers_per_shader_stage >= 4,
            "device limits do not support GPU skinning"
        );
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Skinning"),
            source: ShaderSource::Wgsl(include_str!("skinning.wgsl").into()),
        });
        Ok(Self(device.create_compute_pipeline(
            &ComputePipelineDescriptor {
                label: Some("Skinning"),
                layout: None,
                module: &shader,
                entry_point: Some("skin"),
                compilation_options: Default::default(),
                cache: None,
            },
        )))
    }

    /// Uploads the morphed mesh and immutable skin weights, preserving indices and materials.
    pub fn upload(
        &self,
        device: &Device,
        renderer: &PreviewRenderer,
        mesh: &PreparedMesh,
        (materials, images): (&GpuMaterials, &[Option<usize>]),
        influences: &[Influence],
        joint_count: usize,
    ) -> Result<(GpuMesh, Skinning)> {
        ensure!(
            !influences.is_empty() && influences.len() == mesh.vertices.len(),
            "skinning requires one influence record per vertex"
        );
        ensure!(
            joint_count > 0
                && influences.iter().all(|influence| influence
                    .joints
                    .iter()
                    .all(|&slot| (slot as usize) < joint_count)),
            "joint slot outside skinning palette"
        );
        ensure!(
            mesh.vertices.iter().all(|vertex| vertex
                .position
                .iter()
                .chain(&vertex.normal)
                .all(|value| value.is_finite())),
            "non-finite skinned vertex"
        );
        let vertices = bytemuck::cast_slice(&mesh.vertices);
        let weights = bytemuck::cast_slice(influences);
        let palette_size = joint_count
            .checked_mul(std::mem::size_of::<JointMatrices>())
            .ok_or_else(|| anyhow::anyhow!("skinning palette size overflow"))?
            as u64;
        let limits = device.limits();
        let max_storage = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        ensure!(
            [vertices.len() as u64, weights.len() as u64, palette_size]
                .into_iter()
                .all(|size| size <= max_storage),
            "skinning buffer exceeds device limits"
        );
        let workgroups = u32::try_from(mesh.vertices.len())?.div_ceil(WORKGROUP_SIZE);
        ensure!(
            workgroups <= limits.max_compute_workgroups_per_dimension,
            "skinning dispatch exceeds device limits"
        );

        let model = renderer.upload_mesh(
            device,
            mesh,
            materials,
            images,
            BufferUsages::VERTEX | BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        )?;
        let input = |label, contents, usage| {
            device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage: BufferUsages::STORAGE | usage,
            })
        };
        let source = input("Skinning source vertices", vertices, BufferUsages::VERTEX);
        let weights = input("Skinning weights", weights, BufferUsages::empty());
        let skin = self.bind(
            device,
            [source, weights],
            model.vertex.clone(),
            joint_count,
            workgroups,
        );
        Ok((model, skin))
    }

    fn bind(
        &self,
        device: &Device,
        inputs: [Buffer; 2],
        output: Buffer,
        joint_count: usize,
        workgroups: u32,
    ) -> Skinning {
        let palette = device.create_buffer(&BufferDescriptor {
            label: Some("Skinning pose palette"),
            size: (joint_count * size_of::<JointMatrices>()) as u64,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bindings = device.create_bind_group(&BindGroupDescriptor {
            label: Some("Skinning buffers"),
            layout: &self.0.get_bind_group_layout(0),
            entries: [&inputs[0], &inputs[1], &palette, &output]
                .into_iter()
                .enumerate()
                .map(|(binding, buffer)| BindGroupEntry {
                    binding: binding as u32,
                    resource: buffer.as_entire_binding(),
                })
                .collect::<Vec<_>>()
                .as_slice(),
        });
        Skinning {
            bindings,
            inputs,
            palette,
            output,
            joint_count,
            workgroups,
        }
    }

    /// Share the immutable source and weights with an independent pose. The
    /// visible actor's vertices and palette must survive a thumbnail draw.
    pub fn separate_pose(&self, device: &Device, skin: &Skinning) -> Skinning {
        let output = device.create_buffer(&BufferDescriptor {
            label: Some("Independent skinning output"),
            size: skin.output.size(),
            usage: skin.output.usage(),
            mapped_at_creation: false,
        });
        self.bind(
            device,
            skin.inputs.clone(),
            output,
            skin.joint_count,
            skin.workgroups,
        )
    }

    /// Submits one pose before subsequent color or shadow draws on the same queue.
    pub fn dispatch(
        &self,
        device: &Device,
        queue: &Queue,
        skin: &Skinning,
        matrices: &[Mat4],
    ) -> Result<()> {
        ensure!(
            matrices.len() == skin.joint_count,
            "skinning palette length changed"
        );
        let palette = matrices
            .iter()
            .map(|matrix| {
                let linear = Mat3::from_mat4(*matrix);
                let determinant = linear.determinant();
                ensure!(
                    matrix.is_finite()
                        && matrix.row(3) == Vec4::W
                        && determinant.is_finite()
                        && determinant != 0.,
                    "skinning matrix must be finite, affine and invertible"
                );
                let normal = linear.inverse().transpose();
                ensure!(normal.is_finite(), "skinning normal matrix overflow");
                Ok(JointMatrices {
                    position: matrix.to_cols_array(),
                    normal: Mat4::from_mat3(normal).to_cols_array(),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        queue.write_buffer(&skin.palette, 0, bytemuck::cast_slice(&palette));
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.0);
            pass.set_bind_group(0, &skin.bindings, &[]);
            pass.dispatch_workgroups(skin.workgroups, 1, 1);
        }
        queue.submit([encoder.finish()]);
        Ok(())
    }
}
