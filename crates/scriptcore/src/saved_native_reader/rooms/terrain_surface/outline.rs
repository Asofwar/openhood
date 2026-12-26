//! Outlines of the ground that differs from the commonest material of a lot.
//!
//! The tiles are walked along z first, with the row around the lot. A tile
//! that is of one material throughout grows into a rectangle, by turns along
//! x and z while the next row is like it. Of a mixed tile, two quarters side
//! by side make a triangle of half the tile, and a quarter left alone one of
//! a quarter. The commonest material takes its tiles, but has no outline.

pub(crate) type Contour = Vec<[f32; 2]>;

/// The materials of the quarters towards -z, +x, +z and -x of each tile.
pub(super) struct Field {
    size: [i32; 2],
    tiles: Vec<Tile>,
}

#[derive(Clone, Copy)]
struct Tile {
    quarters: [Option<u8>; 4],
    done: bool,
}

impl Tile {
    /// The material of a tile that has all quarters, and all of it.
    fn whole(&self) -> Option<u8> {
        let [first, rest @ ..] = self.quarters;
        rest.iter().all(|&other| other == first).then_some(first)?
    }
}

impl Field {
    /// `size` is that of the lot, without the row around it.
    pub(super) fn read<E>(
        size: [i32; 2],
        mut quarter: impl FnMut([i32; 2], u8) -> Result<Option<u8>, E>,
    ) -> Result<Self, E> {
        let [width, depth] = size;
        let mut tiles = Vec::new();
        for x in -1..=width {
            for z in -1..=depth {
                let mut quarters = [None; 4];
                for (bit, value) in quarters.iter_mut().enumerate() {
                    *value = quarter([x, z], 1 << bit)?;
                }
                tiles.push(Tile {
                    quarters,
                    done: false,
                });
            }
        }
        Ok(Self { size, tiles })
    }

    /// The material that most parts have, with the parts of one tile counted
    /// for the first of them. The lowest material wins a tie.
    pub(super) fn commonest(&self) -> u8 {
        let mut counts = [0u32; 256];
        for tile in &self.tiles {
            let mut present = tile.quarters.iter().flatten();
            if let Some(&first) = present.next() {
                counts[usize::from(first)] += 1 + present.count() as u32;
            }
        }
        let mut best = 0;
        for material in 1..=u8::MAX {
            if counts[usize::from(material)] > counts[usize::from(best)] {
                best = material;
            }
        }
        best
    }

    fn index(&self, [x, z]: [i32; 2]) -> Option<usize> {
        let [width, depth] = self.size;
        ((-1..=width).contains(&x) && (-1..=depth).contains(&z))
            .then(|| ((x + 1) * (depth + 2) + z + 1) as usize)
    }

    /// The outlines in lot X and Z by material, and in the order in which
    /// they are found.
    pub(super) fn outlines(mut self, ground: u8) -> Vec<(u8, Contour)> {
        let mut found = Vec::new();
        let [width, depth] = self.size;
        for at in (-1..=width).flat_map(|x| (-1..=depth).map(move |z| [x, z])) {
            let Some(tile) = self.index(at).map(|index| self.tiles[index]) else {
                continue;
            };
            if tile.done {
                continue;
            }
            match tile.whole() {
                Some(material) => found.push((material, self.rectangle(at, material))),
                None => triangles(at, tile.quarters, &mut found),
            }
        }
        found.retain(|&(material, _)| material != ground);
        // The order within a material stays.
        found.sort_by_key(|&(material, _)| material);
        found
    }

    fn rectangle(&mut self, [x, z]: [i32; 2], material: u8) -> Contour {
        let [mut columns, mut rows] = [1, 1];
        let [mut wider, mut deeper] = [true, true];
        while wider || deeper {
            wider = wider && (z..z + rows).all(|z| self.free([x + columns, z], material));
            columns += i32::from(wider);
            deeper = deeper && (x..x + columns).all(|x| self.free([x, z + rows], material));
            rows += i32::from(deeper);
        }
        for at in (x..x + columns).flat_map(|x| (z..z + rows).map(move |z| [x, z])) {
            if let Some(index) = self.index(at) {
                self.tiles[index].done = true;
            }
        }
        let [left, bottom, right, top] = [x, z, x + columns, z + rows].map(|n| n as f32);
        vec![[left, bottom], [right, bottom], [right, top], [left, top]]
    }

    fn free(&self, at: [i32; 2], material: u8) -> bool {
        self.index(at)
            .map(|index| &self.tiles[index])
            .is_some_and(|tile| !tile.done && tile.whole() == Some(material))
    }
}

fn triangles([x, z]: [i32; 2], mut left: [Option<u8>; 4], found: &mut Vec<(u8, Contour)>) {
    /// Two quarters side by side, and the corners of the half they make.
    const HALVES: [([usize; 2], [[f32; 2]; 3]); 4] = [
        ([3, 0], [[0., 0.], [0., 1.], [1., 0.]]),
        ([0, 1], [[0., 0.], [1., 0.], [1., 1.]]),
        ([1, 2], [[1., 0.], [0., 1.], [1., 1.]]),
        ([2, 3], [[0., 0.], [0., 1.], [1., 1.]]),
    ];
    const QUARTERS: [[[f32; 2]; 3]; 4] = [
        [[0., 0.], [1., 0.], [0.5, 0.5]],
        [[1., 0.], [1., 1.], [0.5, 0.5]],
        [[0., 1.], [0.5, 0.5], [1., 1.]],
        [[0., 0.], [0.5, 0.5], [0., 1.]],
    ];
    let place = |corners: [[f32; 2]; 3]| {
        let corners = corners.map(|[dx, dz]| [x as f32 + dx, z as f32 + dz]);
        corners.to_vec()
    };
    for (pair, corners) in HALVES {
        let [first, second] = pair.map(|quarter| left[quarter]);
        if let Some(material) = first.filter(|_| first == second) {
            found.push((material, place(corners)));
            for quarter in pair {
                left[quarter] = None;
            }
        }
    }
    for (material, corners) in left.into_iter().zip(QUARTERS) {
        if let Some(material) = material {
            found.push((material, place(corners)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(rows: &[&str]) -> Field {
        // A digit is a whole tile, and the row around the lot is of 1.
        let size = [rows[0].len() as i32, rows.len() as i32];
        let read = |[x, z]: [i32; 2], _| {
            let row = usize::try_from(z).ok().and_then(|z| rows.get(z));
            let tile = usize::try_from(x).ok().and_then(|x| row?.as_bytes().get(x));
            Ok::<_, ()>(Some(tile.map_or(1, |tile| tile - b'0')))
        };
        Field::read(size, read).unwrap()
    }

    #[test]
    fn whole_tiles_grow_by_turns_along_x_and_z() {
        let field = field(&["2221", "2221", "2111"]);
        assert_eq!(field.commonest(), 1);
        // Three tiles along x are free too, but the third row along z is
        // taken first by the turn that follows two of them.
        assert_eq!(
            field.outlines(1),
            [
                (2, vec![[0., 0.], [3., 0.], [3., 2.], [0., 2.]]),
                (2, vec![[0., 2.], [1., 2.], [1., 3.], [0., 3.]]),
            ]
        );
    }

    #[test]
    fn quarters_side_by_side_join_and_the_rest_stay_alone() {
        let quarters = [Some(4), Some(4), Some(5), None];
        let read = |at, sector: u8| {
            let quarter = quarters[sector.trailing_zeros() as usize];
            Ok::<_, ()>(if at == [0, 0] { quarter } else { None })
        };
        let field = Field::read([1, 1], read).unwrap();
        assert_eq!(field.commonest(), 4);
        assert_eq!(
            field.outlines(9),
            [
                (4, vec![[0., 0.], [1., 0.], [1., 1.]]),
                (5, vec![[0., 1.], [0.5, 0.5], [1., 1.]]),
            ]
        );
    }
}
