//! A ParticleJet is a model part with four replayable births per quad.
//! It has its own vertex declaration and does not contain Swarm emitters.

use std::collections::BTreeMap;

use oh_dbpf::Tgi;

use super::{material::parameters, vrtf::Layout, Error, Rcol};

/// MATD shader selecting the particle-jet stream.
pub const PARTICLE_JET_SHADER: u32 = 0xff5e_6908;
/// MATD shader of falling rain, hail and snow. It reads the same stream and
/// parameters as a jet and hides whole births instead of slowing them.
pub const PRECIPITATION_SHADER: u32 = 0xe2e3_d67a;

/// A decoded part. Its triangle indices remain in the parent mesh.
#[derive(Debug, Clone)]
pub struct ParticleJet {
    /// Material draw ordinal.
    pub part: usize,
    /// Subtract from each triangle index to address this part's own vertices.
    pub first_vertex: u32,
    pub vertices: Vec<JetVertex>,
    pub material: JetMaterial,
}

/// Vertex inputs in structure-of-arrays order. A component selects one of
/// the four possible births, except in the initial corner and clock pair.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct JetVertex {
    /// Quad corner XY, phase in seconds and time multiplier.
    pub corner_clock: [f32; 4],
    pub lifetime: [f32; 4],
    pub speed: [f32; 4],
    pub spin: [f32; 4],
    /// The optional packed fourth UV set, normalized as signed shorts.
    pub ramp: [f32; 4],
    pub origin: [[f32; 4]; 3],
    pub direction: [[f32; 4]; 3],
}

/// Inputs of the selected MATD, before any per-object override.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct JetMaterial {
    pub texture: Option<Tgi>,
    pub ramp: Option<Tgi>,
    pub diffuse: [f32; 4],
    pub timeline: [f32; 4],
    pub births: [f32; 4],
    pub force: [f32; 3],
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub velocity_factor: f32,
    pub size_start: [f32; 2],
    pub size_end: [f32; 2],
    pub speed_stretch: f32,
    pub frames_per_second: f32,
    pub frames: [f32; 4],
    pub random_start: f32,
    pub night_only: bool,
    pub always_on: bool,
    pub rotate: bool,
    pub align: bool,
    pub across: bool,
    pub lighting: bool,
    pub direct_scale: f32,
    pub bloom: f32,
    pub additive: bool,
    pub dynamic_rate: Option<[f32; 4]>,
    pub lifetime_override: Option<f32>,
}

impl JetMaterial {
    pub(super) fn read(graph: &Rcol<'_>, block: &[u8]) -> Result<Self, Error> {
        let mut numbers = BTreeMap::new();
        let mut texture = None;
        let mut ramp = None;
        for field in parameters(block)? {
            let mut field = field?;
            match (field.kind, field.words) {
                (1, 1..=4) => {
                    let mut data = [0.; 4];
                    for slot in &mut data[..field.words] {
                        *slot = f32::from_le_bytes(field.value.array()?);
                    }
                    numbers.insert(field.hash, (field.words, data));
                }
                (4, 4 | 5) => {
                    let key = if field.words == 4 {
                        graph.key(field.value.word()?)
                    } else {
                        Some(field.value.itg()?)
                    }
                    .filter(|key| key.type_id != 0);
                    match field.hash {
                        0x52ce_211b => texture = key,
                        0x5818_35d6 => ramp = key,
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        let get = |hash, words| {
            numbers
                .get(&hash)
                .filter(|(n, _)| *n == words)
                .map(|(_, data)| *data)
        };
        let required =
            |hash, words| get(hash, words).ok_or(Error::Invalid("particle jet material"));
        let scalar = |hash| required(hash, 1).map(|v| v[0]);
        let pair = |hash| required(hash, 2).map(|[x, y, _, _]| [x, y]);
        let vector = |hash| required(hash, 3).map(|[x, y, z, _]| [x, y, z]);
        let optional = |hash, default| get(hash, 1).map_or(default, |v| v[0]);
        let flag = |hash| optional(hash, 0.) > 0.;
        let rotate = scalar(0x16bf_7a44)? != 0.;
        let destination = scalar(0x9bde_cb37)?;
        if scalar(0x2d13_b939)? != 1.
            || scalar(0x0995_e96c)? != 5.
            || !matches!(destination, 2. | 6.)
        {
            return Err(Error::Invalid("particle jet blend"));
        }
        Ok(Self {
            texture,
            ramp,
            diffuse: required(0x637d_aa05, 4)?,
            timeline: required(0x0081_ae98, 4)?,
            births: required(0x568e_0367, 4)?,
            force: vector(0xeba4_727b)?,
            position: vector(0xef36_d180)?,
            velocity: vector(0x1467_7578)?,
            velocity_factor: scalar(0x8e35_ccc0)?,
            size_start: pair(0x9a6c_2ec8)?,
            size_end: pair(0x891a_3133)?,
            speed_stretch: optional(0x6647_9028, 1.),
            frames_per_second: scalar(0x406a_de00)?,
            frames: required(0x1e5b_2324, 4)?,
            random_start: optional(0x7211_f24f, 0.),
            night_only: flag(0xac5d_0a82),
            always_on: flag(0xf019_641d),
            rotate,
            // The shader has no form that turns quads and lays them along
            // their way. Turning wins: snow asks for both.
            align: flag(0x17b7_8af6) && !rotate,
            across: flag(0x0188_5886),
            lighting: flag(0xa15e_4594),
            direct_scale: optional(0xef27_0ee4, 0.),
            bloom: scalar(0xe29b_a4ac)?,
            additive: destination == 2.,
            dynamic_rate: flag(0x1bc9_c810)
                .then(|| required(0x3da9_7098, 4))
                .transpose()?,
            lifetime_override: flag(0x1adb_8080).then(|| scalar(0x0895_ffe3)).transpose()?,
        })
    }
}

impl ParticleJet {
    pub(super) fn read(
        part: usize,
        first_vertex: u32,
        material: JetMaterial,
        layout: &Layout,
        stream: &[u8],
    ) -> Result<Self, Error> {
        let field = |usage, index, format| {
            layout
                .elements
                .iter()
                .find(|e| e.usage == usage && e.index == index && e.format == format)
                .ok_or(Error::Invalid("particle jet vertex declaration"))
        };
        let corner = field(0, 0, 1)?;
        let clock = field(2, 0, 1)?;
        let lifetime = field(2, 1, 3)?;
        let speed = field(2, 2, 3)?;
        let spin = field(2, 3, 3)?;
        let ramp = layout
            .elements
            .iter()
            .find(|e| e.usage == 2 && e.index == 4);
        if ramp.is_some_and(|e| e.format != 7) {
            return Err(Error::Invalid("particle jet color ramp declaration"));
        }
        let origin = [field(0, 1, 3)?, field(0, 2, 3)?, field(0, 3, 3)?];
        let direction = [field(1, 0, 3)?, field(1, 1, 3)?, field(1, 2, 3)?];
        if layout.stride == 0 || stream.len() % layout.stride != 0 {
            return Err(Error::Truncated("particle jet stream"));
        }
        let mut vertices = Vec::new();
        vertices.try_reserve_exact(stream.len() / layout.stride)?;
        for vertex in stream.chunks_exact(layout.stride) {
            let [x, y, ..] = corner.decode(vertex, 1.)?;
            let [phase, multiplier, ..] = clock.decode(vertex, 1.)?;
            vertices.push(JetVertex {
                corner_clock: [x, y, phase, multiplier],
                lifetime: lifetime.decode(vertex, 1.)?,
                speed: speed.decode(vertex, 1.)?,
                spin: spin.decode(vertex, 1.)?,
                ramp: ramp
                    .map(|e| e.decode(vertex, 1. / 32767.))
                    .transpose()?
                    .unwrap_or_default(),
                origin: [
                    origin[0].decode(vertex, 1.)?,
                    origin[1].decode(vertex, 1.)?,
                    origin[2].decode(vertex, 1.)?,
                ],
                direction: [
                    direction[0].decode(vertex, 1.)?,
                    direction[1].decode(vertex, 1.)?,
                    direction[2].decode(vertex, 1.)?,
                ],
            });
        }
        Ok(Self {
            part,
            first_vertex,
            vertices,
            material,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rcol::vrtf::Element;

    /// A material with the fields every jet has, turned and laid along as asked.
    fn material(rotate: f32, align: f32) -> Vec<u8> {
        let fields: [(u32, &[f32]); 17] = [
            (0x2d13_b939, &[1.]),
            (0x0995_e96c, &[5.]),
            (0x9bde_cb37, &[2.]),
            (0x637d_aa05, &[1.; 4]),
            (0x0081_ae98, &[40., 0.025, 10., 0.1]),
            (0x568e_0367, &[0., 10., 20., 30.]),
            (0xeba4_727b, &[0.; 3]),
            (0xef36_d180, &[0.; 3]),
            (0x1467_7578, &[0.; 3]),
            (0x8e35_ccc0, &[0.]),
            (0x9a6c_2ec8, &[0.02; 2]),
            (0x891a_3133, &[0.02; 2]),
            (0x406a_de00, &[0.001]),
            (0x1e5b_2324, &[0.25, 2., 0.5, 0.5]),
            (0xe29b_a4ac, &[0.6]),
            (0x16bf_7a44, &[rotate]),
            (0x17b7_8af6, &[align]),
        ];
        let mut block = b"MTNF\0\0\0\0\0\0\0\0".to_vec();
        block.extend((fields.len() as u32).to_le_bytes());
        let mut values = Vec::new();
        for (hash, value) in fields {
            let offset = 16 + 16 * fields.len() + values.len();
            for word in [hash, 1, value.len() as u32, offset as u32] {
                block.extend(word.to_le_bytes());
            }
            values.extend(value.iter().flat_map(|v| v.to_le_bytes()));
        }
        block.extend(values);
        block
    }

    #[test]
    fn a_jet_that_turns_does_not_lie_along_its_way() -> Result<(), Error> {
        let graph = Rcol {
            version: 3,
            chunks: Vec::new(),
            external: Vec::new(),
            public: 0,
        };
        for (rotate, align, expected) in [
            (0., 1., (false, true)),
            (1., 1., (true, false)),
            (5., 1., (true, false)),
            (0., 0., (false, false)),
        ] {
            let read = JetMaterial::read(&graph, &material(rotate, align))?;
            assert_eq!((read.rotate, read.align), expected, "{rotate} {align}");
        }
        Ok(())
    }

    #[test]
    fn particle_jet_declaration_keeps_both_layouts_and_signed_ramp_coordinates() -> Result<(), Error>
    {
        for with_ramp in [false, true] {
            let mut layout = Layout {
                stride: 0,
                elements: Vec::new(),
            };
            let mut stream = Vec::new();
            let mut field = |usage, index, format, bytes: &[u8]| {
                layout.elements.push(Element {
                    usage,
                    index,
                    format,
                    offset: stream.len(),
                });
                stream.extend_from_slice(bytes);
            };
            let values = |v: [f32; 4]| v.map(f32::to_le_bytes).concat();
            field(0, 0, 1, &values([-1., 1., 0., 0.])[..8]);
            field(2, 0, 1, &values([2.5, 0.5, 0., 0.])[..8]);
            for channel in 1..=3 {
                field(2, channel, 3, &values([channel as f32; 4]));
            }
            if with_ramp {
                field(
                    2,
                    4,
                    7,
                    &[0i16, 32767, -32767, 1].map(i16::to_le_bytes).concat(),
                );
            }
            for axis in 1..=3 {
                field(0, axis, 3, &values([axis as f32, 0., 1., -1.]));
            }
            for axis in 0..=2 {
                field(1, axis, 3, &values([2., 3., 4., axis as f32]));
            }
            layout.stride = stream.len();
            let read = |layout: &Layout, bytes: &[u8]| {
                ParticleJet::read(3, 17, JetMaterial::default(), layout, bytes)
            };
            let jet = read(&layout, &stream)?;
            assert_eq!(jet.part, 3);
            assert_eq!(jet.first_vertex, 17);
            let v = jet.vertices[0];
            assert_eq!(v.corner_clock, [-1., 1., 2.5, 0.5]);
            assert_eq!(v.lifetime, [1.; 4]);
            assert_eq!(v.speed, [2.; 4]);
            assert_eq!(v.spin, [3.; 4]);
            assert_eq!(v.origin[2], [3., 0., 1., -1.]);
            assert_eq!(v.direction[1], [2., 3., 4., 1.]);
            assert_eq!(
                v.ramp,
                if with_ramp {
                    [0., 1., -1., 1. / 32767.]
                } else {
                    [0.; 4]
                }
            );
            assert!(read(&layout, &stream[..stream.len() - 1]).is_err());
            layout.elements.pop();
            assert!(read(&layout, &stream).is_err());
        }
        Ok(())
    }
}
