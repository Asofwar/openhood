//! Vertex motion in a Swarm model with a ParticleAnim material.

use super::{material::parameters, vrtf::Layout, Error};

pub const PARTICLE_ANIM_SHADER: u32 = 0x460e_93f4;

/// The selected MATD provides the shared time scale and motion axis.
#[derive(Debug, Clone, Copy)]
pub struct AnimMaterial {
    pub speed: f32,
    pub direction: [f32; 3],
    pub uv_scale: [f32; 2],
    pub selector: f32,
}

/// Extra streams for one animated part. Positions and indices belong to the parent mesh.
#[derive(Debug)]
pub struct ParticleAnimation {
    pub part: usize,
    pub first_vertex: u32,
    pub material: AnimMaterial,
    pub vertices: Vec<AnimVertex>,
}

#[derive(Debug, Clone, Copy)]
pub struct AnimVertex {
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    /// Signed displacement weight and time offset.
    pub motion: [f32; 2],
}

impl AnimMaterial {
    pub(super) fn read(block: &[u8]) -> Result<Option<Self>, Error> {
        let (mut speed, mut direction, mut selector, mut uv_scale) = (None, None, None, None);
        for field in parameters(block)? {
            let mut field = field?;
            if field.kind != 1 {
                continue;
            }
            let mut scalar = || {
                let f = f32::from_le_bytes(field.value.array()?);
                f.is_finite()
                    .then_some(f)
                    .ok_or(Error::Invalid("ParticleAnim parameter"))
            };
            match (field.hash, field.words) {
                (0xd600_cb63, 1) => speed = Some(scalar()?),
                (0x3f89_c2ef, 4) => direction = Some([scalar()?, scalar()?, scalar()?]),
                (0x91ee_baff, 3) => selector = Some(scalar()?),
                (0x2d4e_507e, 2) => uv_scale = Some([scalar()?, scalar()?]),
                _ => {}
            }
        }
        let (Some(speed), Some(direction), Some(selector), Some(uv_scale)) =
            (speed, direction, selector, uv_scale)
        else {
            return Ok(None);
        };
        Ok(Some(Self {
            speed,
            direction,
            uv_scale,
            selector,
        }))
    }
}

impl ParticleAnimation {
    pub(super) fn read(
        part: usize,
        first_vertex: u32,
        material: AnimMaterial,
        layout: &Layout,
        stream: &[u8],
    ) -> Result<Option<Self>, Error> {
        let field = |usage, index, format| {
            layout
                .elements
                .iter()
                .find(|e| (e.usage, e.index, e.format) == (usage, index, format))
        };
        let (Some(normal), Some(uv), Some(motion)) =
            (field(1, 0, 5), field(2, 0, 6), field(2, 1, 6))
        else {
            return Ok(None);
        };
        if layout.stride == 0 || stream.len() % layout.stride != 0 {
            return Err(Error::Truncated("ParticleAnim stream"));
        }
        let mut vertices = Vec::new();
        vertices.try_reserve_exact(stream.len() / layout.stride)?;
        for vertex in stream.chunks_exact(layout.stride) {
            let [u, v, ..] = uv.decode(vertex, material.selector)?;
            let [weight, offset, ..] = motion.decode(vertex, material.selector)?;
            vertices.push(AnimVertex {
                normal: normal.decode_color(vertex)?.map(|v| 2. * v - 1.),
                uv: [u * material.uv_scale[0], v * material.uv_scale[1]],
                motion: [weight, offset],
            });
        }
        Ok(Some(Self {
            part,
            first_vertex,
            material,
            vertices,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rcol::vrtf::Element;

    #[test]
    fn packed_animation_uses_the_same_selector_for_both_channels() -> Result<(), Error> {
        let fields = [
            (0xd600_cb63_u32, &[2.5_f32][..]),
            (0x3f89_c2ef, &[0., 1., 0., 1.]),
            (0x91ee_baff, &[0.25, 0.5, 0.]),
            (0x2d4e_507e, &[2., 3.]),
        ];
        let mut block = b"MTNF".to_vec();
        block.extend([0; 8]);
        block.extend((fields.len() as u32).to_le_bytes());
        let mut data = Vec::new();
        for (name, values) in fields {
            let offset = 16 * (1 + fields.len()) + data.len();
            block.extend(
                [name, 1, values.len() as u32, offset as u32]
                    .map(u32::to_le_bytes)
                    .concat(),
            );
            data.extend(values.iter().flat_map(|v| v.to_le_bytes()));
        }
        block.extend(data);
        let material = AnimMaterial::read(&block)?.expect("complete material");
        assert_eq!(material.direction, [0., 1., 0.]);
        assert_eq!(material.speed, 2.5);
        let mut layout = Layout {
            stride: 12,
            elements: vec![
                Element {
                    usage: 1,
                    index: 0,
                    format: 5,
                    offset: 0,
                },
                Element {
                    usage: 2,
                    index: 1,
                    format: 6,
                    offset: 4,
                },
                Element {
                    usage: 2,
                    index: 0,
                    format: 6,
                    offset: 8,
                },
            ],
        };
        let mut stream = vec![0, 255, 0, 128];
        stream.extend([-2_i16, 3, 1, 2].map(i16::to_le_bytes).concat());
        let anim = ParticleAnimation::read(2, 5, material, &layout, &stream)?.unwrap();
        assert_eq!(anim.vertices[0].normal, [-1., 1., -1.]);
        assert_eq!(anim.vertices[0].uv, [0.5, 1.5]);
        assert_eq!(anim.vertices[0].motion, [-0.5, 0.75]);
        assert!(ParticleAnimation::read(0, 0, material, &layout, &stream[..11]).is_err());
        layout.elements.remove(1);
        assert!(ParticleAnimation::read(0, 0, material, &layout, &stream)?.is_none());
        Ok(())
    }
}
