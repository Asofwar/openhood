//! Resolve an object snapshot independently of its live VisualState.
use super::*;
use rcol::mlod::GeometryVariant;

/// Capture only the highest detail visible LOD. State names are local to a
/// mesh group. An absent name leaves that group's default draw intact.
pub fn load_thumbnail(
    vfs: &Vfs,
    catalog: &Catalog<'_>,
    mut key: Tgi,
    geometry: u32,
    material: u32,
    design: Option<([u32; 2], &[u8])>,
    options: TextureOptions,
) -> Result<ModelPreview> {
    let preset = if key.type_id == types::OBJD {
        let id = key.group & 0x00ff_ffff;
        key.group &= 0xff00_0000;
        id
    } else {
        0
    };
    let (_, name, lods) = load_geometry(vfs, catalog, key)?;
    let mut lod = lods
        .into_iter()
        .next()
        .context("thumbnail lacks geometry")?;
    if preset != 0 && design.is_none() {
        let (_, object) = catalog.describe(key)?;
        if let Some(surface) = object
            .preset_ids
            .iter()
            .position(|id| id & 0x00ff_ffff == preset)
            .and_then(|index| object.materials.get(index))
            .filter(|surface| !surface.diffuse.is_empty())
        {
            for (part, candidates) in lod.colors.iter_mut().enumerate() {
                if lod.placement_diffuse.get(part) == Some(&true)
                    || candidates.is_empty()
                        && !lod.mesh.has_plain_color(part)
                        && lod.source_groups.get(part).is_some_and(Option::is_some)
                {
                    candidates.clone_from(&surface.diffuse);
                }
            }
        }
    }
    if (geometry != 0 || material != 0) && matches!(lod.source.type_id, types::MODL | types::MLOD) {
        let read = |key| {
            vfs.read(
                &vfs.find(&key)
                    .with_context(|| format!("missing model {key}"))?,
            )
        };
        let bytes = read(lod.source)?;
        let graph = rcol::parse(&bytes)?;
        let external;
        let child;
        let source = if graph
            .chunks
            .iter()
            .any(|c| c.tgi == lod.key && c.has_tag(b"MLOD"))
        {
            &graph
        } else {
            external = read(lod.key)?;
            child = rcol::parse(&external)?;
            &child
        };
        if material != 0 {
            let variants = source.material_variants_for(lod.key)?;
            for (group, colors) in lod.source_groups.iter().zip(&mut lod.colors) {
                let Some(group) = group else { continue };
                if let Some(texture) = variants
                    .iter()
                    .find(|v| v.group == *group && v.name == material)
                    .and_then(|v| v.textures.iter().find(|t| t.parameter == rcol::DIFFUSE_MAP))
                {
                    *colors = vec![texture.texture];
                }
            }
        }
        if geometry != 0 {
            let variants = source.geometry_variants_for(lod.key)?;
            if variants.iter().any(|v| v.name == geometry) {
                let chunk = source
                    .chunks
                    .iter()
                    .find(|c| c.tgi == lod.key && c.has_tag(b"MLOD"))
                    .context("missing named thumbnail geometry")?;
                let groups = rcol::mlod::parse(chunk.data)?;
                let counts = groups.iter().map(|g| g.vertex_count).collect::<Vec<_>>();
                select_geometry(
                    &mut lod.mesh,
                    &lod.source_groups,
                    &counts,
                    &variants,
                    geometry,
                )?;
            }
        }
    }
    let design_parts = super::thumbnail_design::parts(&lod);
    if design.is_some() {
        // A complete design already includes these source layers.
        for &part in &design_parts {
            lod.colors[part].clear();
        }
    }
    let mut preview = prepare_preview(vfs, lod.source, name, vec![lod], options);
    if let Some((size, data)) = design {
        super::thumbnail_design::apply(&mut preview, &design_parts, size, data, options)?;
    }
    Ok(preview)
}

fn select_geometry(
    mesh: &mut PreparedMesh,
    groups: &[Option<usize>],
    counts: &[usize],
    variants: &[GeometryVariant],
    geometry: u32,
) -> Result<()> {
    let mut selected = Vec::new();
    let mut base = 0u32;
    for (group, &count) in counts.iter().enumerate() {
        let count = u32::try_from(count)?;
        let state = variants
            .iter()
            .find(|v| v.group == group && v.name == geometry);
        selected.push((base, count, state));
        base = base
            .checked_add(count)
            .context("thumbnail vertex overflow")?;
    }
    ensure!(
        base as usize == mesh.vertices.len(),
        "invalid thumbnail vertex ranges"
    );
    let mut triangles = Vec::new();
    for (part, range) in mesh.parts.iter_mut().enumerate() {
        let start = u32::try_from(triangles.len())?;
        if let Some(&(base, count, Some(state))) =
            groups.get(part).and_then(|g| selected.get((*g)?))
        {
            ensure!(
                state.indices.len().is_multiple_of(3) && state.indices.iter().all(|i| *i < count),
                "invalid named triangle range"
            );
            triangles.extend(state.indices.iter().map(|i| base + i));
        } else {
            triangles.extend_from_slice(&mesh.triangles[range.start as usize..range.end as usize]);
        }
        *range = start..u32::try_from(triangles.len())?;
    }
    ensure!(
        !triangles.is_empty() && triangles.len() <= u32::MAX as usize / 2,
        "empty or oversized thumbnail state"
    );
    mesh.lines = triangles
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|f| [f[0], f[1], f[1], f[2], f[2], f[0]])
        .collect();
    mesh.triangles = triangles;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_draw_rebases_only_the_addressed_group() -> Result<()> {
        let mut mesh = prepare_mesh(&rcol::Mesh {
            positions: vec![[0.; 3]; 7],
            normals: vec![[0.; 3]; 7],
            uvs: vec![[0.; 2]; 7],
            indices: vec![0, 1, 2, 3, 4, 5],
            ..Default::default()
        })?;
        mesh.parts = vec![0..3, 3..6];
        let mut variant = GeometryVariant {
            lod: Tgi {
                type_id: types::MLOD,
                group: 0,
                instance: 1,
            },
            group: 2,
            name: 9,
            indices: vec![3, 1, 0],
        };
        let groups = [Some(0), Some(2)];
        let counts = [3, 0, 4];
        select_geometry(
            &mut mesh,
            &groups,
            &counts,
            std::slice::from_ref(&variant),
            9,
        )?;
        assert_eq!(mesh.triangles, [0, 1, 2, 6, 4, 3]);
        assert_eq!(mesh.lines.len(), 12);
        variant.indices[0] = 4;
        assert!(select_geometry(&mut mesh, &groups, &counts, &[variant], 9).is_err());
        Ok(())
    }
}
