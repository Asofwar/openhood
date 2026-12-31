//! A lot has the streams of its levels from the lowest one up. A pool or a
//! basement under the lowest level needs one more layer at the bottom of each.

use anyhow::ensure;

use super::{bytes, lot, types, Arc, Context, Result, Stream, Tgi, Workspace, READERS};
use crate::route_search::height::foundation::deck_bytes;
use lot::floors;

/// The original digs no deeper, and under a houseboat only one level.
const DEEPEST: i32 = -4;
const DEEPEST_OF_A_BOAT: i32 = -1;

/// The floors of two levels that nothing was built between.
const STOREY: f32 = 3.;

/// One bit for each tile, whose use is unknown.
const TILE_BITS: Tgi = Tgi {
    type_id: 0x060e_1826,
    group: 0x000e_3277,
    instance: 0,
};

/// What the layers of the streams of a lot are counted by.
#[derive(Clone, Copy)]
pub(super) struct Frame {
    pub(super) size: [u32; 2],
    pub(super) levels: [i32; 2],
    pub(super) version: u16,
}

/// The levels that an edit adds below a lot.
#[derive(Clone, Copy)]
pub(super) struct Added {
    before: Frame,
    pub(super) count: u32,
}

impl Added {
    /// Brings a stream from before the edit to the layers after it.
    pub(super) fn lower(&self, key: Tgi, mut data: Vec<u8>) -> Result<Vec<u8>> {
        if key.type_id == types::LDES || !Frame::has_levels(key) {
            return Ok(data);
        }
        let mut frame = self.before;
        for _ in 0..self.count {
            data = frame.lower(key, data)?;
            frame.levels[0] -= 1;
        }
        Ok(data)
    }
}

fn word(data: &[u8], at: usize) -> Result<u32> {
    let word = data.get(at..).and_then(|rest| rest.first_chunk());
    Ok(u32::from_le_bytes(*word.context("short lot stream")?))
}

fn heights_of(plane: &[u8]) -> impl Iterator<Item = f32> + '_ {
    let values = plane.chunks_exact(4);
    values.map(|v| f32::from_le_bytes([v[0], v[1], v[2], v[3]]))
}

fn put(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// The bytes of a tile without a floor, a deck or a room, and whether the grid
/// has a row more than tiles. The heights follow from the level above.
fn empty_tile(group: u32) -> Option<(bool, &'static [u8])> {
    Some(match group {
        // Rooms, by each of the four definitions.
        0x002e_7b0e | 0x002e_7cf0 | 0x002e_7cf1 | 0x002e_7cf3 => (false, &[0; 8]),
        // Floor coverings and those of the ceilings.
        0x0093_deb7 | 0x0081_53da => (true, &[0; 8]),
        // The sectors of the floor. The other half of the byte is unknown.
        0x0093_d6a5 => (false, &[0x0f]),
        0x0093_d6d6 => (false, &[0xff; 16]),
        // Unknown. An emptied lot has zeros too.
        0x00a6_d544 | 0x0081_53e1 => (false, &[0]),
        _ => return None,
    })
}

impl Frame {
    fn count(&self) -> Result<u32> {
        let [low, high] = self.levels.map(i64::from);
        Ok(u32::try_from(high - low + 1)?)
    }

    /// Whether a stream of the lot has layers or names its levels.
    fn has_levels(key: Tgi) -> bool {
        matches!(key.type_id, types::LDES | types::LOT_GRID | types::LOT_WALL)
            || (key.type_id, key.group) == (TILE_BITS.type_id, TILE_BITS.group)
    }

    /// The stream of the lot with an empty level below the lowest one.
    fn lower(&self, key: Tgi, mut data: Vec<u8>) -> Result<Vec<u8>> {
        let count = self.count()?;
        if key.type_id == types::LOT_WALL {
            let [low, stored] = [word(&data, 4)?, word(&data, 16)?];
            ensure!(
                (low as i32, stored) == (self.levels[0], count),
                "levels of the wall graph {key}"
            );
            put(&mut data, 4, low.wrapping_sub(1));
            put(&mut data, 16, count + 1);
            return Ok(data);
        }
        if key == floors::deck_foundation_key(key.instance) {
            data = deck_bytes(data.into(), self.size, self.levels, self.version)?.into_owned();
        }
        let [version, width, depth, stored] = [
            word(&data, 0)?,
            word(&data, 4)?,
            word(&data, 8)?,
            word(&data, 12)?,
        ];
        ensure!(version == 1, "version of the grid {key}");
        let tiles = width as usize * depth as usize;
        if key == floors::basement_mask_key(key.instance) {
            // Its layers go down from the level under the ground.
            let basements = u32::try_from(-i64::from(self.levels[0]))?;
            if stored == basements {
                ensure!([width, depth] == self.size, "size of the basement mask");
                data.resize(data.len() + tiles, 0);
                put(&mut data, 12, stored + 1);
            }
            return Ok(data);
        }
        if key.group == 0x00c0_a9f3 {
            // It has nothing but the header, whose count is often outdated.
            ensure!(data.len() == 16, "contents of the grid {key}");
            if stored == count {
                put(&mut data, 12, stored + 1);
            }
            return Ok(data);
        }
        let heights = key == floors::height_grid_key(key.instance);
        let bits = key.type_id == TILE_BITS.type_id;
        let (vertices, tile): (bool, &[u8]) = if heights {
            (true, &[0; 4])
        } else if bits {
            (false, &[])
        } else {
            empty_tile(key.group).with_context(|| format!("unknown levels in {key}"))?
        };
        let plane = if bits {
            tiles.div_ceil(8)
        } else {
            tiles * tile.len()
        };
        ensure!(
            [width, depth] == self.size.map(|n| n + u32::from(vertices))
                && stored == count
                && data.len() == 16 + plane * count as usize,
            "size of the grid {key}"
        );
        let layer = if heights {
            let above = heights_of(&data[16..16 + plane]);
            above.flat_map(|n| (n - STOREY).to_le_bytes()).collect()
        } else if bits {
            vec![0; plane]
        } else {
            tile.repeat(tiles)
        };
        data.splice(16..16, layer);
        put(&mut data, 12, count + 1);
        Ok(data)
    }
}

impl Workspace {
    /// Adds levels to the lot until it has `level`. They reach the lot with
    /// the rest of the edit. An edit that changes nothing else adds none, unless
    /// it is a basement.
    /// The lot is as it was after a refusal.
    pub(in crate::saved_native_reader::tool_edit) fn dig_to(&mut self, level: i32) -> Result<()> {
        if level >= self.levels[0] {
            return Ok(());
        }
        let deepest = if self.houseboat {
            DEEPEST_OF_A_BOAT
        } else {
            DEEPEST
        };
        ensure!(level >= deepest, "no lot has level {level}");
        let (mut package, mut streams) = (self.package.clone(), self.streams.clone());
        let mut frame = Frame {
            size: self.size,
            levels: self.levels,
            version: self.version,
        };
        let before = self.added.map_or(frame, |added| added.before);
        let elevations = floors::height_grid_key(self.lot);
        while level < frame.levels[0] {
            let heights = bytes(&package, elevations)?.context("missing elevations")?;
            let heights = frame.lower(elevations, heights)?;
            let [width, depth] = frame.size.map(|n| n as usize + 1);
            let lowest = heights_of(&heights[16..16 + 4 * width * depth]).fold(f32::MAX, f32::min);
            let mut next = Vec::new();
            for entry in package.entries() {
                let key = entry.tgi;
                if key.instance != self.lot || !entry.has_stream() || !Frame::has_levels(key) {
                    continue;
                }
                let data = package.read(entry)?.into_owned();
                let data = if key.type_id == types::LDES {
                    lot::description_with_level_below(&data, lowest)?
                } else {
                    frame.lower(key, data)?
                };
                next.push((key, Some(data)));
            }
            package = Arc::new(package.with_overlay(next)?);
            for (&key, data) in streams
                .iter_mut()
                .filter(|(key, _)| Frame::has_levels(**key))
            {
                *data = frame.lower(key, std::mem::take(data))?;
            }
            frame.levels[0] -= 1;
        }
        self.heights = bytes(&package, elevations)?.context("missing elevations")?;
        (self.package, self.streams, self.levels) = (package, streams, frame.levels);
        self.added = Some(Added {
            before,
            count: u32::try_from(before.levels[0] - level)?,
        });
        Ok(())
    }

    /// Logs once for each lot that `tool` found no level under it.
    pub(in crate::saved_native_reader::tool_edit) fn log_dry(
        &self,
        tool: &'static str,
        level: i32,
        error: &anyhow::Error,
    ) -> Result<()> {
        let mut readers = READERS.lock().map_err(|_| anyhow::anyhow!("no reader"))?;
        let reader = readers.active.as_mut().context("no reader")?;
        if reader.dry_lots.insert((self.lot, tool)) {
            let lot = self.lot;
            eprintln!("{tool}: lot {lot:016X} gets no level {level}: {error:#}");
        }
        Ok(())
    }

    /// The new levels as streams of the edit, besides those that it changed.
    pub(super) fn level_streams(&self) -> Result<Vec<Stream>> {
        if self.added.is_none() {
            return Ok(Vec::new());
        }
        let entries = self.base.entries().iter();
        let own = entries.filter(|entry| {
            entry.tgi.instance == self.lot && entry.has_stream() && Frame::has_levels(entry.tgi)
        });
        let mut streams = Vec::new();
        for entry in own {
            let before = self.base.read(entry)?.into_owned();
            let after = bytes(&self.package, entry.tgi)?.context("missing level")?;
            if before != after {
                streams.push(Stream {
                    key: entry.tgi,
                    before: Some(before),
                    after,
                });
            }
        }
        Ok(streams)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(type_id: u32, group: u32) -> Tgi {
        Tgi {
            type_id,
            group,
            instance: 7,
        }
    }

    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn a_new_level_is_empty_and_the_others_stay_as_they_are() {
        let frame = Frame {
            size: [1, 2],
            levels: [0, 1],
            version: 69,
        };
        let grid = |stride: usize, vertices: u32| {
            let [width, depth] = [1 + vertices, 2 + vertices];
            let mut data = words(&[1, width, depth, 2]);
            data.resize(16 + 2 * (width * depth) as usize * stride, 0x40);
            data
        };
        for (group, stride, vertices, empty) in [
            (0x002e_7b0e, 8, 0, 0),
            (0x0093_deb7, 8, 1, 0),
            (0x0093_d6a5, 1, 0, 0x0f),
            (0x0093_d6d6, 16, 0, 0xff),
        ] {
            let (key, old) = (key(types::LOT_GRID, group), grid(stride, vertices));
            let new = frame.lower(key, old.clone()).unwrap();
            let plane = (old.len() - 16) / 2;
            assert_eq!(new[12..16], 3_u32.to_le_bytes());
            assert_eq!(new[16..16 + plane], vec![empty; plane]);
            assert_eq!(new[16 + plane..], old[16..]);
            assert!(frame.lower(key, old[..old.len() - 1].to_vec()).is_err());
        }

        let mut heights = words(&[1, 2, 3, 2]);
        heights.extend((0..12).flat_map(|n| (n as f32).to_le_bytes()));
        let new = frame
            .lower(floors::height_grid_key(7), heights.clone())
            .unwrap();
        let below: Vec<_> = heights_of(&new[16..40]).collect();
        assert_eq!(below, [-3., -2., -1., 0., 1., 2.]);
        assert_eq!(new[40..], heights[16..]);

        // The layers of the basement mask go down from the ground.
        let mask = floors::basement_mask_key(7);
        let one = frame.lower(mask, words(&[1, 1, 2, 0])).unwrap();
        assert_eq!(one, [words(&[1, 1, 2, 1]), vec![0; 2]].concat());

        let graph = words(&[1, 0, 2, 3, 2, 0, 0, 0, 1, 0, 0]);
        let new = frame.lower(key(types::LOT_WALL, 0), graph.clone()).unwrap();
        assert_eq!(new[4..8], (-1_i32).to_le_bytes());
        assert_eq!(new[16..20], 3_u32.to_le_bytes());
        assert_eq!((&new[8..16], &new[20..]), (&graph[8..16], &graph[20..]));

        // Nobody knows what an empty level of another grid holds.
        let unknown = key(types::LOT_GRID, 0x0033_3e35);
        assert!(frame.lower(unknown, grid(1, 0)).is_err());
    }
}
