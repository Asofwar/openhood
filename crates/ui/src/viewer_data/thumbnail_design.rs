//! Bind the composed catalog design to the drawable surfaces of a thumbnail.

use std::hash::{DefaultHasher, Hash, Hasher};

use super::{
    ensure, types, ColorLod, Context, ModelPreview, PixelLayout, PreparedTexture, Result,
    TextureOptions, Tgi,
};

/// Keep material slot selection in source group order, before the preview
/// conversion drops shader metadata and links identical source images.
pub(super) fn parts(lod: &ColorLod) -> Vec<usize> {
    let mut parts = targets(&lod.source_groups, &lod.placement_diffuse, &lod.colors);
    parts.retain(|&part| !lod.mesh.has_plain_color(part));
    parts
}

fn targets(groups: &[Option<usize>], placement: &[bool], colors: &[Vec<Tgi>]) -> Vec<usize> {
    let eligible = groups
        .iter()
        .zip(colors)
        .enumerate()
        .filter_map(|(part, (group, candidates))| group.map(|_| (part, candidates)));
    // Geometry selection has already excluded shadow, mirror and jet slots.
    // Older meshes have no named placement slot. Prefer their TXTC bindings
    // over unrelated fixed materials when both occur in the same model.
    let named = placement.contains(&true);
    let recipe = |images: &[Tgi]| images.first().is_some_and(|key| key.type_id == types::TXTC);
    let has_recipe = !named && eligible.clone().any(|(_, images)| recipe(images));
    eligible
        .filter_map(|(part, images)| {
            let use_design = if named {
                placement.get(part) == Some(&true)
            } else {
                !has_recipe || recipe(images)
            };
            use_design.then_some(part)
        })
        .collect()
}

/// A snapshot owns its RGBA material. The key identifies these pixels only
/// within this preview and never authorizes a write to the package mount.
pub(super) fn apply(
    preview: &mut ModelPreview,
    parts: &[usize],
    size: [u32; 2],
    data: &[u8],
    options: TextureOptions,
) -> Result<()> {
    let [width, height] = size;
    ensure!(
        width > 0 && height > 0 && width.max(height) <= options.max_dimension,
        "invalid thumbnail design dimensions"
    );
    let row_pitch = width
        .checked_mul(4)
        .context("thumbnail design row overflow")?;
    ensure!(
        u64::from(row_pitch) * u64::from(height) == data.len() as u64,
        "invalid thumbnail design byte count"
    );
    let [lod] = preview.lods.as_mut_slice() else {
        anyhow::bail!("thumbnail design needs a single selected model LOD");
    };
    ensure!(
        !parts.is_empty() && parts.iter().all(|&index| index < lod.materials.len()),
        "thumbnail design has no matching material slots"
    );
    let mut hash = DefaultHasher::new();
    size.hash(&mut hash);
    data.hash(&mut hash);
    let index = preview.images.len();
    preview.images.push(PreparedTexture {
        size,
        row_pitch,
        layout: PixelLayout::Rgba8,
        data: data.to_vec(),
    });
    preview.texture_keys.push(Tgi {
        type_id: types::TXTC,
        group: preview.model.group,
        instance: hash.finish(),
    });
    for &part in parts {
        lod.materials[part] = Some(index);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewer_data::{prepare_mesh, rcol, PreviewLod};

    fn key(type_id: u32) -> Tgi {
        Tgi {
            type_id,
            group: 0,
            instance: 1,
        }
    }

    #[test]
    fn placement_and_recipe_slots_exclude_fixed_parts_and_shadows() {
        let groups = [Some(0), None, Some(2), Some(3)];
        let colors = [
            vec![key(types::TXTC)],
            vec![key(types::DDS)],
            vec![key(types::DDS)],
            vec![key(types::TXTC)],
        ];
        assert_eq!(targets(&groups, &[false, false, false, true], &colors), [3]);
        assert_eq!(targets(&groups, &[false; 4], &colors), [0, 3]);
        assert_eq!(
            targets(&groups, &[], &[vec![], vec![], vec![], vec![]]),
            [0, 2, 3]
        );
    }

    #[test]
    fn one_rgba_atlas_is_shared_by_the_selected_parts() -> Result<()> {
        let mesh = prepare_mesh(&rcol::Mesh {
            positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
            normals: vec![[0., 0., 1.]; 3],
            uvs: vec![[0.; 2]; 3],
            indices: vec![0, 1, 2],
            ..Default::default()
        })?;
        let mut preview = ModelPreview {
            model: key(types::MODL),
            name: String::new(),
            lods: vec![PreviewLod {
                id: 0,
                mesh,
                materials: vec![None; 3],
                mirror_parts: vec![1],
            }],
            images: Vec::new(),
            texture_keys: Vec::new(),
        };
        let pixels = [17, 34, 52, 255, 2, 40, 170, 80];
        let options = TextureOptions {
            bc: true,
            max_dimension: 1024,
        };
        assert!(apply(&mut preview, &[0], [2, 1], &pixels[..4], options).is_err());
        assert!(apply(&mut preview, &[0, 3], [2, 1], &pixels, options).is_err());
        assert!(preview.images.is_empty());
        apply(&mut preview, &[0, 2], [2, 1], &pixels, options)?;
        assert_eq!(preview.lods[0].materials, [Some(0), None, Some(0)]);
        assert_eq!(preview.texture_keys.len(), 1);
        assert_eq!(preview.images[0].row_pitch, 8);
        assert_eq!(preview.images[0].layout, PixelLayout::Rgba8);
        assert_eq!(preview.images[0].data, pixels);
        Ok(())
    }
}
