//! Loads authored visual effects and their image resources through the VFS.
//!
//! TS3W 1.67.2 never refuses a particle emitter whose draw resource is
//! missing. A sprite whose image is not in the resource index draws the
//! default particle image `birch_leaf` instead; a model emitter always names
//! its geometry by key and simply draws nothing when that model does not
//! exist. Sprites whose draw mode is a Swarm material take the material's
//! diffuse map, and those of the refractive shader also its normal map and
//! numbers. `docs/formats/swarm.md` describes the rules in prose.

use std::{
    collections::{btree_map::Entry, BTreeMap},
    sync::{Arc, OnceLock},
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{swarm, texture, types};
use oh_vfs::Vfs;

/// The image every sprite falls back to when its own image cannot be found:
/// the 64-bit FNV-1 hash of `birch_leaf`.
pub const DEFAULT_PARTICLE_IMAGE: u64 = 0x2907_77A5_194E_C6FC;
/// Emitter flag 21: each particle draws a model instead of a sprite.
pub const MODEL_PARTICLES: u32 = 1 << 21;
/// Draw mode (low six bits) whose primary reference names a Swarm material.
pub const MATERIAL_MODE: u8 = 0x10;
/// The 32-bit FNV-1 hash of `diffusemap`.
const DIFFUSE_MAP: u32 = 0x6cc0_fd85;
/// The 32-bit FNV-1 hashes of the shader `FluidEffect` and its parameters.
const FLUID_EFFECT: u32 = 0x8fab_3764;
const NORMAL_MAP: u32 = 0x6e56_548a;
const ALPHA_CUTOFF: u32 = 0x5560_10dc;
const CLIP_ALPHA_OPACITY: u32 = 0x6a20_3374;
const SPECULAR_SCALE: u32 = 0xf2fc_ad8c;
const REFRACTION_DISTORTION_SCALE: u32 = 0xc3c4_72a1;
const EDGE_DARKENING: u32 = 0x8c27_d8c9;
const MULTIPLY_VALUE: u32 = 0xf43d_2bdc;
const ADDITIVE_VALUE: u32 = 0x3965_ece0;

/// A named Swarm effect and the original images it uses.
pub struct LoadedParticleEffect {
    pub effect: Arc<swarm::ParticleEffect>,
    /// Images indexed by their authored Swarm reference instance.
    pub textures: BTreeMap<u64, ParticleTexture>,
}

/// One decoded image for an authored particle emitter.
pub struct ParticleTexture {
    /// The image actually drawn: the authored one, a material's diffuse map
    /// or the default image.
    pub key: Tgi,
    pub dimensions: [u32; 2],
    pub rgba8: Vec<u8>,
    /// The rest of a refractive material whose diffuse map this image is.
    pub fluid: Option<Box<FluidMaterial>>,
}

/// A Swarm material of the shader `FluidEffect`, which bends the scene behind
/// the sprite.
pub struct FluidMaterial {
    pub normal: ParticleTexture,
    pub numbers: FluidNumbers,
}

/// The numbers of a `FluidEffect` material.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FluidNumbers {
    pub alpha_cutoff: f32,
    pub clip_alpha_opacity: f32,
    pub specular_scale: f32,
    pub refraction_distortion_scale: f32,
    pub edge_darkening: f32,
    pub multiply_value: f32,
    pub additive_value: f32,
}

impl FluidNumbers {
    /// A number the material lacks has the default of the shader. The last
    /// two and the distortion have none there: zero leaves them out.
    fn read(material: &swarm::Material) -> Self {
        let number = |name, default| {
            material
                .properties
                .iter()
                .find_map(|(key, value)| match value {
                    swarm::MaterialValue::Float(value)
                        if *key as u32 == name && value.is_finite() =>
                    {
                        Some(*value)
                    }
                    _ => None,
                })
                .unwrap_or(default)
        };
        Self {
            alpha_cutoff: number(ALPHA_CUTOFF, 0.2),
            clip_alpha_opacity: number(CLIP_ALPHA_OPACITY, 0.5),
            specular_scale: number(SPECULAR_SCALE, 1.),
            multiply_value: number(MULTIPLY_VALUE, 1.),
            refraction_distortion_scale: number(REFRACTION_DISTORTION_SCALE, 0.),
            edge_darkening: number(EDGE_DARKENING, 0.),
            additive_value: number(ADDITIVE_VALUE, 0.),
        }
    }
}

/// The key a model particle draws: the authored instance as a model in group 1.
pub fn particle_model(primary: u64) -> Tgi {
    Tgi {
        type_id: types::MODL,
        group: 1,
        instance: primary,
    }
}

/// Resolves a named effect from the mounted Swarm library.
pub fn load_particle_effect(vfs: &Vfs, name: &str) -> Result<Option<LoadedParticleEffect>> {
    let resource = vfs
        .get(&swarm::RESOURCE_KEY)
        .context("missing Swarm binary")?;
    let bytes = vfs.read(&resource)?;
    let Some(effect) = swarm::particle_effect(&bytes, name)? else {
        return Ok(None);
    };
    let mut textures = BTreeMap::new();
    let particles = effect
        .emitters
        .iter()
        .map(|e| (&e.draw, e.flags & MODEL_PARTICLES != 0));
    let ribbons = effect.ribbons.iter().map(|r| (&r.draw, false));
    let beams = effect.beams.iter().map(|r| (&r.draw, false));
    for (draw, model) in particles.chain(ribbons).chain(beams) {
        ensure!(draw.format == 0, "unsupported Swarm draw resource format");
        let primary = draw.primary;
        if model || textures.contains_key(&primary) {
            continue;
        }
        let texture = if draw.mode & 0x3f == MATERIAL_MODE {
            let material = find_material(&bytes, primary)?;
            let map = |name| material.and_then(|m| image_of(m, name));
            let mut texture = load_particle_image(vfs, map(DIFFUSE_MAP), 0)?;
            texture.fluid = material
                .filter(|m| m.header as u32 == FLUID_EFFECT)
                .and_then(|m| {
                    // A sprite without its normal map is not worth the visual.
                    let normal = load_particle_image(vfs, map(NORMAL_MAP), 0).ok()?;
                    Some(Box::new(FluidMaterial {
                        normal,
                        numbers: FluidNumbers::read(m),
                    }))
                });
            texture
        } else {
            load_particle_image(vfs, Some(primary), 0)?
        };
        textures.insert(primary, texture);
    }
    for decal in &effect.decals {
        if let Entry::Vacant(entry) = textures.entry(decal.texture) {
            entry.insert(load_particle_image(vfs, Some(decal.texture), 0)?);
        }
    }
    Ok(Some(LoadedParticleEffect {
        effect: Arc::new(effect),
        textures,
    }))
}

/// Decodes an image, or the default image when it is not indexed.
pub fn load_particle_image(
    vfs: &Vfs,
    instance: Option<u64>,
    group: u32,
) -> Result<ParticleTexture> {
    let dds = |instance, group| Tgi {
        type_id: types::DDS,
        group,
        instance,
    };
    let found = instance.and_then(|i| vfs.find(&dds(i, group)).map(|r| (dds(i, group), r)));
    let (key, resource) = match found {
        Some(found) => found,
        None => {
            let key = dds(DEFAULT_PARTICLE_IMAGE, 0);
            let resource = vfs
                .get(&key)
                .with_context(|| format!("missing default particle image {key}"))?;
            (key, resource)
        }
    };
    let bytes = vfs.read(&resource)?;
    let image = texture::parse(&bytes).with_context(|| format!("decode Swarm image {key}"))?;
    ensure!(image.face_count() == 1, "unsupported Swarm cube map {key}");
    let (width, height) = image.mips()[0].dimensions();
    Ok(ParticleTexture {
        key,
        dimensions: [width, height],
        rgba8: image.to_rgba8(0)?,
        fluid: None,
    })
}

/// The Swarm material a sprite names, if the library has it.
/// Materials are compared by the low 32 bits the draw descriptor keeps.
fn find_material(library: &[u8], id: u64) -> Result<Option<&'static swarm::Material>> {
    static MATERIALS: OnceLock<Vec<swarm::Material>> = OnceLock::new();
    let materials = match MATERIALS.get() {
        Some(materials) => materials,
        None => {
            let parsed = swarm::materials(library).context("read Swarm materials")?;
            MATERIALS.get_or_init(|| parsed)
        }
    };
    Ok(materials.iter().find(|m| m.id as u32 == id as u32))
}

fn image_of(material: &swarm::Material, name: u32) -> Option<u64> {
    material
        .properties
        .iter()
        .find_map(|(key, value)| match value {
            swarm::MaterialValue::Resource(instance) if *key as u32 == name => Some(*instance),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fluid_material_keeps_its_numbers_and_the_defaults_of_the_shader() {
        let float = |key: u32, value| (u64::from(key), swarm::MaterialValue::Float(value));
        let material = swarm::Material {
            id: 1,
            header: u64::from(FLUID_EFFECT),
            properties: vec![
                float(ALPHA_CUTOFF, 0.05),
                float(REFRACTION_DISTORTION_SCALE, 15.),
                float(EDGE_DARKENING, -0.5),
                (u64::from(NORMAL_MAP), swarm::MaterialValue::Resource(7)),
            ],
        };
        assert_eq!(image_of(&material, NORMAL_MAP), Some(7));
        assert_eq!(image_of(&material, DIFFUSE_MAP), None);
        assert_eq!(
            FluidNumbers::read(&material),
            FluidNumbers {
                alpha_cutoff: 0.05,
                clip_alpha_opacity: 0.5,
                specular_scale: 1.,
                refraction_distortion_scale: 15.,
                edge_darkening: -0.5,
                multiply_value: 1.,
                additive_value: 0.,
            }
        );
    }
}
