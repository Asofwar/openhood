//! Loads authored visual effects and their image resources through the VFS.

use std::{collections::BTreeMap, sync::Arc};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{swarm, texture, types};
use oh_vfs::Vfs;

/// A named Swarm effect and the original images it uses.
pub struct LoadedParticleEffect {
    pub effect: Arc<swarm::ParticleEffect>,
    /// Images indexed by their authored Swarm reference instance.
    pub textures: BTreeMap<u64, ParticleTexture>,
}

/// One decoded image for an authored particle emitter.
pub struct ParticleTexture {
    pub key: Tgi,
    pub dimensions: [u32; 2],
    pub rgba8: Vec<u8>,
}

/// Resolves an ordinary image-backed particle effect from the mounted Swarm library.
pub fn load_particle_effect(vfs: &Vfs, name: &str) -> Result<Option<LoadedParticleEffect>> {
    let resource = vfs
        .get(&swarm::RESOURCE_KEY)
        .context("missing Swarm binary")?;
    let bytes = vfs.read(&resource)?;
    let Some(effect) = swarm::particle_effect(&bytes, name)? else {
        return Ok(None);
    };
    let mut textures = BTreeMap::new();
    for emitter in &effect.emitters {
        ensure!(
            emitter.draw.format == 0,
            "unsupported Swarm draw resource format"
        );
        ensure!(
            emitter.draw.primary != 0 && emitter.draw.primary != u64::MAX,
            "missing primary Swarm image reference"
        );
        for instance in [emitter.draw.primary, emitter.draw.secondary] {
            if instance == 0 || instance == u64::MAX {
                continue;
            }
            if let std::collections::btree_map::Entry::Vacant(entry) = textures.entry(instance) {
                let key = Tgi {
                    type_id: types::DDS,
                    group: 0,
                    instance,
                };
                let resource = vfs
                    .get(&key)
                    .with_context(|| format!("missing Swarm image {key}"))?;
                let bytes = vfs.read(&resource)?;
                let image =
                    texture::parse(&bytes).with_context(|| format!("decode Swarm image {key}"))?;
                ensure!(image.face_count() == 1, "unsupported Swarm cube map {key}");
                let (width, height) = image.mips()[0].dimensions();
                entry.insert(ParticleTexture {
                    key,
                    dimensions: [width, height],
                    rgba8: image.to_rgba8(0)?,
                });
            }
        }
    }
    Ok(Some(LoadedParticleEffect {
        effect: Arc::new(effect),
        textures,
    }))
}
