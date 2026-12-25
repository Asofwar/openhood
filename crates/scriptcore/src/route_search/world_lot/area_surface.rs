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
    /// The whole sector lies in a pool of its own level or of the one below.
    pub(crate) in_pool: bool,
    /// Lot water stands above the ground at an edge vertex.
    pub(crate) pond: bool,
    /// Sea level stands above the ground at an edge vertex. A diving lot has
    /// the sea on the level above the ground too.
    pub(crate) sea: bool,
    /// The sea is at least 0.75 m deep at an edge vertex.
    pub(crate) deep: bool,
    /// The houseboat border ring excludes the tile from terrain.
    pub(crate) outside_ring: bool,
}

fn pool(kind: Option<u32>) -> bool {
    matches!(kind, Some(3 | 6))
}

/// The two vertices of a sector on the outline of its tile.
fn outer_edge([x, z]: [i32; 2], sector: usize) -> [[i32; 2]; 2] {
    [
        [[x, z], [x + 1, z]],
        [[x + 1, z], [x + 1, z + 1]],
        [[x + 1, z + 1], [x, z + 1]],
        [[x, z + 1], [x, z]],
    ][sector]
}

impl LotView {
    /// Whether the floor of one sector is flat enough for an object that
    /// stands on it: its outer edge and the tile centre stay within 5 cm.
    pub(crate) fn flat_sector(
        &self,
        tile: [i32; 2],
        level: i32,
        sector: usize,
    ) -> Result<bool, Unsupported> {
        const STEP: f64 = 0.05_f32 as f64;
        let grid = self.floor_grid()?;
        let layer = self.layer(level).ok_or(Unsupported)?;
        let height = |[x, z]: [i32; 2]| {
            let (Ok(x), Ok(z)) = (u32::try_from(x), u32::try_from(z)) else {
                return Err(Unsupported);
            };
            let height = grid.vertex([x, z], layer).ok_or(Unsupported)?;
            Ok(f64::from(height))
        };
        let [near, far] = outer_edge(tile, sector);
        let [near, far] = [height(near)?, height(far)?];
        let [x, z] = tile.map(|v| v as f32 + 0.5);
        let centre = self.floor(LotPoint { x, y: 0., z }, level)?;
        Ok((far - near).abs() <= STEP && (near - centre).abs() <= STEP)
    }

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
        const DEEP: f32 = 0.75;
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
        let edge = outer_edge(tile, sector).map(|v| v.map(|n| n as f32));
        let [mut pond, mut wet, mut deep] = [false; 3];
        if level == 0 || (level == 1 && self.special) {
            for [vx, vz] in edge {
                let point = LotPoint {
                    x: vx,
                    y: 0.,
                    z: vz,
                };
                let ground = self.floor(point, 0)? as f32;
                // An undefined height counts as water.
                wet |= !(ground >= sea);
                if level != 0 {
                    continue;
                }
                deep |= ground <= sea - DEEP;
                pond |= self
                    .water_at(point)?
                    .is_some_and(|water| ground < water as f32);
            }
        }
        let [w, d] = [self.width as i32, self.depth as i32];
        Ok(AreaSector {
            finish,
            kind,
            sector_kind: self.deck.sector_material(tile, level, mask, false)?,
            pool_below,
            pool_here,
            in_pool: self.pool_covers_sector(tile, level, mask)?
                || self.pool_covers_sector(tile, level.wrapping_add(1), mask)?,
            pond,
            sea: wet,
            deep,
            outside_ring: self.houseboat
                && !((1..w - 1).contains(&tile[0]) && (1..d - 1).contains(&tile[1])),
        })
    }
}
