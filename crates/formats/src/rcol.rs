use oh_dbpf::Tgi;
use thiserror::Error;

/// Index buffer chunks.
pub mod ibuf;
/// Mesh group chunks.
pub mod mlod;
/// Model LOD directory chunks.
pub mod modl;
/// Vertex buffer chunks.
pub mod vbuf;
/// Vertex layout chunks.
pub mod vrtf;

pub(crate) mod material;
mod mesh;
mod particle_anim;
mod particle_jet;
pub(crate) mod reader;
mod skin;

pub use material::{IndicatorMaterial, MaterialVariant};
pub use mesh::{
    Blend, DiffuseUse, DiffuseUses, Emission, FullBrightMaterial, GeometryState, Glow, LitRoom,
    LitRoomPart, Mesh, MeshPart, Shine, TextureBinding,
};
pub use particle_anim::{AnimMaterial, AnimVertex, ParticleAnimation, PARTICLE_ANIM_SHADER};
pub use particle_jet::{
    JetMaterial, JetVertex, ParticleJet, PARTICLE_JET_SHADER, PRECIPITATION_SHADER,
};
pub use skin::{MeshSkin, SkinJoint};

use reader::Reader;

/// MATD shader parameter for the map that colors a roof by the place on the lot.
pub const NOISE_MAP: u32 = 0xE19F_D579;
/// MATD shader parameter for a diffuse color map.
pub const DIFFUSE_MAP: u32 = 0x6CC0_FD85;

/// MATD color and specular overlay textures on object materials.
pub const DIRT_OVERLAY: u32 = 0x4837_2E62;
pub const OVERLAY_SPEC: u32 = 0x31FD_8F0A;

/// MATD material and texture parameter of the projected contact shadow.
pub const DROP_SHADOW_SHADER: u32 = 0xC09C_7582;
/// The surface of a rug, which lies in the plane of the floor.
pub const RUG_SHADER: u32 = 0x2A72_B9A1;
/// Shaders of models whose outdoor variants read no `LightDirections`: fences,
/// stairs, rabbit holes, windows of buildings and others.
pub const SHADERS_WITHOUT_LAMPS: [u32; 14] = [
    0x0CB8_2EB8,
    0x3F40_7D4E,
    0x413D_7051,
    0x4CE2_F497,
    0x5E0A_C22E,
    0x6710_7FE8,
    0x679A_AC4C,
    0x7B03_6C01,
    0x7BD0_5F63,
    0x8A60_B969,
    0x8D34_6BBC,
    0xAEDE_7105,
    0xCD67_7552,
    0xD715_C155,
];
pub const DROP_SHADOW_ATLAS: u32 = 0x22AD_8507;

/// MATD shader hash for the FlatMirror material.
pub const FLAT_MIRROR_SHADER: u32 = 0xA68D_9E29;

/// MATD shader hash for the FullBright material.
pub const FULL_BRIGHT_SHADER: u32 = 0x14FA_335E;

/// CASRoom, the technique of a room whose light is baked into a second map.
pub const CAS_ROOM_SHADER: u32 = 0x94B9_A835;

/// GlassForObjects, which blends its unlit Diffuse colour over the scene.
pub const GLASS_FOR_OBJECTS_SHADER: u32 = 0x492E_CA7C;

/// GlassForRabbitHoles, the panes of a building. It adds only the reflection
/// of the sky and the sun, and reads neither a map nor the Diffuse factor.
pub const GLASS_FOR_RABBIT_HOLES_SHADER: u32 = 0x265F_FAA1;

/// Additive, a glow that adds its colour to the scene.
pub const ADDITIVE_SHADER: u32 = 0x5AF1_6731;

/// The Phong technique that blends by the alpha of its diffuse map.
pub const PHONG_ALPHA_SHADER: u32 = 0xFC5F_C212;

/// Failure to parse a scenegraph or resolve a mesh.
#[derive(Debug, Error)]
pub enum Error {
    /// The container version is not supported.
    #[error("unsupported RCOL version {0:#010x}")]
    Version(u32),
    /// A section extends past the available input.
    #[error("RCOL data is truncated in {0}")]
    Truncated(&'static str),
    /// A field is inconsistent with the format.
    #[error("invalid {0}")]
    Invalid(&'static str),
    /// The referenced chunk or resource is missing.
    #[error("cannot resolve {0}")]
    Reference(&'static str),
    /// A vertex declaration cannot be decoded.
    #[error("unsupported vertex format {0:#x}")]
    VertexFormat(u32),
    /// The mesh primitive cannot be converted to triangles.
    #[error("unsupported mesh primitive {0}")]
    Primitive(u8),
    /// The requested mesh data could not be allocated.
    #[error("cannot allocate mesh data")]
    Allocation(#[from] std::collections::TryReserveError),
}

/// One internal block with its original data, including unknown block types.
#[derive(Debug)]
pub struct Chunk<'a> {
    /// The internal key in the scenegraph directory.
    pub tgi: Tgi,
    /// The unmodified bytes of the block.
    pub data: &'a [u8],
}

impl Chunk<'_> {
    /// Returns whether the first bytes carry the given block tag.
    pub fn has_tag(&self, tag: &[u8; 4]) -> bool {
        self.data.starts_with(tag)
    }
}

/// Resolved internal or external target of a block reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// An ordinal into the container's internal blocks.
    Chunk(usize),
    /// An external package key.
    External(Tgi),
}

/// A borrowed RCOL container with a parsed block directory.
#[derive(Debug)]
pub struct Rcol<'a> {
    /// Container version.
    pub version: u32,
    /// Internal blocks in directory order.
    pub chunks: Vec<Chunk<'a>>,
    /// External package keys in directory order.
    pub external: Vec<Tgi>,
    public: usize,
}

/// Parses the versioned RCOL directory and borrows its internal blocks.
pub fn parse(input: &[u8]) -> Result<Rcol<'_>, Error> {
    let header = "RCOL header";
    let mut reader = Reader::new(input, header);
    let version = reader.word()?;
    if !matches!(version, 1 | 3 | 4) {
        return Err(Error::Version(version));
    }
    let public = reader.count()?;
    reader.skip(4)?;
    let external = reader.count()?;
    let internal = reader.count()?;
    if public > internal {
        return Err(Error::Invalid("RCOL public chunk count"));
    }
    let key_bytes = internal
        .checked_add(external)
        .and_then(|count| count.checked_mul(16))
        .ok_or(Error::Truncated(header))?;
    let positions = internal.checked_mul(8).ok_or(Error::Truncated(header))?;
    let mut keys = Reader::new(reader.take(key_bytes)?, "RCOL keys");
    let ranges = reader.take(positions)?;
    let directory_end = input.len() - reader.remaining().len();
    let mut offsets = Reader::new(ranges, "RCOL chunk ranges");
    let mut chunks = Vec::with_capacity(internal);
    for _ in 0..internal {
        let tgi = keys.itg()?;
        let offset = offsets.count()?;
        let length = offsets.count()?;
        if length != 0 && offset < directory_end {
            return Err(Error::Invalid("RCOL chunk offset"));
        }
        let data = input
            .get(offset..)
            .and_then(|tail| tail.get(..length))
            .ok_or(Error::Truncated("RCOL chunk"))?;
        chunks.push(Chunk { tgi, data });
    }
    let external = (0..external)
        .map(|_| keys.itg())
        .collect::<Result<_, _>>()?;
    Ok(Rcol {
        version,
        chunks,
        external,
        public,
    })
}

impl Rcol<'_> {
    /// Metres over which the noise map of a standalone material repeats.
    pub fn noise_map_scale(&self) -> Result<Option<f32>, Error> {
        let chunk = (self.chunks.iter())
            .find(|chunk| chunk.has_tag(b"MATD"))
            .ok_or(Error::Invalid("MATD chunk"))?;
        material::noise_map_scale(chunk.data)
    }

    /// Reads texture bindings from a standalone material container.
    pub fn material_textures(&self) -> Result<Vec<mesh::TextureBinding>, Error> {
        let mut material = material::Material::default();
        let data = self
            .chunks
            .iter()
            .find(|chunk| chunk.has_tag(b"MATD"))
            .ok_or(Error::Invalid("MATD chunk"))?
            .data;
        let _ = material.read_material(self, data)?;
        Ok(material.textures)
    }

    /// Resolves a one-based public, private or external reference.
    pub fn resolve(&self, reference: u32) -> Option<Target> {
        let slot = ((reference & 0x0fff_ffff) as usize).checked_sub(1)?;
        match reference >> 28 {
            0 if slot < self.public => Some(Target::Chunk(slot)),
            1 => {
                let slot = self.public.checked_add(slot)?;
                self.chunks.get(slot).map(|_| Target::Chunk(slot))
            }
            2 | 3 => self.external.get(slot).copied().map(Target::External),
            _ => None,
        }
    }

    fn key(&self, reference: u32) -> Option<Tgi> {
        match self.resolve(reference)? {
            Target::Chunk(index) => self.chunks.get(index).map(|chunk| chunk.tgi),
            Target::External(tgi) => Some(tgi),
        }
    }

    fn chunk(
        &self,
        reference: u32,
        tag: &[u8; 4],
        field: &'static str,
    ) -> Result<&Chunk<'_>, Error> {
        let Some(Target::Chunk(index)) = self.resolve(reference) else {
            return Err(Error::Reference(field));
        };
        self.chunks
            .get(index)
            .filter(|chunk| chunk.has_tag(tag))
            .ok_or(Error::Reference(field))
    }

    /// Describes the LOD links of the first MODL block without loading external resources.
    pub fn lods(&self) -> Result<Vec<modl::Lod>, Error> {
        let chunk = self
            .chunks
            .iter()
            .find(|chunk| chunk.has_tag(b"MODL"))
            .ok_or(Error::Reference("MODL block"))?;
        modl::parse(chunk.data)?
            .into_iter()
            .map(|raw| {
                let target = self
                    .key(raw.reference)
                    .ok_or(Error::Reference("MODL LOD"))?;
                Ok(modl::Lod {
                    id: raw.id,
                    flags: raw.flags,
                    distances: [raw.min_z, raw.max_z],
                    target,
                    reference: raw.reference,
                })
            })
            .collect()
    }

    /// How the model of the first MODL block fades in front of the camera.
    pub fn camera_fade(&self) -> Result<Option<modl::CameraFade>, Error> {
        let modl = self.chunks.iter().find(|chunk| chunk.has_tag(b"MODL"));
        modl.map(|chunk| modl::camera_fade(chunk.data)).transpose()
    }

    /// Decodes the first internal MLOD block into a triangle mesh.
    pub fn decode_mesh(&self) -> Result<Mesh, Error> {
        let chunk = self
            .chunks
            .iter()
            .find(|chunk| chunk.has_tag(b"MLOD"))
            .ok_or(Error::Reference("MLOD block"))?;
        mesh::decode(self, chunk.data)
    }

    /// Decodes a MODL LOD, asking the caller for external MLOD bytes if needed.
    pub fn decode_lod<B: AsRef<[u8]>>(
        &self,
        lod: &modl::Lod,
        mut load_external: impl FnMut(Tgi) -> Option<B>,
    ) -> Result<Mesh, Error> {
        if self.key(lod.reference) != Some(lod.target) {
            return Err(Error::Reference("MODL LOD"));
        }
        let mut mesh = match self.resolve(lod.reference) {
            Some(Target::Chunk(_)) => {
                mesh::decode(self, self.chunk(lod.reference, b"MLOD", "MLOD block")?.data)?
            }
            Some(Target::External(tgi)) => {
                let bytes = load_external(tgi).ok_or(Error::Reference("external MLOD"))?;
                parse(bytes.as_ref())?.decode_mesh()?
            }
            None => return Err(Error::Reference("MODL LOD")),
        };
        mesh.lods.push(*lod);
        Ok(mesh)
    }
}
