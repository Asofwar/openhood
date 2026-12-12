//! Tile-based room statistics. A floor finish covers one sector, while
//! puddles and damage belong to an entire tile, including a split tile.

use anyhow::{anyhow, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{lot, types};

use super::{resource, sectors, Lot, Tile};
use crate::route_search::world_lot::{LotPoint, LotView};

#[derive(Default)]
struct Counts {
    size: u32,
    covered: u32,
    carpet: u32,
    puddles: u32,
    burnt: u32,
}

impl Counts {
    fn encode(&self, flags: u32) -> [u8; 24] {
        let fraction = |n: u32| {
            if self.size == 0 {
                0
            } else {
                ((f64::from(n) / f64::from(self.size)) as f32).to_bits()
            }
        };
        let fields = [
            self.size,
            fraction(self.covered),
            fraction(self.carpet),
            self.puddles,
            self.burnt,
            flags,
        ];
        let mut bytes = [0; 24];
        for (out, n) in bytes.chunks_exact_mut(4).zip(fields) {
            out.copy_from_slice(&n.to_le_bytes());
        }
        bytes
    }
}

fn flags(lot: &Lot<'_>, view: &LotView, tile: Tile) -> Result<u32> {
    // Offset the centre towards every sector of the first tile.
    let delta = |plus, minus| {
        (f32::from(u8::from(tile.mask & plus != 0)) - f32::from(u8::from(tile.mask & minus != 0)))
            / 3.
    };
    let [x, z] = tile.xz.map(|i| i as f32 + 0.5);
    let point = LotPoint {
        x: x + delta(2, 8),
        y: 0.,
        z: z + delta(4, 1),
    };
    let grid = lot.grid(0)?;
    let standard = lot::rooms::parse(&grid)?
        .room([point.x, point.z], tile.layer)
        .context("missing standard room")?;
    let outside = standard == 0 || {
        let bytes = resource(lot.package, lot::rooms::classification_key(lot.id))?
            .context("missing exterior rooms")?;
        lot::room_grid::parse_index(&bytes)?
            .exterior
            .contains(&(standard as u16))
    };
    let level = lot.levels[0] + tile.layer as i32;
    let product = view
        .deck
        .sector_material(tile.xz, level, tile.mask, true)
        .map_err(|_| anyhow!("invalid deck"))?;
    let deck = matches!(
        (level, product),
        (0, Some(1 | 2 | 7..=9)) | (1.., Some(1 | 4))
    );
    let water = view
        .in_pool(point, level)
        .map_err(|_| anyhow!("invalid pool"))?;
    Ok(u32::from(outside) | (u32::from(deck) << 1) | (u32::from(water) << 2))
}

pub(super) fn read(lot: &Lot<'_>, room: i16, definition: i32) -> Result<[u8; 24]> {
    let bytes = lot.grid(definition)?;
    let grid = lot::room_grid::parse(&bytes)?;
    let [width, depth] = grid.size;
    let view = LotView::read(lot.package, lot.id).context("missing room lot")?;
    let state = |group| {
        resource(
            lot.package,
            Tgi {
                type_id: types::LOT_GRID,
                group,
                instance: lot.id,
            },
        )
    };
    let states = state(0x0033_3e35)?;
    let states = states.as_deref().map(lot::parse_floor_flags).transpose()?;
    let masks = state(0x0033_3e36)?;
    let masks = masks.as_deref().map(lot::PuddleMask::parse).transpose()?;
    let patterns = resource(lot.package, lot::floors::floor_pattern_key(lot.id))?;
    let patterns = patterns
        .as_deref()
        .map(lot::parse_floor_patterns)
        .transpose()?;
    let mut finishes = super::finishes::Palette::default();
    let mut counts = Counts::default();
    let mut first = None;
    for layer in 0..grid.levels {
        let level = lot.levels[0] + layer as i32;
        for z in 0..depth {
            for x in 0..width {
                let mask = sectors(
                    grid.cell(layer, x, z).context("incomplete room grid")?,
                    room,
                );
                if mask == 0 {
                    continue;
                }
                let xz = [x as i32, z as i32];
                first.get_or_insert(Tile { xz, mask, layer });
                let ids = match &patterns {
                    Some(p) => p.sample(layer, x, z).context("missing floor finishes")?,
                    None => [0; 4],
                };
                for (i, id) in ids.into_iter().enumerate() {
                    let sector = 1 << i;
                    if sector & mask == 0
                        || view
                            .pool_covers_sector(xz, level, sector)
                            .map_err(|_| anyhow!("invalid pool sector"))?
                    {
                        continue;
                    }
                    counts.size += 1;
                    if let Some(carpet) = finishes.carpet(lot, id)? {
                        counts.covered += 1;
                        counts.carpet += u32::from(carpet);
                    }
                }
                if let Some(states) = &states {
                    let state = states.sample(layer, x, z).context("missing floor state")?;
                    counts.burnt += u32::from(state & 2 != 0);
                    if state & 1 != 0 {
                        let wet = match &masks {
                            None => true,
                            Some(m) => m.sample(layer, x, z).context("missing puddle mask")? != 0,
                        };
                        counts.puddles += u32::from(wet);
                    }
                }
            }
        }
    }
    Ok(counts.encode(
        first
            .map(|tile| flags(lot, &view, tile))
            .transpose()?
            .unwrap_or_default(),
    ))
}
