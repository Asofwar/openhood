//! The light of the lamps on the ground at night.
//!
//! The world stores one map per tile of 256 m with the light of its lamps. The
//! game draws the maps of the near ground anew from black with the lamps of the
//! whole town as they are now, so a lamp that is sold leaves no light behind.

use std::{sync::Arc, thread::JoinHandle};

use glam::Vec2;

use super::*;
use installed::{roads, room_lights::GroundLamp, world_ground::CameraLightMaps};

const TILE_METRES: f32 = 256.;
/// Frames without a change of the lamps before the maps are drawn again.
const QUIET_FRAMES: u32 = 50;
/// Keeps the light finite in the lamp itself.
const NEAREST_SQUARED: f32 = 1e-4;
/// Less light than this rounds to nothing in a map.
const VISIBLE: f32 = 0.5 / 255.;

/// The number of a tile and its light in all sizes.
type LitMaps = (u32, Vec<PreparedTexture>);

/// The stored light of one tile and the shape of its ground.
struct Tile {
    origin: [u32; 2],
    /// Largest first, never empty.
    maps: Vec<PreparedTexture>,
    /// Heights in the world at the corners of the texels, X first.
    heights: Vec<f32>,
}

pub(super) struct GroundLight {
    /// World place of the lot corner and world X/Z of the lot axes.
    origin: [f32; 3],
    axes: [[f32; 2]; 2],
    tiles: Arc<[Tile]>,
    /// All lamps of the town in the lot frame.
    lamps: Vec<GroundLamp>,
    /// Those that reach a tile, in the world.
    reaching: Vec<GroundLamp>,
    /// Those of the maps on screen or being drawn. `None` while the stored maps
    /// are on screen.
    drawn: Option<Vec<GroundLamp>>,
    /// Frames left until the lamps count as settled.
    quiet: u32,
    drawing: Option<JoinHandle<Vec<LitMaps>>>,
}

impl GroundLight {
    pub(super) fn new(ground: &WorldGround, origin_y: f32, maps: CameraLightMaps) -> Result<Self> {
        let sides: Vec<_> = (maps.colors.iter())
            .map(|chain| chain.first().map(|map| map.size))
            .collect::<Option<_>>()
            .context("a light map of the ground is empty")?;
        let heights = roads::tile_heights(&ground.world, &maps.origins, &sides)?;
        let tiles = (maps.origins.into_iter().zip(maps.colors).zip(heights))
            .map(|((origin, maps), heights)| Tile {
                origin,
                maps,
                heights,
            })
            .collect();
        let [x, z] = ground.lot_origin;
        Ok(Self {
            origin: [x, origin_y, z],
            axes: ground.lot_axes,
            tiles,
            lamps: Vec::new(),
            reaching: Vec::new(),
            drawn: None,
            quiet: 0,
            drawing: None,
        })
    }

    /// Counts a frame with these lamps. Returns the maps to show from now on,
    /// once a thread has drawn them.
    fn follow(&mut self, lamps: &[GroundLamp]) -> Result<Vec<LitMaps>> {
        if self.lamps != lamps {
            self.lamps = lamps.to_vec();
            let mut reaching = self.in_world(lamps);
            reaching.retain(|lamp| self.tiles.iter().any(|tile| tile.reached(&[*lamp])));
            if self.reaching != reaching {
                self.reaching = reaching;
                // The stored light is not that of now: the first maps do not wait.
                self.quiet = self.drawn.as_ref().map_or(0, |_| QUIET_FRAMES);
            }
        }
        if let Some(drawing) = self.drawing.take() {
            if !drawing.is_finished() {
                self.drawing = Some(drawing);
                return Ok(Vec::new());
            }
            return drawing
                .join()
                .map_err(|_| anyhow::anyhow!("drawing the light on the ground failed"));
        }
        self.quiet = self.quiet.saturating_sub(1);
        if self.quiet == 0 && self.drawn.as_ref() != Some(&self.reaching) {
            let (tiles, lamps) = (self.tiles.clone(), self.reaching.clone());
            let before = self.drawn.clone();
            let work = move || {
                // Every tile shows light at first: that of the world file.
                let was_lit = |tile: &Tile| before.as_ref().is_none_or(|old| tile.reached(old));
                (0..)
                    .zip(tiles.iter())
                    .filter(|(_, tile)| tile.reached(&lamps) || was_lit(tile))
                    .map(|(layer, tile)| (layer, tile.light(&lamps)))
                    .collect()
            };
            // A thread that does not start is tried again after the next pause.
            match std::thread::Builder::new().spawn(work) {
                Ok(drawing) => {
                    self.drawing = Some(drawing);
                    self.drawn = Some(self.reaching.clone());
                }
                Err(_) => self.quiet = QUIET_FRAMES,
            }
        }
        Ok(Vec::new())
    }

    fn in_world(&self, lamps: &[GroundLamp]) -> Vec<GroundLamp> {
        let [x_axis, z_axis] = self.axes.map(Vec2::from_array);
        let place = |lamp: &GroundLamp| {
            let [x, y, z] = lamp.position;
            let [east, south] = (x * x_axis + z * z_axis).to_array();
            let position = Vec3::from_array(self.origin) + Vec3::new(east, y, south);
            GroundLamp {
                position: position.to_array(),
                ..*lamp
            }
        };
        lamps.iter().map(place).collect()
    }
}

impl Tile {
    /// The texels that a lamp of the world can reach.
    fn texels(&self, lamp: &GroundLamp) -> [std::ops::Range<usize>; 2] {
        let brightest = Vec3::from_array(lamp.color).max_element();
        let reach = (lamp.strength * brightest / VISIBLE).max(0.).sqrt();
        [0, 1].map(|axis| {
            let texels = self.maps[0].size[axis] as f32 / TILE_METRES;
            let middle = lamp.position[axis * 2] - self.origin[axis] as f32;
            let end = |metres: f32| (metres * texels).clamp(0., self.maps[0].size[axis] as f32);
            end(middle - reach).floor() as usize..end(middle + reach).ceil() as usize
        })
    }

    fn reached(&self, lamps: &[GroundLamp]) -> bool {
        let reached = |lamp| self.texels(lamp).iter().all(|side| !side.is_empty());
        lamps.iter().any(reached)
    }

    /// The maps of the tile with the light of `lamps` alone, which stand in the world.
    fn light(&self, lamps: &[GroundLamp]) -> Vec<PreparedTexture> {
        let [width, depth] = self.maps[0].size.map(|side| side as usize);
        let metres = TILE_METRES / Vec2::new(width as f32, depth as f32);
        let corner = Vec2::from_array(self.origin.map(|side| side as f32));
        let height = |x: usize, z: usize| self.heights[z * (width + 1) + x];
        let mut sum = vec![Vec3::ZERO; width * depth];
        for lamp in lamps {
            let [columns, rows] = self.texels(lamp);
            for (z, x) in rows.flat_map(|z| columns.clone().map(move |x| (z, x))) {
                let [a, b] = [height(x, z), height(x + 1, z)];
                let [c, d] = [height(x, z + 1), height(x + 1, z + 1)];
                let slope = Vec2::new(a + c - b - d, a + b - c - d) / (2. * metres);
                let normal = Vec3::new(slope.x, 1., slope.y).normalize();
                let point = corner + (Vec2::new(x as f32, z as f32) + 0.5) * metres;
                let point = Vec3::new(point.x, (a + b + c + d) / 4., point.y);
                let toward = Vec3::from_array(lamp.position) - point;
                sum[z * width + x] += lamp_on_ground(toward, normal, lamp);
            }
        }
        let mut maps = self.maps.clone();
        store(&mut maps, &sum);
        maps
    }
}

/// The light of a lamp that stands at `toward` from a point of the ground: the
/// strength over the squared distance, at most one, by the root of the cosine.
fn lamp_on_ground(toward: Vec3, normal: Vec3, lamp: &GroundLamp) -> Vec3 {
    let cosine = toward.normalize_or_zero().dot(normal);
    let near = (lamp.strength / (toward.length_squared() + NEAREST_SQUARED)).clamp(0., 1.);
    Vec3::from_array(lamp.color) * near * cosine.clamp(0., 1.).sqrt()
}

/// Writes light into every size of a map. The smaller ones take the mean. The
/// alpha stays as the world stored it.
fn store(maps: &mut [PreparedTexture], light: &[Vec3]) {
    let Some([width, depth]) = maps.first().map(|map| map.size.map(|side| side as usize)) else {
        return;
    };
    for map in maps {
        let [columns, rows] = map.size.map(|side| side as usize);
        let [wide, deep] = [width / columns, depth / rows];
        for row in 0..rows {
            for column in 0..columns {
                let sum: Vec3 = (row * deep..(row + 1) * deep)
                    .flat_map(|z| &light[z * width + column * wide..][..wide])
                    .sum();
                let mean = sum / (wide * deep) as f32 * 255.;
                let texel = row * map.row_pitch as usize + column * 4;
                for (channel, light) in map.data[texel..texel + 3].iter_mut().zip(mean.to_array()) {
                    *channel = light.round().min(255.) as u8;
                }
            }
        }
    }
}

impl OpenLot {
    /// Draws the lamps of the game into the light maps of the ground. Ground
    /// that cannot take them stays as it is.
    pub(super) fn advance_ground_light(&mut self, queue: &wgpu::Queue) {
        let (Some(ground), Some(lamps)) = (&mut self.ground_light, &self.lamps) else {
            return;
        };
        let Some(lamps) = lamps.ground() else {
            return;
        };
        let lamps: Vec<_> = lamps.copied().collect();
        let shown = ground.follow(&lamps).and_then(|maps| {
            maps.iter().try_for_each(|(layer, maps)| {
                self.terrain.update_world_light_map(queue, *layer, maps)
            })
        });
        if let Err(error) = shown {
            self.structure_issues
                .push(format!("Light on the ground: {error:#}"));
            self.ground_light = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_render::preview::PixelLayout;

    fn map(side: u32) -> PreparedTexture {
        PreparedTexture {
            size: [side; 2],
            row_pitch: side * 4,
            layout: PixelLayout::Rgba8,
            data: [10, 0, 250, 77].repeat((side * side) as usize),
        }
    }

    /// A flat tile at a height of 20 m, one texel for each metre.
    fn ground() -> GroundLight {
        GroundLight {
            origin: [300., 20., 40.],
            axes: [[0., 1.], [-1., 0.]],
            tiles: Arc::new([Tile {
                origin: [256, 0],
                maps: vec![map(256), map(128)],
                heights: vec![20.; 257 * 257],
            }]),
            lamps: Vec::new(),
            reaching: Vec::new(),
            drawn: None,
            quiet: 0,
            drawing: None,
        }
    }

    fn lamp(strength: f32) -> GroundLamp {
        GroundLamp {
            position: [10.5, 2., 5.5],
            color: [1., 0.5, 1.],
            strength,
        }
    }

    /// The maps that a quiet time and the thread bring.
    fn settle(ground: &mut GroundLight, lamps: &[GroundLamp]) -> Result<Vec<LitMaps>> {
        // The first maps are drawn at once.
        let frames = ground.drawn.as_ref().map_or(1, |_| QUIET_FRAMES);
        for _ in 0..frames {
            assert!(
                ground.follow(lamps)?.is_empty(),
                "waits for the last change"
            );
        }
        while ground
            .drawing
            .as_ref()
            .is_some_and(|work| !work.is_finished())
        {
            std::thread::yield_now();
        }
        ground.follow(lamps)
    }

    #[test]
    fn a_lamp_lights_the_ground_round_it_until_it_is_switched_off() -> Result<()> {
        let mut ground = ground();
        // No lamp stands in the town any more: the stored light goes.
        let black = [0, 0, 0, 77].repeat(256 * 256);
        let sold = settle(&mut ground, &[])?;
        assert_eq!(sold[0].1[0].data, black);
        let far = GroundLamp {
            position: [5000., 2., 0.],
            ..lamp(0.8)
        };
        assert!(settle(&mut ground, &[far])?.is_empty(), "out of reach");
        let on = [lamp(0.8)];
        let shown = settle(&mut ground, &on)?;
        let [(0, maps)] = shown.as_slice() else {
            panic!("one tile is lit");
        };
        // The lot is turned: its X runs along the world's Z, its Z against X.
        let texel = |x: usize, z: usize| &maps[0].data[((z * 256) + x) * 4..][..4];
        // Below the lamp: 0.8 / 2² = 0.2 of the light.
        assert_eq!(texel(38, 50), [51, 25, 51, 77]);
        // Three metres aside: 0.8 / 13 by the root of 2 / √13.
        assert_eq!(texel(41, 50), [12, 6, 12, 77]);
        assert_eq!(texel(200, 200), [0, 0, 0, 77]);
        assert!(maps[1].data[(25 * 128 + 19) * 4] > 30);
        assert!(
            settle(&mut ground, &on)?.is_empty(),
            "nothing to do at rest"
        );

        let dark = settle(&mut ground, &[])?;
        assert_eq!(dark[0].1[0].data, black, "the lamp is off again");
        Ok(())
    }

    #[test]
    fn a_lamp_leaves_the_ground_above_it_dark() {
        let up = Vec3::Y;
        assert_eq!(lamp_on_ground(-Vec3::Y, up, &lamp(5.)), Vec3::ZERO);
        // The light never exceeds the colour of the lamp.
        assert_eq!(
            lamp_on_ground(Vec3::Y * 0.1, up, &lamp(5.)),
            Vec3::new(1., 0.5, 1.)
        );
    }
}
