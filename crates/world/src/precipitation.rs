//! Falling rain, hail and snow round the camera: which weather falls, how
//! dense it is and which cells of space hold a model of it. See
//! `WeatherControl.md`.

/// Size of one cell in metres: X, height, Z.
pub const CELL: [f32; 3] = [10., 7.5, 10.];
/// No more cells than this are drawn at once.
pub const CELLS: usize = 12;
/// A weaker precipitation is not drawn.
const FAINT: f32 = 0.01;

/// A snowstorm: the snow model several times in each cell.
const BLIZZARD: u32 = 4;

/// What the scripts let fall now, in the numbers of their weather settings.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Precipitation {
    pub kind: u32,
    pub strength: f32,
    /// Clock of the model shaders. It stands still while the game is paused.
    pub seconds: f32,
    /// World height of the ground below the camera.
    pub ground: f32,
}

impl Precipitation {
    /// Whether anything falls.
    pub fn falls(&self) -> bool {
        self.kind != 0 && self.strength > FAINT
    }

    /// Whether the drops leave rings on water. Snow does not.
    pub fn rings_water(&self) -> bool {
        !matches!(self.kind, 0 | 3 | BLIZZARD) && self.strength > 0.
    }

    /// Resource instance of the installed model, if this kind is drawn.
    pub fn model(&self) -> Option<u64> {
        let model = match self.kind {
            1 => 0x0046_C1BA,
            2 => 0x00F4_CA97,
            3 | BLIZZARD => 0x00B8_63FB,
            5 => 0x0088_6989,
            6 => 0x00BE_8014,
            _ => return None,
        };
        self.falls().then_some(model)
    }

    /// Copies of the model in one cell, turned evenly round its middle.
    pub fn layers(&self) -> u32 {
        if self.kind == BLIZZARD {
            5
        } else {
            1
        }
    }

    /// How many times thinner the model is than at full strength.
    pub fn thinning(&self) -> f32 {
        let strength = self.strength.clamp(0., 1.);
        if strength < 0.001 {
            return 51.;
        }
        (0.98 * strength + 0.02).recip().max(1.)
    }
}

/// The cells that hold a model. One that is still wanted keeps its place, so
/// the drops in view stay when the camera turns.
#[derive(Clone, Debug, Default)]
pub struct Cells(Vec<[i32; 3]>);

impl Cells {
    /// Chooses the cells for one frame and returns where their models stand.
    ///
    /// `visible` tests the box of a cell against the view. `ground` is the
    /// height below the camera; a layer that ends under it is left out.
    pub fn update(
        &mut self,
        eye: [f32; 3],
        ground: f32,
        visible: impl Fn([[f32; 3]; 2]) -> bool,
    ) -> impl Iterator<Item = [f32; 3]> + '_ {
        let own: [i32; 3] = std::array::from_fn(|axis| (eye[axis] / CELL[axis]).floor() as i32);
        let corner = |cell: [i32; 3]| std::array::from_fn(|axis| cell[axis] as f32 * CELL[axis]);
        let [mut low, mut high] = [own; 2];
        for index in 0..27 {
            let step = [index % 3 - 1, index / 3 % 3 - 1, index / 9 - 1];
            let cell = std::array::from_fn(|axis| own[axis] + step[axis]);
            if visible([corner(cell), corner(cell.map(|place| place + 1))]) {
                low = std::array::from_fn(|axis| low[axis].min(cell[axis]));
                high = std::array::from_fn(|axis| high[axis].max(cell[axis]));
            }
        }
        let wanted = |cell: &[i32; 3]| {
            *cell == own
                || (0..3).all(|axis| (low[axis]..=high[axis]).contains(&cell[axis]))
                    && corner([0, cell[1] + 1, 0])[1] >= ground
        };
        self.0.retain(wanted);
        if !self.0.contains(&own) {
            self.0.truncate(CELLS - 1);
            self.0.push(own);
        }
        for y in low[1]..=high[1] {
            for x in low[0]..=high[0] {
                for z in low[2]..=high[2] {
                    let cell = [x, y, z];
                    if self.0.len() < CELLS && wanted(&cell) && !self.0.contains(&cell) {
                        self.0.push(cell);
                    }
                }
            }
        }
        // A model is centred on its cell and begins at the cell's floor.
        self.0.iter().map(|&[x, y, z]| {
            [
                (x as f32 + 0.5) * CELL[0],
                y as f32 * CELL[1],
                (z as f32 + 0.5) * CELL[2],
            ]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rain(kind: u32, strength: f32) -> Precipitation {
        Precipitation {
            kind,
            strength,
            ..Default::default()
        }
    }

    #[test]
    fn whatever_falls_has_its_own_model() {
        let models = [1, 2, 3, 4, 5, 6].map(|kind| rain(kind, 0.02).model());
        assert_eq!(
            models,
            [
                Some(0x0046_C1BA),
                Some(0x00F4_CA97),
                Some(0x00B8_63FB),
                Some(0x00B8_63FB),
                Some(0x0088_6989),
                Some(0x00BE_8014)
            ]
        );
        for dry in [
            rain(0, 1.),
            rain(7, 1.),
            rain(1, 0.),
            rain(3, 0.01),
            rain(1, f32::NAN),
        ] {
            assert_eq!(dry.model(), None, "{dry:?}");
        }
    }

    #[test]
    fn only_a_snowstorm_fills_a_cell_five_times() {
        let layers = [0, 1, 2, 3, 4, 5, 6].map(|kind| rain(kind, 1.).layers());
        assert_eq!(layers, [1, 1, 1, 1, 5, 1, 1]);
    }

    #[test]
    fn a_weaker_rain_is_thinner() {
        assert_eq!(rain(1, 1.).thinning(), 1.);
        assert_eq!(rain(1, 7.).thinning(), 1.);
        assert!((rain(1, 0.5).thinning() - 1. / 0.51).abs() < 1e-6);
        assert_eq!(rain(1, 0.0005).thinning(), 51.);
    }

    #[test]
    fn the_cell_of_the_camera_is_drawn_even_out_of_view_and_underground() {
        let mut cells = Cells::default();
        let places: Vec<_> = cells.update([-1., 8., 21.], 100., |_| false).collect();
        assert_eq!(places, [[-5., 7.5, 25.]]);
    }

    #[test]
    fn cells_fill_the_box_of_the_view_from_below() {
        let mut cells = Cells::default();
        // The view holds the cells ahead of the camera (negative Z) and its own layer.
        let ahead = |[low, high]: [[f32; 3]; 2]| high[2] <= 10. && low[1] >= 0.;
        let places: Vec<_> = cells.update([5., 3., 5.], 0., ahead).collect();
        assert_eq!(places.len(), CELLS);
        assert_eq!(places[0], [5., 0., 5.]);
        // Three columns by two rows on the ground layer come before the upper layer.
        assert_eq!(places.iter().filter(|place| place[1] == 0.).count(), 6);
        assert!(places.iter().all(|place| place[2] <= 5.));
    }

    #[test]
    fn a_layer_below_the_ground_is_left_out() {
        let mut cells = Cells::default();
        let places: Vec<_> = cells.update([5., 8., 5.], 7.6, |_| true).collect();
        assert!(places.iter().all(|place| place[1] >= 7.5), "{places:?}");
    }

    #[test]
    fn a_turning_camera_keeps_the_cells_it_still_wants() {
        let mut cells = Cells::default();
        let eye = [5., 3., 5.];
        let before: Vec<_> = cells.update(eye, 0., |[_, high]| high[2] <= 10.).collect();
        let after: Vec<_> = cells.update(eye, 0., |_| true).collect();
        assert_eq!(before, after);
        let back: Vec<_> = cells.update(eye, 0., |[low, _]| low[2] >= 0.).collect();
        assert!(back.iter().all(|place| place[2] >= 5.));
        assert!(before.iter().any(|place| back.contains(place)));
    }
}
