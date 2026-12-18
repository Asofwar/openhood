//! Sector surface facts read by the own-area placement test.
//!
//! See `docs/scriptcore/WorldPlacement.md`, section «Собственные области объекта».

use super::{LotPoint, LotView, Unsupported};

/// One triangle of a lot tile at one level.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AreaSector {
    /// Floor pattern of the sector; zero means no painted floor.
    pub(crate) finish: u16,
    /// Whole-tile foundation kind at the sector's level.
    pub(crate) kind: Option<u32>,
    /// Foundation kind of this single sector at its level.
    pub(crate) sector_kind: Option<u32>,
    /// A pool or a pond-like foundation one level below covers the sector.
    pub(crate) pool_below: bool,
    /// The same test on the sector's own level.
    pub(crate) pool_here: bool,
    /// Lot water stands above the ground at an edge vertex.
    pub(crate) pond: bool,
    /// Sea level stands above the ground at an edge vertex.
    pub(crate) sea: bool,
    /// The houseboat border ring excludes the tile from terrain.
    pub(crate) outside_ring: bool,
}

fn pool(kind: Option<u32>) -> bool {
    matches!(kind, Some(3 | 6))
}

impl LotView {
    /// Facts about sector `sector` (bit `1 << sector`) of a tile inside the lot.
    /// `sea` is the world sea height; the lot compares it in its own frame.
    pub(crate) fn area_sector(
        &self,
        tile: [i32; 2],
        level: i32,
        sector: usize,
        sea: f32,
    ) -> Result<AreaSector, Unsupported> {
        let [x, z] = tile;
        if !(0..self.width as i32).contains(&x) || !(0..self.depth as i32).contains(&z) {
            return Err(Unsupported);
        }
        let mask = 1u8 << sector;
        let sea = sea - self.origin[1];
        let below = level.wrapping_sub(1);
        let kind = self.foundation_kind(tile, level)?;
        let pool_below =
            pool(self.foundation_kind(tile, below)?) && self.pool_shape_at(tile, below, mask)?;
        let pool_here = pool(kind) && self.pool_shape_at(tile, level, mask)?;
        let finish = if self.layer(level).is_some() {
            self.floor_finish(tile, level, sector)?
        } else {
            0
        };
        let [x, z] = [x as f32, z as f32];
        let edge = [
            [[x, z], [x + 1., z]],
            [[x + 1., z], [x + 1., z + 1.]],
            [[x + 1., z + 1.], [x, z + 1.]],
            [[x, z + 1.], [x, z]],
        ][sector];
        let mut pond = false;
        let mut dry = true;
        if level == 0 {
            for [vx, vz] in edge {
                let point = LotPoint {
                    x: vx,
                    y: 0.,
                    z: vz,
                };
                let ground = self.floor(point, 0)? as f32;
                if self
                    .water_at(point)?
                    .is_some_and(|water| ground < water as f32)
                {
                    pond = true;
                }
                // An undefined height counts as water.
                if !(ground >= sea) {
                    dry = false;
                }
            }
        }
        let [w, d] = [self.width as i32, self.depth as i32];
        Ok(AreaSector {
            finish,
            kind,
            sector_kind: self.deck.sector_material(tile, level, mask, false)?,
            pool_below,
            pool_here,
            pond,
            sea: level == 0 && !dry,
            outside_ring: self.houseboat
                && !((1..w - 1).contains(&tile[0]) && (1..d - 1).contains(&tile[1])),
        })
    }
}
