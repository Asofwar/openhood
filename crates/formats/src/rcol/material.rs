use oh_dbpf::Tgi;

use super::{
    mesh::{Blend, TextureBinding},
    reader::Reader,
    Chunk, Error, Rcol, Target, DIFFUSE_MAP, FULL_BRIGHT_SHADER,
};

const UV_SCALES: u32 = 0x4205_20e9;
const UV_SCALE: u32 = 0x159b_a53e;
const UV_OFFSET: u32 = 0x5758_2869;
const POS_SCALE: u32 = 0x4876_48e5;
const POS_OFFSET: u32 = 0x790e_bf2c;
const BLOOM_FACTOR: u32 = 0x4168_508b;
const VERTEX_COLOR_SCALE: u32 = 0xa2fd_73ca;
const ALPHA_MASK_THRESHOLD: u32 = 0xe77a_2b60;
const INDICATOR_SHADER: u32 = 0xdef1_6564;
/// The baked light of a CASRoom material and its factor.
const ROOM_LIGHT_MAP: u32 = 0xe7ca_9166;
const ROOM_LIGHT_SCALE: u32 = 0x4f7d_cb9b;
const PHONG_SHADER: u32 = 0xb910_5a6d;
/// The smallest AlphaMaskThreshold that turns the alpha test of a material on.
const ALPHA_TEST_FROM: f32 = 1. / 255.;
/// Factor that a surface shader applies to its diffuse map.
const DIFFUSE: u32 = 0x637d_aa05;
const SPECULAR: u32 = 0x2ce1_1842;
const SPECULAR_MAP: u32 = 0xad52_8a60;
const SHININESS: u32 = 0xf755_f7ff;
const FRESNEL_OFFSET: u32 = 0xfb66_a8cb;
const SPEC_STYLE: u32 = 0x9554_d40f;
/// Exponent of the cosine between a glow and the view.
const CONTOUR_SMOOTHING: u32 = 0x1e27_dccd;
/// Distance in metres up to which a glow keeps its strength.
const FADE_DISTANCE: u32 = 0x9572_10ea;
const NOISE_MAP_SCALE: u32 = 0x5e86_dea1;
/// The effects that add an `EmissionMap` to the light of a surface:
/// `RabbitHoleHighDetail`, `RabbitHoleMediumDetail` and one of windows alone.
const HIGH_DETAIL_SHADER: u32 = 0x8d34_6bbc;
const MEDIUM_DETAIL_SHADER: u32 = 0xaede_7105;
const WINDOW_SHADER: u32 = 0x7b03_6c01;
const EMISSION_MAP: u32 = 0xf303_d152;
const EMISSION_UV_SELECTOR: u32 = 0xbc82_3ddc;
const EMISSIVE_LIGHT: u32 = 0x8ef7_1c85;
const EMISSIVE_BLOOM: u32 = 0x490e_6eb4;

/// MATD parameters used by the Plumbob technique. The model supplies both
/// its motion and its optical properties, even without texture references.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IndicatorMaterial {
    pub rotation_speed: f32,
    pub bounce: f32,
    pub diffuse: [f32; 3],
    pub specular: [f32; 3],
    pub fresnel: f32,
    pub refraction: f32,
}

impl IndicatorMaterial {
    fn read(block: &[u8]) -> Result<Self, Error> {
        let mut diffuse = None;
        let mut specular = None;
        let mut rotation_speed = None;
        let mut bounce = None;
        let mut fresnel = None;
        let mut refraction = None;
        let invalid = || Error::Invalid("indicator material");
        for field in parameters(block)? {
            let Parameter {
                hash,
                kind,
                words,
                mut value,
            } = field?;
            let mut scalar = || {
                let n = f32::from_le_bytes(value.array()?);
                n.is_finite().then_some(n).ok_or_else(invalid)
            };
            match (hash, kind, words) {
                (0x637d_aa05, 1, 3) => diffuse = Some([scalar()?, scalar()?, scalar()?]),
                (0x2ce1_1842, 1, 3) => specular = Some([scalar()?, scalar()?, scalar()?]),
                (0x3200_3ad4, 1, 1) => rotation_speed = Some(scalar()?),
                (0xd854_2d8b, 1, 1) => bounce = Some(scalar()?),
                (0xfb66_a8cb, 1, 1) => fresnel = Some(scalar()?),
                (0xc3c4_72a1, 1, 1) => refraction = Some(scalar()?),
                _ => {}
            }
        }
        Ok(Self {
            diffuse: diffuse.ok_or_else(invalid)?,
            specular: specular.ok_or_else(invalid)?,
            rotation_speed: rotation_speed.ok_or_else(invalid)?,
            bounce: bounce.ok_or_else(invalid)?,
            fresnel: fresnel.ok_or_else(invalid)?,
            refraction: refraction.ok_or_else(invalid)?,
        })
    }
}

/// Constants of a CASRoom material.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RoomLight {
    pub(super) map: Option<Tgi>,
    pub(super) strength: [f32; 3],
    /// Scale of the packed second UV set.
    pub(super) uv_scale: f32,
}

/// A map that lights a surface, and where it lies.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Emission {
    pub(super) map: super::Emission,
    /// Set of texture coordinates and the scale of its packed values.
    pub(super) uv: (u32, f32),
}

#[derive(Default)]
pub(super) struct Surface {
    pub(super) shader: Option<u32>,
    pub(super) indicator: Option<IndicatorMaterial>,
    pub(super) jet: Option<super::JetMaterial>,
    pub(super) animation: Option<super::AnimMaterial>,
    pub(super) bloom_factor: Option<f32>,
    pub(super) diffuse: Option<Tgi>,
    pub(super) overlay: Option<Tgi>,
    pub(super) vertex_color_scale: Option<[f32; 3]>,
    pub(super) alpha_threshold: Option<f32>,
    pub(super) room: Option<RoomLight>,
    /// The Diffuse factor of a Phong material without a diffuse map.
    pub(super) plain_color: Option<[f32; 3]>,
    pub(super) blend: Option<Blend>,
    pub(super) emission: Option<Emission>,
    pub(super) diffuse_use: Option<super::DiffuseUse>,
}

/// The parameters of a FullBright material.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct FullBright {
    pub(super) bloom_factor: Option<f32>,
    pub(super) diffuse: Option<Tgi>,
    pub(super) vertex_color_scale: Option<[f32; 3]>,
    pub(super) alpha_threshold: Option<f32>,
}

impl Surface {
    pub(super) fn full_bright(&self) -> Option<FullBright> {
        (self.shader == Some(FULL_BRIGHT_SHADER)).then_some(FullBright {
            bloom_factor: self.bloom_factor,
            diffuse: self.diffuse,
            vertex_color_scale: self.vertex_color_scale,
            alpha_threshold: self.alpha_threshold,
        })
    }
}

/// A named material for one group of an internal MLOD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialVariant {
    pub lod: Tgi,
    pub group: usize,
    pub name: u32,
    pub material: Tgi,
    pub textures: Vec<TextureBinding>,
}

impl Rcol<'_> {
    /// Resolves named material states of the first MLOD block.
    pub fn material_variants(&self) -> Result<Vec<MaterialVariant>, Error> {
        self.material_variants_from(self.mlod_chunk(None)?)
    }

    /// Resolves named material states of the MLOD with this internal key.
    pub fn material_variants_for(&self, key: Tgi) -> Result<Vec<MaterialVariant>, Error> {
        self.material_variants_from(self.mlod_chunk(Some(key))?)
    }

    fn material_variants_from(&self, lod: &Chunk<'_>) -> Result<Vec<MaterialVariant>, Error> {
        let mut variants = Vec::new();
        for (group, mesh) in super::mlod::parse(lod.data)?.into_iter().enumerate() {
            let Some(Target::Chunk(index)) = self.resolve(mesh.material) else {
                continue;
            };
            let data = self.chunks[index].data;
            if !data.starts_with(b"MTST") {
                continue;
            }
            let mut set = Reader::tagged(data, b"MTST", "MTST")?;
            let version = set.word()?;
            if version != 0x200 {
                return Err(Error::Version(version));
            }
            set.skip(8)?;
            let count = set.count()?;
            if count > set.remaining().len() / 8 {
                return Err(Error::Truncated("MTST entries"));
            }
            for _ in 0..count {
                let reference = set.word()?;
                let name = set.word()?;
                let matd = self.chunk(reference, b"MATD", "MTST material")?;
                let mut material = Material::default();
                material.read_material(self, matd.data)?;
                variants.push(MaterialVariant {
                    lod: lod.tgi,
                    group,
                    name,
                    material: matd.tgi,
                    textures: material.textures,
                });
            }
        }
        Ok(variants)
    }
}

pub(super) struct Material {
    pub(super) materials: Vec<Tgi>,
    pub(super) textures: Vec<TextureBinding>,
    pub(super) surface: Surface,
    /// Named states of the material set that mix unlike its default. None is solid.
    pub(super) blend_states: Vec<(u32, Option<Blend>)>,
    /// Named states of which the default or the state itself is FullBright.
    pub(super) full_bright_states: Vec<(u32, Option<FullBright>)>,
    /// Named states that glow unlike the default.
    pub(super) emission_states: Vec<(u32, Option<Emission>)>,
    /// Named states that use the diffuse map unlike the default.
    pub(super) diffuse_states: Vec<(u32, Option<super::DiffuseUse>)>,
    pub(super) packed_uv_scale: f32,
    pub(super) uv_scale: [f32; 2],
    pub(super) uv_offset: [f32; 2],
    pub(super) pos_scale: [f32; 3],
    pub(super) pos_offset: [f32; 3],
}

impl Default for Material {
    fn default() -> Self {
        Self {
            materials: Vec::new(),
            textures: Vec::new(),
            surface: Surface::default(),
            blend_states: Vec::new(),
            full_bright_states: Vec::new(),
            emission_states: Vec::new(),
            diffuse_states: Vec::new(),
            packed_uv_scale: 1.0 / 32767.0,
            uv_scale: [1.0; 2],
            uv_offset: [0.0; 2],
            pos_scale: [1.0; 3],
            pos_offset: [0.0; 3],
        }
    }
}

impl Material {
    pub(super) fn load(graph: &Rcol<'_>, primary: u32, transform: u32) -> Result<Self, Error> {
        let mut material = Self::default();
        material.surface = material.read_ref(graph, primary, true)?;
        if transform != primary {
            let _ = material.read_ref(graph, transform, false)?;
        }
        Ok(material)
    }

    fn read_ref(
        &mut self,
        graph: &Rcol<'_>,
        reference: u32,
        allow_set: bool,
    ) -> Result<Surface, Error> {
        let Some(key) = graph.key(reference) else {
            return Ok(Surface::default());
        };
        self.materials.push(key);
        let Some(Target::Chunk(index)) = graph.resolve(reference) else {
            return Ok(Surface::default());
        };
        let data = graph.chunks[index].data;
        if allow_set && data.starts_with(b"MTST") {
            let mut set = Reader::tagged(data, b"MTST", "MTST")?;
            set.skip(8)?;
            let default = set.word()?;
            let count = set.count()?;
            if count > set.remaining().len() / 8 {
                return Err(Error::Truncated("MTST entries"));
            }
            let surface = self.read_ref(graph, default, false)?;
            let uv = self.packed_uv_scale;
            let mut named = std::collections::BTreeSet::new();
            for _ in 0..count {
                let reference = set.word()?;
                let name = set.word()?;
                let other;
                let state = if reference != default {
                    other = self.read_ref(graph, reference, false)?;
                    &other
                } else {
                    &surface
                };
                // The first entry of a name counts, even one like the default.
                if !named.insert(name) {
                    continue;
                }
                // An unknown translucent shader must not make a part solid.
                let solid = matches!(state.shader, Some(PHONG_SHADER | FULL_BRIGHT_SHADER));
                if state.blend != surface.blend && (state.blend.is_some() || solid) {
                    self.blend_states.push((name, state.blend));
                }
                let (bright, default) = (state.full_bright(), surface.full_bright());
                if bright != default {
                    self.full_bright_states.push((name, bright));
                }
                if state.emission != surface.emission {
                    self.emission_states.push((name, state.emission));
                }
                if state.diffuse_use != surface.diffuse_use {
                    self.diffuse_states.push((name, state.diffuse_use));
                }
            }
            self.packed_uv_scale = uv;
            Ok(surface)
        } else if data.starts_with(b"MATD") {
            self.read_material(graph, data)
        } else {
            Ok(Surface::default())
        }
    }

    pub(super) fn read_material(
        &mut self,
        graph: &Rcol<'_>,
        data: &[u8],
    ) -> Result<Surface, Error> {
        let (shader, header) = material_header(data)?;
        let mut surface = Surface {
            shader: (shader != 0).then_some(shader),
            indicator: (shader == INDICATOR_SHADER)
                .then(|| IndicatorMaterial::read(header.remaining()))
                .transpose()?,
            jet: matches!(
                shader,
                super::PARTICLE_JET_SHADER | super::PRECIPITATION_SHADER
            )
            .then(|| super::JetMaterial::read(graph, header.remaining()))
            .transpose()?,
            animation: if shader == super::PARTICLE_ANIM_SHADER {
                super::AnimMaterial::read(header.remaining())?
            } else {
                None
            },
            room: (shader == super::CAS_ROOM_SHADER).then_some(RoomLight {
                map: None,
                strength: [1.; 3],
                uv_scale: 1. / 32767.,
            }),
            blend: Blend::of(shader),
            ..Surface::default()
        };
        let glows = matches!(
            shader,
            HIGH_DETAIL_SHADER | MEDIUM_DETAIL_SHADER | WINDOW_SHADER
        );
        let factors = matches!(
            shader,
            PHONG_SHADER | HIGH_DETAIL_SHADER | MEDIUM_DETAIL_SHADER
        );
        let mut color = None;
        let mut threshold = 0.;
        let mut emission_map = None;
        let mut emissive = [1.; 2];
        let mut emission_uv = None;
        let mut has_map = false;
        let mut specular_map = None;
        let mut specular = [f32::NAN; 3];
        // Shininess, FresnelOffset and SpecStyle.
        let mut gloss = [f32::NAN; 3];
        for parameter in parameters(header.remaining())? {
            let Parameter {
                hash: parameter,
                kind,
                words,
                mut value,
            } = parameter?;
            if kind == 4 {
                let texture = match words {
                    4 => graph.key(value.word()?),
                    5 => Some(value.itg()?),
                    _ => None,
                };
                if let Some(texture) = texture.filter(|key| key.type_id != 0) {
                    has_map |= parameter == DIFFUSE_MAP;
                    if parameter == SPECULAR_MAP {
                        specular_map.get_or_insert(texture);
                    }
                    if glows && parameter == EMISSION_MAP {
                        emission_map.get_or_insert(texture);
                    }
                    if parameter == super::DIRT_OVERLAY {
                        surface.overlay.get_or_insert(texture);
                    }
                    if let Some(room) = surface.room.as_mut() {
                        if parameter == ROOM_LIGHT_MAP {
                            room.map.get_or_insert(texture);
                        }
                    }
                    if shader == FULL_BRIGHT_SHADER && parameter == DIFFUSE_MAP {
                        surface.diffuse.get_or_insert(texture);
                    }
                    self.textures.push(TextureBinding { parameter, texture });
                }
            } else if kind == 1 {
                match (&mut surface.blend, parameter) {
                    (Some(Blend::Glass { diffuse } | Blend::Glow { diffuse, .. }), DIFFUSE)
                        if words >= 3 && shader != super::GLASS_FOR_RABBIT_HOLES_SHADER =>
                    {
                        read_components(&mut value, &mut diffuse[..words.min(4)])?
                    }
                    (Some(Blend::Glow { contour, .. }), CONTOUR_SMOOTHING) if words == 1 => {
                        read_components(&mut value, std::slice::from_mut(contour))?;
                    }
                    (Some(Blend::Glow { fade, .. }), FADE_DISTANCE) if words == 1 => {
                        read_components(&mut value, std::slice::from_mut(fade))?;
                    }
                    _ => {}
                }
                match parameter {
                    DIFFUSE if factors && words >= 3 => {
                        let mut factor = [f32::NAN, f32::NAN, f32::NAN, 1.];
                        read_components(&mut value, &mut factor[..words.min(4)])?;
                        color = Some(factor).filter(|color| color.iter().all(|c| c.is_finite()));
                    }
                    ALPHA_MASK_THRESHOLD if factors && words == 1 => {
                        read_components(&mut value, std::slice::from_mut(&mut threshold))?;
                    }
                    SPECULAR if words >= 3 => read_components(&mut value, &mut specular)?,
                    SHININESS if words == 1 => read_components(&mut value, &mut gloss[..1])?,
                    FRESNEL_OFFSET if words == 1 => read_components(&mut value, &mut gloss[1..2])?,
                    SPEC_STYLE if words == 1 => read_components(&mut value, &mut gloss[2..])?,
                    ROOM_LIGHT_SCALE if words >= 3 => {
                        if let Some(room) = surface.room.as_mut() {
                            read_components(&mut value, &mut room.strength)?;
                        }
                    }
                    BLOOM_FACTOR if shader == FULL_BRIGHT_SHADER && words == 1 => {
                        let factor = f32::from_le_bytes(value.array()?);
                        if factor.is_finite() && factor >= 0.0 {
                            surface.bloom_factor = Some(factor);
                        }
                    }
                    VERTEX_COLOR_SCALE if shader == FULL_BRIGHT_SHADER && words == 3 => {
                        let scale = [
                            f32::from_le_bytes(value.array()?),
                            f32::from_le_bytes(value.array()?),
                            f32::from_le_bytes(value.array()?),
                        ];
                        if scale.iter().all(|channel| channel.is_finite()) {
                            surface.vertex_color_scale = Some(scale);
                        }
                    }
                    ALPHA_MASK_THRESHOLD if shader == FULL_BRIGHT_SHADER && words == 1 => {
                        let threshold = f32::from_le_bytes(value.array()?);
                        if threshold.is_finite() {
                            surface.alpha_threshold = Some(threshold);
                        }
                    }
                    EMISSIVE_LIGHT if words == 1 => {
                        read_components(&mut value, &mut emissive[..1])?;
                    }
                    EMISSIVE_BLOOM if words == 1 => {
                        read_components(&mut value, &mut emissive[1..])?;
                    }
                    EMISSION_UV_SELECTOR if words == 3 => {
                        let mut scales = [0.; 3];
                        read_components(&mut value, &mut scales)?;
                        // One of the three sets has a scale, the others have zero.
                        let set = scales.iter().position(|scale| *scale != 0.).unwrap_or(0);
                        emission_uv = Some((set as u32, scales[set]));
                    }
                    UV_SCALES if words >= 1 => {
                        let scale = f32::from_le_bytes(value.array()?);
                        if scale.is_finite() && scale != 0.0 {
                            self.packed_uv_scale = scale;
                        }
                        if let Some(room) = surface.room.as_mut().filter(|_| words >= 2) {
                            read_components(&mut value, std::slice::from_mut(&mut room.uv_scale))?;
                        }
                    }
                    UV_SCALE if words >= 2 => read_components(&mut value, &mut self.uv_scale)?,
                    UV_OFFSET if words >= 2 => read_components(&mut value, &mut self.uv_offset)?,
                    POS_SCALE if words >= 3 => read_components(&mut value, &mut self.pos_scale)?,
                    POS_OFFSET if words >= 3 => read_components(&mut value, &mut self.pos_offset)?,
                    _ => {}
                }
            }
        }
        if !has_map {
            let color = color.filter(|_| shader == PHONG_SHADER);
            surface.plain_color = color.map(|[r, g, b, _]| [r, g, b]);
        } else if factors {
            let [r, g, b, a] = color.unwrap_or([1.; 4]);
            // Only Phong multiplies the alpha as well, and the medium detail has no test.
            let a = if shader == PHONG_SHADER { a } else { 1. };
            let tested = threshold > ALPHA_TEST_FROM && shader != MEDIUM_DETAIL_SHADER;
            surface.diffuse_use = Some(super::DiffuseUse {
                color: [r, g, b],
                cutoff: match tested {
                    true if a > 0. => threshold / 255. / a,
                    true => f32::MAX,
                    false => 0.,
                },
                // What the game takes for a missing parameter is not known.
                shine: specular_map
                    .filter(|_| shader == PHONG_SHADER && specular.iter().any(|share| *share > 0.))
                    .filter(|_| {
                        specular
                            .iter()
                            .chain(&gloss)
                            .all(|v| v.is_finite() && *v >= 0.)
                    })
                    .map(|map| super::Shine {
                        map,
                        color: specular,
                        power: gloss[0],
                        offset: gloss[1],
                        level: gloss[2],
                    }),
            });
        }
        surface.emission = emission_map
            .filter(|_| emissive.iter().all(|value| *value >= 0.))
            .map(|map| Emission {
                map: super::Emission {
                    map,
                    light: emissive[0],
                    // This shader has no factor for the bloom.
                    bloom: if shader == WINDOW_SHADER {
                        0.
                    } else {
                        emissive[1]
                    },
                },
                uv: emission_uv.unwrap_or((0, self.packed_uv_scale)),
            });
        Ok(surface)
    }
}

pub(crate) struct Parameter<'a> {
    pub(crate) hash: u32,
    pub(crate) kind: u32,
    pub(crate) words: usize,
    pub(crate) value: Reader<'a>,
}

pub(crate) fn parameters(
    block: &[u8],
) -> Result<impl Iterator<Item = Result<Parameter<'_>, Error>>, Error> {
    let mut fields = Reader::new(block, "material parameter table");
    let tag = fields.array::<4>()?;
    if !matches!(&tag, b"MTNF" | b"MTRL") {
        return Err(Error::Invalid("material parameter tag"));
    }
    fields.skip(8)?;
    let count = fields.count()?;
    let size = count
        .checked_mul(16)
        .ok_or(Error::Truncated("material parameter table"))?;
    let mut fields = Reader::new(fields.take(size)?, "material parameter");
    Ok((0..count).map(move |_| {
        let hash = fields.word()?;
        let kind = fields.word()?;
        let words = fields.count()?;
        let offset = fields.count()?;
        let length = words
            .checked_mul(4)
            .ok_or(Error::Truncated("material parameter data"))?;
        let data = block
            .get(offset..)
            .and_then(|tail| tail.get(..length))
            .ok_or(Error::Truncated("material parameter data"))?;
        Ok(Parameter {
            hash,
            kind,
            words,
            value: Reader::new(data, "material value"),
        })
    }))
}

/// The parameter block of a MATD chunk, after its header.
fn material_header(data: &[u8]) -> Result<(u32, Reader<'_>), Error> {
    let mut header = Reader::tagged(data, b"MATD", "MATD")?;
    let version = header.word()?;
    header.skip(4)?;
    let shader = header.word()?;
    header.skip(4)?;
    if version >= 0x103 {
        header.skip(8)?;
    }
    Ok((shader, header))
}

/// `NoiseMapScale`, if the material has a usable one.
pub(super) fn noise_map_scale(data: &[u8]) -> Result<Option<f32>, Error> {
    let (_, header) = material_header(data)?;
    for parameter in parameters(header.remaining())? {
        let mut parameter = parameter?;
        if (parameter.hash, parameter.kind, parameter.words) == (NOISE_MAP_SCALE, 1, 1) {
            let metres = f32::from_le_bytes(parameter.value.array()?);
            return Ok((metres.is_finite() && metres > 0.).then_some(metres));
        }
    }
    Ok(None)
}

fn read_components(reader: &mut Reader<'_>, components: &mut [f32]) -> Result<(), Error> {
    for component in components {
        let value = f32::from_le_bytes(reader.array()?);
        if value.is_finite() {
            *component = value;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        rcol::{Chunk, FLAT_MIRROR_SHADER},
        types,
    };

    const EMPTY_KEY: Tgi = Tgi {
        type_id: 0,
        group: 0,
        instance: 0,
    };

    fn matd(shader: u32, texture: Tgi, parameter: Option<(u32, u32, &[u32])>) -> Vec<u8> {
        let mut bytes = b"MATD".to_vec();
        for word in [0x100_u32, 0, shader, 0] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(b"MTRL");
        let count = 1 + u32::from(parameter.is_some());
        let texture_offset = 16 + count * 16;
        for word in [0_u32, 0, count, DIFFUSE_MAP, 4, 5, texture_offset] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        if let Some((hash, kind, values)) = parameter {
            for word in [hash, kind, values.len() as u32, texture_offset + 20] {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
        }
        bytes.extend_from_slice(&texture.instance.to_le_bytes());
        bytes.extend_from_slice(&texture.type_id.to_le_bytes());
        bytes.extend_from_slice(&texture.group.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        if let Some((_, _, values)) = parameter {
            for value in values {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        bytes
    }

    #[test]
    fn the_noise_map_scale_is_read_only_when_it_is_usable() {
        let read = |metres: f32| {
            let words = [metres.to_bits()];
            let bytes = matd(1, EMPTY_KEY, Some((NOISE_MAP_SCALE, 1, &words)));
            noise_map_scale(&bytes).unwrap()
        };
        assert_eq!(read(20.), Some(20.));
        assert_eq!(read(0.), None);
        assert_eq!(read(f32::NAN), None);
        assert_eq!(noise_map_scale(&matd(1, EMPTY_KEY, None)).unwrap(), None);
    }

    #[test]
    fn indicator_reads_named_constants_only_from_the_selected_material() {
        let mut bytes = b"MATD".to_vec();
        for word in [0x103_u32, 0, 0xdef1_6564, 0, 0, 0] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(b"MTNF");
        let values: &[(u32, &[f32])] = &[
            (0x3200_3ad4, &[3.]),
            (0xfb66_a8cb, &[0.125]),
            (0x2ce1_1842, &[0., 1., 0.]),
            (0xd854_2d8b, &[0.25]),
            (0xc3c4_72a1, &[2.]),
            (0x637d_aa05, &[1., 0., 0.5]),
        ];
        let mut body = Vec::new();
        let count = values.len() as u32;
        for word in [0, 0, count] {
            bytes.extend(word.to_le_bytes());
        }
        for &(hash, floats) in values {
            for word in [
                hash,
                1,
                floats.len() as u32,
                16 + 16 * count + body.len() as u32,
            ] {
                bytes.extend(word.to_le_bytes());
            }
            body.extend(floats.iter().flat_map(|v| v.to_le_bytes()));
        }
        bytes.extend(body);
        let graph = Rcol {
            version: 1,
            public: 0,
            chunks: vec![],
            external: vec![],
        };
        let parse = |bytes: &[u8]| {
            Material::default()
                .read_material(&graph, bytes)
                .map(|s| s.indicator)
        };
        let p = parse(&bytes).unwrap().unwrap();
        assert_eq!(p.rotation_speed, 3.);
        assert_eq!(p.bounce, 0.25);
        assert_eq!(p.fresnel, 0.125);
        assert_eq!(p.refraction, 2.);
        assert_eq!(p.specular, [0., 1., 0.]);
        assert_eq!(p.diffuse, [1., 0., 0.5]);
        for n in 0..bytes.len() {
            assert!(parse(&bytes[..n]).is_err());
        }
        let end = bytes.len();
        bytes[end - 4..].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(parse(&bytes).is_err());
        bytes[12..16].copy_from_slice(&1_u32.to_le_bytes());
        assert!(parse(&bytes).unwrap().is_none());
    }

    #[test]
    fn only_the_selected_matd_can_supply_a_default_overlay() {
        let mut set = b"MTST".to_vec();
        for word in [0x200_u32, 0, 2, 2, 2, 0, 3, 1] {
            set.extend(word.to_le_bytes());
        }
        let plain = matd(1, EMPTY_KEY, None);
        let dirty = matd(
            1,
            EMPTY_KEY,
            Some((crate::rcol::DIRT_OVERLAY, 4, &[77, 1, types::DDS, 9, 0])),
        );
        let graph = Rcol {
            version: 3,
            public: 3,
            external: vec![],
            chunks: [set.as_slice(), &plain, &dirty]
                .into_iter()
                .enumerate()
                .map(|(index, data)| Chunk {
                    tgi: Tgi {
                        type_id: if index == 0 { types::MTST } else { types::MATD },
                        group: 0,
                        instance: index as u64 + 1,
                    },
                    data,
                })
                .collect(),
        };
        let selected = Material::load(&graph, 1, 3).unwrap();
        assert!(!selected.textures.is_empty());
        assert_eq!(selected.surface.overlay, None);
        let direct = Material::load(&graph, 3, 2).unwrap();
        assert_eq!(
            direct.surface.overlay,
            Some(Tgi {
                type_id: types::DDS,
                group: 9,
                instance: (1 << 32) | 77
            })
        );
    }

    #[test]
    fn default_shader_ignores_material_set_variants_and_vertex_transforms() {
        let key = |type_id, instance| Tgi {
            type_id,
            group: 0,
            instance,
        };
        let textures = [11, 12, 13].map(|id| key(types::DDS, id));
        let mirror = matd(FLAT_MIRROR_SHADER, textures[0], None);
        let opaque = matd(
            2,
            textures[1],
            Some((BLOOM_FACTOR, 1, &[0.5_f32.to_bits()])),
        );
        let transform = matd(
            FULL_BRIGHT_SHADER,
            textures[2],
            Some((ALPHA_MASK_THRESHOLD, 1, &[1.0_f32.to_bits()])),
        );
        let mut set = b"MTST".to_vec();
        for word in [0_u32, 0, 3, 2, 3, 0, 2, 0] {
            set.extend_from_slice(&word.to_le_bytes());
        }
        let keys = [
            key(types::MTST, 1),
            key(types::MATD, 2),
            key(types::MATD, 3),
            key(types::MATD, 4),
        ];
        let graph = Rcol {
            version: 3,
            public: 4,
            external: Vec::new(),
            chunks: keys
                .into_iter()
                .zip([set.as_slice(), &mirror, &opaque, &transform])
                .map(|(tgi, data)| Chunk { tgi, data })
                .collect(),
        };

        let direct = Material::load(&graph, 2, 4).unwrap();
        assert_eq!(direct.surface.shader, Some(FLAT_MIRROR_SHADER));
        assert_eq!(direct.surface.bloom_factor, None);
        let variants = Material::load(&graph, 1, 4).unwrap();
        assert_eq!(variants.surface.shader, Some(2));
        assert_eq!(variants.surface.bloom_factor, None);
        assert_eq!(variants.surface.alpha_threshold, None);
        assert_eq!(variants.materials, [keys[0], keys[2], keys[1], keys[3]]);
        assert_eq!(
            variants.textures,
            [textures[1], textures[0], textures[2]].map(|texture| TextureBinding {
                parameter: DIFFUSE_MAP,
                texture
            })
        );
        let missing = Material::load(&graph, 0, 4).unwrap();
        assert_eq!(missing.surface.shader, None);
        assert_eq!(missing.surface.bloom_factor, None);
    }

    #[test]
    fn retains_the_default_full_bright_factor_with_variants_and_transforms() {
        let mut set = b"MTST".to_vec();
        for word in [0_u32, 0, 2, 2, 2, 0, 3, 0] {
            set.extend_from_slice(&word.to_le_bytes());
        }
        let textures = [1, 2, 3].map(|instance| Tgi {
            type_id: types::DDS,
            group: 0,
            instance,
        });
        let materials = [
            (0.75_f32, textures[0]),
            (0.25, textures[1]),
            (2.0, textures[2]),
        ]
        .map(|(factor, texture)| {
            matd(
                FULL_BRIGHT_SHADER,
                texture,
                Some((BLOOM_FACTOR, 1, &[factor.to_bits()])),
            )
        });
        let graph = Rcol {
            version: 3,
            public: 4,
            external: Vec::new(),
            chunks: std::iter::once(set.as_slice())
                .chain(materials.iter().map(Vec::as_slice))
                .map(|data| Chunk {
                    tgi: EMPTY_KEY,
                    data,
                })
                .collect(),
        };
        let material = Material::load(&graph, 1, 4).unwrap();
        assert_eq!(material.surface.shader, Some(FULL_BRIGHT_SHADER));
        assert_eq!(material.surface.bloom_factor, Some(0.75));
        assert_eq!(material.surface.diffuse, Some(textures[0]));
        assert_eq!(
            material.textures,
            textures.map(|texture| TextureBinding {
                parameter: DIFFUSE_MAP,
                texture,
            }),
        );
        let direct = Material::load(&graph, 4, 0).unwrap();
        assert_eq!(direct.surface.bloom_factor, Some(2.0));
        assert_eq!(direct.surface.diffuse, Some(textures[2]));
    }

    #[test]
    fn a_phong_material_without_a_map_has_its_diffuse_color() {
        let graph = Rcol {
            version: 3,
            public: 0,
            external: Vec::new(),
            chunks: Vec::new(),
        };
        let map = Tgi {
            type_id: types::DDS,
            group: 0,
            instance: 1,
        };
        for (shader, map, color, read) in [
            (PHONG_SHADER, EMPTY_KEY, [0., 0.96, 1.], true),
            (PHONG_SHADER, EMPTY_KEY, [0.; 3], true),
            (PHONG_SHADER, EMPTY_KEY, [0., f32::NAN, 0.], false),
            (PHONG_SHADER, map, [0., 0.96, 1.], false),
            (PHONG_SHADER, map, [0.; 3], false),
            (FULL_BRIGHT_SHADER, EMPTY_KEY, [0.; 3], false),
        ] {
            let words = [color[0], color[1], color[2], 1.].map(f32::to_bits);
            let bytes = matd(shader, map, Some((DIFFUSE, 1, &words)));
            let surface = Material::default().read_material(&graph, &bytes).unwrap();
            let expected = read.then_some(color);
            assert_eq!(surface.plain_color, expected, "{shader:08X} {color:?}");
        }
    }

    #[test]
    fn ignores_malformed_or_invalid_full_bright_factors() {
        let graph = Rcol {
            version: 3,
            public: 0,
            external: Vec::new(),
            chunks: Vec::new(),
        };
        for (kind, words) in [
            (2, &[1.0_f32.to_bits()][..]),
            (1, &[1.0_f32.to_bits(), 0]),
            (1, &[]),
            (1, &[f32::NAN.to_bits()]),
            (1, &[f32::INFINITY.to_bits()]),
            (1, &[(-1.0_f32).to_bits()]),
        ] {
            let bytes = matd(
                FULL_BRIGHT_SHADER,
                EMPTY_KEY,
                Some((BLOOM_FACTOR, kind, words)),
            );
            let surface = Material::default().read_material(&graph, &bytes).unwrap();
            assert_eq!(surface.shader, Some(FULL_BRIGHT_SHADER));
            assert_eq!(surface.bloom_factor, None, "kind={kind}, words={words:?}");
        }
    }

    #[test]
    fn retains_explicit_full_bright_vertex_color_scale_only_when_valid() {
        let graph = Rcol {
            version: 3,
            public: 0,
            external: Vec::new(),
            chunks: Vec::new(),
        };
        let words = [0.0_f32, 0.25, 2.0].map(f32::to_bits);
        for (shader, kind, scale, expected) in [
            (FULL_BRIGHT_SHADER, 1, &words[..], Some([0.0, 0.25, 2.0])),
            (FULL_BRIGHT_SHADER, 1, &words[..2], None),
            (FULL_BRIGHT_SHADER, 2, &words[..], None),
            (FULL_BRIGHT_SHADER, 1, &[0, f32::NAN.to_bits(), 0], None),
            (FLAT_MIRROR_SHADER, 1, &words[..], None),
        ] {
            let bytes = matd(shader, EMPTY_KEY, Some((VERTEX_COLOR_SCALE, kind, scale)));
            let surface = Material::default().read_material(&graph, &bytes).unwrap();
            assert_eq!(surface.vertex_color_scale, expected);
        }
    }

    #[test]
    fn reads_authored_full_bright_alpha_threshold_without_clamping() {
        let graph = Rcol {
            version: 3,
            public: 0,
            external: Vec::new(),
            chunks: Vec::new(),
        };
        let zero = [0];
        let unclamped = [1.25_f32.to_bits()];
        for (shader, kind, words, expected) in [
            (FULL_BRIGHT_SHADER, 1, &zero[..], Some(0.0)),
            (FULL_BRIGHT_SHADER, 1, &unclamped[..], Some(1.25)),
            (FULL_BRIGHT_SHADER, 1, &[0, 0], None),
            (FULL_BRIGHT_SHADER, 2, &zero[..], None),
            (FULL_BRIGHT_SHADER, 1, &[f32::NAN.to_bits()], None),
            (FULL_BRIGHT_SHADER, 1, &[f32::INFINITY.to_bits()], None),
            (FLAT_MIRROR_SHADER, 1, &zero[..], None),
        ] {
            let bytes = matd(shader, EMPTY_KEY, Some((ALPHA_MASK_THRESHOLD, kind, words)));
            let surface = Material::default().read_material(&graph, &bytes).unwrap();
            assert_eq!(surface.alpha_threshold, expected);
        }
    }
}
