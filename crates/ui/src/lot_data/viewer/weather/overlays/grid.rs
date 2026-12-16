//! Each sector spans one edge and the centre. Public and private rooms
//! can therefore share a diagonal tile without revealing the hidden half.
use super::{dds, BurntFloor, BurntMaterial, BurntVertex, Pass, Result};
use oh_world::lot_weather::GridCell;

pub(super) fn upload(pass: &Pass<'_>, cells: &[GridCell]) -> Result<Option<BurntFloor>> {
    let vertices: Vec<_> = cells.iter().flat_map(triangles).collect();
    if vertices.is_empty() {
        return Ok(None);
    }
    let white = dds(pass.vfs, "floorGridWhite")?;
    let material = BurntMaterial::from_dds(pass.gpu, &white, &white)?;
    pass.renderer
        .burnt_floor(pass.gpu.0, &material, &vertices, None)
        .map(Some)
}

fn triangles(cell: &GridCell) -> impl Iterator<Item = BurntVertex> {
    let [nw, sw, se, ne] = cell.heights;
    let [x, z] = cell.cell.map(f32::from);
    let vertex = |u, v, h| BurntVertex {
        position: [x + u, h + 0.01, z + v],
        light_uv: [u, v],
        room: [0., 0., 0., -5.],
    };
    let corners = [
        vertex(0., 0., nw),
        vertex(1., 0., ne),
        vertex(1., 1., se),
        vertex(0., 1., sw),
    ];
    let middle = vertex(0.5, 0.5, (nw + se).max(sw + ne) * 0.5);
    let bits = cell.sectors;
    (0..4)
        .filter(move |&sector| bits & (1 << sector) != 0)
        .flat_map(move |sector| [corners[sector], middle, corners[(sector + 1) % 4]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_north_sector_has_two_corners_and_the_floor_diagonal_midpoint() {
        let cell = GridCell {
            cell: [3, 5],
            heights: [0., 0., 2., 1.],
            sectors: 1,
        };
        let vertices: Vec<_> = triangles(&cell).collect();
        assert_eq!(vertices.len(), 3);
        assert_eq!(vertices[0].position, [3., 0.01, 5.]);
        assert_eq!(vertices[1].position, [3.5, 1.01, 5.5]);
        assert_eq!(vertices[2].position, [4., 1.01, 5.]);
    }
}
