use oh_render::terrain::TerrainGrid;

#[test]
fn flat_cells_align_with_the_building_grid_and_face_up() -> anyhow::Result<()> {
    let mesh = TerrainGrid::new([2, 1], 2.0, &[3.; 6])?.mesh(1)?;
    assert_eq!(mesh.parts, [0..6, 6..12]);
    assert_eq!(mesh.triangles, [0, 3, 1, 1, 3, 4, 1, 4, 2, 2, 4, 5]);
    assert_eq!(mesh.vertices[0].position, [0., 3., 0.]);
    assert_eq!(mesh.vertices[5].position, [4., 3., 2.]);
    assert_eq!(mesh.vertices[5].uv, [1., 1.]);
    assert!(mesh
        .vertices
        .iter()
        .all(|vertex| vertex.normal == [0., 1., 0.]));
    Ok(())
}

#[test]
fn a_sloped_grid_has_identical_positions_uvs_and_normals_across_chunks() -> anyhow::Result<()> {
    let grid = TerrainGrid::new([2, 1], 2.0, &[0., 1., 2., 2., 3., 4.])?;
    let mesh = grid.mesh(1)?;
    for (index, row) in [(1, 0), (4, 1)] {
        assert!(mesh.triangles[..6].contains(&(index as u32)));
        assert!(mesh.triangles[6..].contains(&(index as u32)));
        let vertex = &mesh.vertices[index];
        assert_eq!(vertex.position, [2., 1. + 2. * row as f32, 2. * row as f32]);
        assert_eq!(vertex.uv, [0.5, row as f32]);
        let expected = glam::Vec3::new(-0.5, 1., -1.).normalize();
        assert!((glam::Vec3::from(vertex.normal) - expected).length() < 1e-5);
    }
    let unchunked = grid.mesh(64)?;
    assert_eq!(unchunked.parts.len(), 1);
    assert_eq!(unchunked.parts[0], 0..12);
    assert!(grid.mesh(0).is_err());
    assert!(TerrainGrid::new([2, 1], 2.0, &[0.; 5]).is_err());
    assert!(TerrainGrid::new([2, 1], 2.0, &[f32::NAN; 6]).is_err());
    Ok(())
}

#[test]
fn holes_omit_only_their_cells_and_keep_chunk_ranges() -> anyhow::Result<()> {
    let grid = TerrainGrid::new([2, 1], 2.0, &[3.; 6])?;
    let mesh = grid.mesh_with_holes(1, &[true, false])?;
    assert_eq!(mesh.parts, [0..0, 0..6]);
    assert_eq!(mesh.triangles, [1, 4, 2, 2, 4, 5]);
    assert_eq!(mesh.vertices.len(), 6);
    assert_eq!(
        grid.mesh_with_holes(1, &[])?.triangles,
        grid.mesh(1)?.triangles
    );
    assert!(grid.mesh_with_holes(1, &[true]).is_err());
    Ok(())
}
