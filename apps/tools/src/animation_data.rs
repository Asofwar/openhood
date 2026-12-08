use anyhow::{ensure, Context, Result};
use oh_anim::{Clip, Skeleton};
use oh_assets::{
    animation,
    character::{CharacterSpec, PartSelection},
    character_assembly::{CharacterMesh, CharacterScene},
};
use oh_dbpf::Tgi;
use oh_formats::{
    clip,
    rcol::{Mesh, MeshPart},
    rig, sim_presets, types,
};
use oh_render::preview::{prepare_mesh, Influence, PreparedMesh};
use oh_vfs::Vfs;

const ADULT_RIG: Tgi = Tgi {
    type_id: types::RIG,
    group: 0,
    instance: 0xd057_fcc5_34c1_bcbb,
};
const ADULT_OUTFIT: Tgi = Tgi {
    type_id: types::SIMO,
    group: 0,
    instance: 0x0578_e881_f11e_6901,
};

/// Reads the installed base adult rig using its resource key.
pub fn adult_skeleton(vfs: &Vfs) -> Result<Skeleton> {
    load_skeleton(vfs, ADULT_RIG)
}

/// Reads a mounted rig and converts its rest transforms into an animation skeleton.
pub fn load_skeleton(vfs: &Vfs, key: Tgi) -> Result<Skeleton> {
    let read = || -> Result<Skeleton> {
        let entry = vfs.get(&key).context("missing RIG")?;
        let bytes = vfs.read(&entry)?;
        Skeleton::from_rig(&rig::parse(&bytes)?)
    };
    read().with_context(|| format!("load skeleton {key}"))
}

/// Builds a part selection from the base adult outfit's installed SIMO slots.
pub fn adult_outfit(vfs: &Vfs) -> Result<CharacterSpec> {
    let bytes = vfs.read(&vfs.get(&ADULT_OUTFIT).context("base adult SIMO missing")?)?;
    let outfit = sim_presets::parse_simo(&bytes)?;
    let parts = outfit
        .parts
        .into_iter()
        .filter_map(|slot| {
            slot.key.map(|key| PartSelection {
                key,
                material_variant: None,
            })
        })
        .collect();
    CharacterSpec::new(parts, Default::default())
}

/// Resolves the exact embedded CLIP name and binds its matching channels.
pub fn load_clip(vfs: &Vfs, skeleton: &Skeleton, name: &str) -> Result<(Tgi, Clip)> {
    let entry =
        animation::find_clip(vfs, name).with_context(|| format!("CLIP {name:?} not found"))?;
    let bytes = vfs.read(&entry)?;
    let clip = Clip::from_resource(clip::parse(&bytes)?, skeleton)?;
    Ok((entry.tgi(), clip))
}

/// Concatenates the assembled meshes and maps each weighted index through its
/// GEOM palette to a joint slot used by the preview compute shader.
pub fn prepare_skin(
    scene: &CharacterScene,
    skeleton: &Skeleton,
) -> Result<(PreparedMesh, Vec<Influence>)> {
    ensure!(scene.usable, "incomplete adult outfit: {:?}", scene.issues);
    let mut mesh = Mesh::default();
    let mut weights = Vec::new();
    for part in scene.parts.iter().flat_map(|part| part.meshes()) {
        let base = u32::try_from(mesh.positions.len())?;
        mesh.positions.extend_from_slice(&part.positions);
        match &part.normals {
            Some(normals) => mesh.normals.extend_from_slice(normals),
            None => mesh.normals.resize(mesh.positions.len(), [0.; 3]),
        }
        match part.uv_channels.first() {
            Some(uv) => mesh.uvs.extend_from_slice(uv),
            None => mesh.uvs.resize(mesh.positions.len(), [0.; 2]),
        }
        let start = mesh.indices.len();
        for index in &part.indices {
            mesh.indices.push(
                base.checked_add(*index)
                    .context("character index overflow")?,
            );
        }
        mesh.parts.push(MeshPart {
            name: 0,
            indices: start..mesh.indices.len(),
            flags: 0,
            materials: vec![],
            textures: vec![],
        });
        append_influences(&mut weights, part, skeleton)?;
    }
    Ok((prepare_mesh(&mesh)?, weights))
}

/// Appends one mesh's skinning influences in its vertex order.
pub fn append_influences(
    weights: &mut Vec<Influence>,
    part: &CharacterMesh,
    skeleton: &Skeleton,
) -> Result<()> {
    let count = part.positions.len();
    let joint_count = skeleton.joints().len();
    match (&part.bone_indices, &part.bone_weights) {
        (Some(indices), Some(values)) => {
            ensure!(
                indices.len() == count && values.len() == count,
                "invalid skin vertex count"
            );
            let palette = part
                .bone_hashes
                .iter()
                .map(|&hash| {
                    let slot = skeleton.slot(hash).with_context(|| {
                        format!("GEOM {} references missing bone {hash:08X}", part.key)
                    })?;
                    Ok(u32::try_from(slot)?)
                })
                .collect::<Result<Vec<_>>>()?;
            for (&indices, &values) in indices.iter().zip(values) {
                let mut slots = [0; 4];
                for i in 0..4 {
                    if values[i] != 0. {
                        slots[i] = *palette
                            .get(usize::from(indices[i]))
                            .context("invalid palette index")?;
                    }
                }
                weights.push(Influence::new(slots, values, joint_count)?);
            }
        }
        (None, None) => weights.resize(
            weights.len() + count,
            Influence::new([0; 4], [0.; 4], joint_count)?,
        ),
        _ => anyhow::bail!("GEOM {} has incomplete skin attributes", part.key),
    }
    Ok(())
}
