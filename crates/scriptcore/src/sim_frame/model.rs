use anyhow::{ensure, Context, Result};
use oh_assets::{character_assembly::CharacterScene, game_character::GameCharacter};
use oh_formats::{casp, rcol, types};
use oh_vfs::Vfs;

use super::*;

/// Materialize the outfit's BGEO and BOND controls only when an upload is due.
/// GEOM attribute arrays are borrowed directly from the retained assembly.
pub fn with_model<T>(
    character: &GameCharacter,
    outfit_bytes: &[u8],
    scene: &CharacterScene,
    rig: Option<Tgi>,
    vfs: &Vfs,
    visit: impl FnOnce(&SimModelV2) -> T,
) -> Result<T> {
    with_adjustments(
        character,
        outfit_bytes,
        scene,
        rig,
        vfs,
        character.bone_morphs(vfs).adjustments,
        visit,
    )
}

pub(crate) fn with_adjustments<T>(
    character: &GameCharacter,
    outfit_bytes: &[u8],
    scene: &CharacterScene,
    rig: Option<Tgi>,
    vfs: &Vfs,
    adjustments: Vec<oh_assets::morphs::WeightedBoneDelta>,
    visit: impl FnOnce(&SimModelV2) -> T,
) -> Result<T> {
    let shape = character.deform(vfs, scene)?;
    let deltas: Vec<_> = adjustments
        .into_iter()
        .map(|adjustment| {
            let delta = adjustment.delta;
            SimDeltaV1 {
                hash: delta.hash,
                translation: delta.translation,
                rotation: delta.rotation,
                scale: delta.scale,
                weight: adjustment.weight,
            }
        })
        .collect();
    let mut meshes = Vec::with_capacity(shape.meshes.len());
    for mesh in &shape.meshes {
        let geom = mesh.source;
        let part = scene
            .parts
            .iter()
            .find(|part| part.key == mesh.part)
            .context("missing assembled CAS part")?;
        let material = character
            .materials
            .get(&part.key)
            .and_then(|variants| variants.first());
        let diffuse = material
            .and_then(|m| {
                m.texture("Diffuse Map")
                    .or_else(|| m.texture("Multiplier"))
                    .or_else(|| m.texture("Face Diffuse Map"))
            })
            .or_else(|| {
                part.material_links().iter().find_map(|link| {
                    (link.role == casp::Role::Diffuse)
                        .then_some(link.target)
                        .flatten()
                })
            })
            .filter(|key| key.type_id == types::DDS && vfs.get(key).is_some())
            .or_else(|| {
                geom.material
                    .as_ref()?
                    .textures
                    .iter()
                    .find(|binding| binding.parameter == rcol::DIFFUSE_MAP)
                    .map(|binding| binding.texture)
            });
        let overlay = material
            .and_then(|m| m.texture("Overlay"))
            .filter(|key| key.type_id == types::DDS);
        meshes.push(SimMeshV1 {
            part: mesh.part.into(),
            category: part.category.0,
            shader: geom.material.as_ref().map_or(0, |m| m.shader),
            diffuse: diffuse.map(Into::into).unwrap_or_default(),
            overlay: overlay.map(Into::into).unwrap_or_default(),
            positions: mesh.positions.as_ref().into(),
            normals: mesh.normals.as_deref().unwrap_or_default().into(),
            uv: geom
                .uv_channels
                .first()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .into(),
            indices: geom.indices.as_slice().into(),
            palette: geom.bone_hashes.as_slice().into(),
            joints: geom.bone_indices.as_deref().unwrap_or_default().into(),
            weights: geom.bone_weights.as_deref().unwrap_or_default().into(),
        });
    }
    ensure!(!meshes.is_empty(), "assembled Sim has no drawable meshes");
    Ok(visit(&SimModelV2 {
        rig: rig
            .or_else(|| character.rig_key())
            .map(Into::into)
            .unwrap_or_default(),
        outfit: character.outfit_key.into(),
        outfit_bytes: outfit_bytes.into(),
        meshes: meshes.as_slice().into(),
        deltas: deltas.as_slice().into(),
    }))
}
