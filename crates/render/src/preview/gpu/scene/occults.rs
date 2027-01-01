//! The skin and eyes of vampires, genies, werewolves and aliens. They stay
//! solid surfaces in the light of the scene and only take other colors and a
//! share in the bloom. Hair, clothes and the shadow are those of any Sim.
use super::{resources::SimPipelines, vertex_layouts, GpuMesh, PreviewRenderer, SimParts};
use crate::preview::{Skinning, Vertex};
use wgpu::*;

/// The surfaces that have a look of their own on an occult Sim.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum OccultSurface {
    /// The cold, faintly glowing skin of vampires and genies.
    Skin,
    /// The bright irises of vampires and werewolves.
    BrightEyes,
    /// The black eyes of aliens.
    BlackEyes,
}

pub(super) const SURFACES: [OccultSurface; 3] = [
    OccultSurface::Skin,
    OccultSurface::BrightEyes,
    OccultSurface::BlackEyes,
];

impl OccultSurface {
    /// The fragment and vertex programs.
    pub(in crate::preview::gpu) fn entries(self) -> (&'static str, &'static str) {
        match self {
            Self::Skin => ("shaded_occult_skin", "vertex"),
            Self::BrightEyes => ("shaded_bright_eyes", "posed_eye_vertex"),
            Self::BlackEyes => ("shaded_black_eyes", "vertex"),
        }
    }

    /// The vertices, the instance and for bright eyes the unposed vertices.
    pub(in crate::preview::gpu) fn vertex_layouts(
        self,
    ) -> [Option<VertexBufferLayout<'static>>; 3] {
        const REST: [VertexAttribute; 1] = [VertexAttribute {
            format: VertexFormat::Float32x3,
            offset: std::mem::offset_of!(Vertex, position) as u64,
            shader_location: 5,
        }];
        let [vertices, instances, _] = vertex_layouts(false);
        let rest = (self == Self::BrightEyes).then_some(VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: VertexStepMode::Vertex,
            attributes: &REST,
        });
        [vertices, instances, rest]
    }
}

/// The occult look of one mesh and the parts that take part in it.
pub(in crate::preview::gpu) struct Occult {
    /// The parts that keep their own material.
    pub(in crate::preview::gpu) plain: SimParts,
    parts: Vec<(usize, OccultSurface)>,
    /// The vertices before the pose, which tell where an eye looks.
    rest: Buffer,
}

impl GpuMesh {
    /// Draws the named parts of a Sim with an occult look from the next frame
    /// on. The others keep their material, and without any part all do. The
    /// look of a ghost hides this one.
    pub fn set_occult(&mut self, parts: &[(usize, OccultSurface)], skin: Option<&Skinning>) {
        self.occult = None;
        if parts.is_empty() {
            return;
        }
        if self.sim.is_none() {
            self.set_sim(&[], &[]);
        }
        let Some(sim) = &self.sim else { return };
        let (own, body): (Vec<_>, Vec<_>) =
            (sim.body.iter()).partition(|&&part| parts.iter().any(|&(occult, _)| occult == part));
        self.occult = Some(Occult {
            plain: SimParts {
                body,
                hair: sim.hair.clone(),
                two_sided: sim.two_sided.clone(),
            },
            parts: (parts.iter().copied())
                .filter(|(part, _)| own.contains(part))
                .collect(),
            rest: skin.map_or(&self.vertex, Skinning::source).clone(),
        });
    }

    /// The surfaces of the occult look the mesh has now.
    pub fn occult_parts(&self) -> &[(usize, OccultSurface)] {
        self.occult.as_ref().map_or(&[], |occult| &occult.parts)
    }

    pub(super) fn visible_occult(&self) -> Option<&Occult> {
        self.occult.as_ref().filter(|_| self.ghost.is_none())
    }
}

impl Occult {
    /// Draws the parts that `SimParts` left out. Passes for depth alone have
    /// no pipelines for them and use those of the body.
    pub(super) fn draw(
        &self,
        preview: &PreviewRenderer,
        pass: &mut RenderPass<'_>,
        mesh: &GpuMesh,
        pipelines: &SimPipelines,
        bloom: bool,
    ) {
        pass.set_vertex_buffer(0, mesh.vertex.slice(..));
        pass.set_vertex_buffer(2, self.rest.slice(..));
        pass.set_index_buffer(mesh.triangles.slice(..), IndexFormat::Uint32);
        for &(part, surface) in &self.parts {
            if !mesh.has_solid_part(part) {
                continue;
            }
            let mut pipeline = pipelines.occult.get().map(|all| &all[surface as usize]);
            if surface == OccultSurface::Skin {
                // A map without skin has nothing to change.
                let garment = mesh.part_images[part]
                    .and_then(|index| mesh.materials.garments.get(index)?.as_ref());
                match garment {
                    Some(garment) => pass.set_bind_group(3, garment, &[]),
                    None => pipeline = None,
                }
            }
            pass.set_pipeline(pipeline.unwrap_or(&pipelines.body));
            pass.set_bind_group(1, preview.solid_binding(mesh, part, bloom), &[]);
            pass.draw_indexed(mesh.draws[part].clone(), 0, 0..1);
        }
    }
}

/// The coverage of what a Sim wears over its skin.
pub(in crate::preview::gpu) fn garment_layout(device: &Device) -> BindGroupLayout {
    device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("Garment over skin layout"),
        entries: &[BindGroupLayoutEntry {
            binding: 0,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: true },
                view_dimension: TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        }],
    })
}
