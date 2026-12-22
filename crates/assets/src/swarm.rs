//! Loads authored visual effects and their image resources through the VFS.
//!
//! TS3W 1.67.2 never refuses a particle emitter whose draw resource is
//! missing. A sprite whose image is not in the resource index draws the
//! default particle image `birch_leaf` instead; a model emitter always names
//! its geometry by key and simply draws nothing when that model does not
//! exist. Sprites whose draw mode is a Swarm material take the material's
//! diffuse map. `docs/formats/swarm.md` describes the rules in prose.

use std::{
    collections::BTreeMap,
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
        let image = if draw.mode & 0x3f == MATERIAL_MODE {
            material_diffuse(&bytes, primary)?
        } else {
            Some(primary)
        };
        textures.insert(primary, load_particle_image(vfs, image, 0)?);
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
    })
}

/// The diffuse map of the Swarm material a sprite names, if it has one.
/// Materials are compared by the low 32 bits the draw descriptor keeps.
fn material_diffuse(library: &[u8], id: u64) -> Result<Option<u64>> {
    static MATERIALS: OnceLock<Vec<swarm::Material>> = OnceLock::new();
    let materials = match MATERIALS.get() {
        Some(materials) => materials,
        None => {
            let parsed = swarm::materials(library).context("read Swarm materials")?;
            MATERIALS.get_or_init(|| parsed)
        }
    };
    let Some(material) = materials.iter().find(|m| m.id as u32 == id as u32) else {
        return Ok(None);
    };
    Ok(material
        .properties
        .iter()
        .find_map(|(key, value)| match value {
            swarm::MaterialValue::Resource(instance) if *key as u32 == DIFFUSE_MAP => {
                Some(*instance)
            }
            _ => None,
        }))
}
