//! Brings the border of a sharp tile of land to the heights of its distant neighbour.
//!
//! Each vertex of a sharp tile carries the way to the surface of the distant mesh.
//! The original adds it over the last 16 m of its sharp square, by the larger of the
//! two axis distances. Which tiles are sharp here does not always make a square, so
//! the distance is taken to the nearest distant tile: in a square that is the same.

use glam::Vec2;
use oh_render::preview::Vertex;

const TILE_METRES: f32 = 256.;
/// The original changes the height between 240 and 256 m from the centre of the square.
const WIDTH: f32 = 16.;

/// The tiles around a tile, in the order of the bits of a mask of them.
const AROUND: [[i64; 2]; 8] = [
    [-1, -1],
    [0, -1],
    [1, -1],
    [-1, 0],
    [1, 0],
    [-1, 1],
    [0, 1],
    [1, 1],
];

/// The mask of the neighbours of a tile that `is_distant` names.
pub(in crate::lot_data) fn distant_neighbours(
    tile: [u32; 2],
    is_distant: impl Fn([u32; 2]) -> bool,
) -> u8 {
    let mut mask = 0;
    for (bit, side) in AROUND.into_iter().enumerate() {
        let [x, z] = [0, 1].map(|i| i64::from(tile[i]) + side[i] * TILE_METRES as i64);
        if let (Ok(x), Ok(z)) = (u32::try_from(x), u32::try_from(z)) {
            mask |= u8::from(is_distant([x, z])) << bit;
        }
    }
    mask
}

/// The share of the way to the distant surface at a place in the tile.
fn share(place: Vec2, distant: u8) -> f32 {
    let gap = |at: f32, side: i64| match side {
        -1 => at,
        0 => 0.,
        _ => TILE_METRES - at,
    };
    (AROUND.into_iter().enumerate())
        .filter(|(bit, _)| distant & (1 << bit) != 0)
        .map(|(_, [x, z])| 1. - gap(place.x, x).max(gap(place.y, z)) / WIDTH)
        .fold(0., f32::max)
}

/// A vertex of the land that something stands on.
#[derive(Clone, Copy, Default)]
pub(in crate::lot_data) struct Foot {
    /// Metres from the corner of the tile.
    place: Vec2,
    /// The whole way to the distant surface, in metres.
    way: f32,
}

struct Moving {
    vertex: u32,
    height: f32,
    feet: [Foot; 3],
}

/// The vertices of a sharp mesh that move when a neighbour is distant.
#[derive(Default)]
pub(in crate::lot_data) struct Rim(Vec<Moving>);

impl Rim {
    /// Adds a vertex of the land itself, if it can move.
    pub fn add(&mut self, vertex: usize, height: f32, place: Vec2, way: f32) {
        let inner = place.min(Vec2::splat(TILE_METRES) - place).min_element();
        if way != 0. && inner < WIDTH {
            let foot = Foot { place, way };
            self.0.push(Moving {
                vertex: vertex as u32,
                height,
                feet: [foot, Foot::default(), Foot::default()],
            });
        }
    }

    /// Adds a vertex that lies on a triangle of the land with these weights.
    pub fn add_on(&mut self, vertex: u32, height: f32, land: [Foot; 3], weights: [f32; 3]) {
        if land.iter().any(|foot| foot.way != 0.) {
            let feet = std::array::from_fn(|corner| Foot {
                way: land[corner].way * weights[corner],
                ..land[corner]
            });
            self.0.push(Moving {
                vertex,
                height,
                feet,
            });
        }
    }

    /// The vertices of the land by number; those that never move have no way.
    pub fn feet(&self, vertices: usize) -> Vec<Foot> {
        let mut feet = vec![Foot::default(); vertices];
        for moving in &self.0 {
            feet[moving.vertex as usize] = moving.feet[0];
        }
        feet
    }

    /// Sets the heights for the given distant neighbours.
    pub fn level(&self, distant: u8, vertices: &mut [Vertex]) {
        for moving in &self.0 {
            let way: f32 = (moving.feet.iter())
                .map(|foot| foot.way * share(foot.place, distant))
                .sum();
            vertices[moving.vertex as usize].position[1] = moving.height + way;
        }
    }

    /// The lowest and the highest height that any neighbours can give.
    pub fn heights(&self) -> Option<[f32; 2]> {
        (self.0.iter())
            .map(|moving| {
                let ways = moving.feet.map(|foot| foot.way);
                let sum = |pick: fn(f32, f32) -> f32| ways.map(|way| pick(way, 0.)).iter().sum();
                let [down, up]: [f32; 2] = [sum(f32::min), sum(f32::max)];
                [moving.height + down, moving.height + up]
            })
            .reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_border_moves_only_beside_a_distant_tile() {
        let places = [
            [256., 100.],
            [248., 100.],
            [240., 100.],
            [0., 100.],
            [252., 254.],
        ];
        let mut rim = Rim::default();
        let mut vertices = Vec::new();
        for (index, place) in places.into_iter().enumerate() {
            rim.add(index, 10., place.into(), 2.);
            vertices.push(Vertex {
                position: [place[0], 10., place[1]],
                normal: [0., 1., 0.],
                uv: [0.; 2],
            });
        }
        let mut heights = |distant: &[[u32; 2]]| {
            let mask = distant_neighbours([256, 0], |tile| distant.contains(&tile));
            rim.level(mask, &mut vertices);
            vertices.iter().map(|v| v.position[1]).collect::<Vec<_>>()
        };
        assert_eq!(heights(&[[512, 0]]), [12., 11., 10., 10., 11.5]);
        // Only the corner touches this one.
        assert_eq!(heights(&[[512, 256]]), [10., 10., 10., 10., 11.5]);
        assert_eq!(heights(&[[0, 0]]), [10., 10., 10., 12., 10.]);
        assert_eq!(heights(&[]), [10.; 5]);
        assert_eq!(rim.heights(), Some([10., 12.]));
    }
}
