//! Hides a modular flight or brings it back, as the tomb scripts ask.
//!
//! The original keeps the state in the flight's lot table and closes or opens
//! the floor above the flight with it. The scripts settle the passages and
//! the footprint of the flight themselves.

use super::{
    bytes, ensure, lot,
    stairs::{axes, tail_offset},
    Context, Reader, Result, Workspace,
};
use crate::save_resource_scope;
use anyhow::bail;
use lot::{floors, ModularStairGroup as Group, ModularStairPlacement as Flight};

/// Runs of this many tiles have an opening of their own size in the floor.
const OPENING: f32 = 4.;
const ALL_SECTORS: u8 = 15;

/// Shows or hides the flight of `owner`. A flight without a record in the
/// lot's table has nothing to change, whatever object names it.
pub(in crate::saved_native_reader) fn change(
    reader: &mut Reader,
    lot: u64,
    owner: u64,
    hide: bool,
) -> Result<()> {
    let package = save_resource_scope::active_package()?.context("no mounted world")?;
    let key = lot::companion_key(
        oh_dbpf::Tgi {
            type_id: 0,
            group: 0,
            instance: lot,
        },
        lot::MODULAR_STAIRS_TYPE,
    );
    let Some(raw) = bytes(&package, key)? else {
        return Ok(());
    };
    let groups = lot::parse_modular_stair_groups(&raw)?;
    let mut own = groups.iter().filter(|group| group.placement.owner == owner);
    let Some(mut flight) = own.next().map(|group| group.placement) else {
        return Ok(());
    };
    ensure!(own.next().is_none(), "two flights of one object");
    if flight.change_state_is_noop(hide) {
        return Ok(());
    }
    let table = with_state(&groups, &raw, flight.id, hide)?;
    let routing = reader.routing.as_ref().context("no lots")?;
    let plot = *routing
        .lots
        .iter()
        .find(|plot| plot.id() == lot)
        .context("missing lot transform")?;
    let mut work = Workspace::over(package, plot)?;
    work.streams.insert(key, table);
    work.support(flight, hide)?;
    if let Some(change) = work.finish()? {
        change.apply(reader, true)?;
    }
    flight.state = hide.then_some(true);
    if let Some(routing) = &mut reader.routing {
        routing.edit_stair(lot, flight, true);
    }
    Ok(())
}

/// The lot's stair table with one hidden flight more or less.
fn with_state(groups: &[Group], table: &[u8], id: u32, hide: bool) -> Result<Vec<u8>> {
    let version = u32::from_le_bytes(table[..4].try_into()?);
    ensure!(version >= 4, "stair table version {version} has no states");
    let (head, tail) = table.split_at(tail_offset(groups, table)?);
    // Before version 6 a row says by itself that the flight is hidden.
    let size = if version >= 6 { 5 } else { 4 };
    let rows = tail.get(4..).context("no stair states")?;
    let others = rows
        .chunks_exact(size)
        .filter(|row| row[..4] != id.to_le_bytes());
    let mut rows = others.collect::<Vec<_>>().concat();
    if hide {
        rows.extend(id.to_le_bytes());
        rows.extend((version >= 6).then_some(1));
    }
    let count = u32::try_from(rows.len() / size)?;
    Ok([head, &count.to_le_bytes(), &rows].concat())
}

/// Tiles between two corners, which are rounded to the grid.
fn tiles(a: [f32; 2], b: [f32; 2]) -> Vec<[i32; 2]> {
    let side = |axis: usize| {
        let ends = [a[axis].min(b[axis]), a[axis].max(b[axis])];
        let [low, high] = ends.map(|n| n.round_ties_even() as i32);
        low..high
    };
    let rows = side(0).map(|x| side(1).map(move |z| [x, z]));
    rows.flatten().collect()
}

/// The floors a flight into a basement goes through, whatever its run: the
/// ground before its foot, and the first storey behind its head.
fn basement_strips(flight: Flight, down: [f32; 2]) -> Result<Vec<(i32, Vec<[i32; 2]>)>> {
    let Flight { from, to, .. } = flight;
    if from.level < 0 || to.level >= 0 {
        return Ok(Vec::new());
    }
    ensure!(
        from.level <= 1,
        "a basement flight from storey {}",
        from.level
    );
    let ends = [[from.x, from.z], [to.x, to.z]];
    // A strip keeps the width of the flight.
    let along = |end: usize, distance: f32| {
        std::array::from_fn(|axis| {
            if down[axis] == 0. {
                ends[1 - end][axis]
            } else {
                ends[end][axis] + distance * down[axis]
            }
        })
    };
    let ground = tiles(along(1, -OPENING), ends[1]);
    let storey = tiles(ends[0], along(0, OPENING));
    let strips = [(0, ground), (1, storey)];
    Ok(strips
        .into_iter()
        .filter(|&(level, _)| level <= from.level)
        .collect())
}

impl Workspace {
    /// Closes the floor over a hidden flight, or opens it again.
    fn support(&mut self, flight: Flight, hide: bool) -> Result<()> {
        let Flight { from, to, .. } = flight;
        let [_, down] = axes(flight.orientation).context("invalid flight orientation")?;
        let run = (to.x - from.x) * down[0] + (to.z - from.z) * down[1];
        let ends = [[from.x, from.z], [to.x, to.z]];
        if run == OPENING && i64::from(from.level) == i64::from(to.level) + 1 {
            let opening = tiles(ends[0], ends[1]);
            if hide && !self.any_styled(&opening, from.level)? {
                bail!("a floor without a finish over the flight");
            }
            self.set_support(&opening, from.level, hide)?;
        }
        for (level, strip) in basement_strips(flight, down)? {
            self.set_support(&strip, level, hide)?;
        }
        Ok(())
    }

    fn set_support(&mut self, tiles: &[[i32; 2]], level: i32, add: bool) -> Result<()> {
        let layer = self.layer(level)?;
        for tile in tiles {
            let at = [u32::try_from(tile[0])?, u32::try_from(tile[1])?];
            self.mask(at, layer, ALL_SECTORS, add)?;
        }
        Ok(())
    }

    /// Whether a sector of the tiles has a floor finish.
    fn any_styled(&mut self, tiles: &[[i32; 2]], level: i32) -> Result<bool> {
        let layer = self.layer(level)?;
        let palette = self.key(0x0553_ead4, 0x0093_d9d1);
        let palette = lot::parse_floor_finish_palette(
            &self.saved(palette)?.context("missing floor palette")?,
        )?;
        let keys = &self.keys;
        let styled = |finish: u16| {
            palette.get(&finish).is_some_and(|row| {
                let ordinal = row.key_ordinals[0];
                keys.iter()
                    .any(|(key, &index)| index == ordinal && key.instance != 0)
            })
        };
        let grid = self
            .saved(floors::floor_pattern_key(self.lot))?
            .context("missing floor patterns")?;
        let grid = lot::parse_floor_patterns(&grid)?;
        Ok(tiles.iter().any(|tile| {
            let [Ok(x), Ok(z)] = tile.map(u32::try_from) else {
                return false;
            };
            grid.sample(layer, x, z)
                .is_some_and(|sectors| sectors.into_iter().any(styled))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lot::ModularStairPoint as Point;

    /// A tomb of Egypt has flights from the first storey into the basement.
    /// The state of such a flight was refused.
    #[test]
    fn a_flight_from_the_first_storey_opens_both_floors() {
        let flight = |level| Flight {
            from: Point {
                x: 27.,
                z: 32.,
                level,
            },
            to: Point {
                x: 32.,
                z: 33.,
                level: -1,
            },
            id: 1,
            owner: 2,
            orientation: 0,
            state: None,
        };
        let row = |xs: std::ops::Range<i32>| xs.map(|x| [x, 32]).collect::<Vec<_>>();
        let ground = (0, row(28..32));
        let strips = |level| basement_strips(flight(level), [1., 0.]);
        assert_eq!(strips(0).unwrap(), std::slice::from_ref(&ground));
        assert_eq!(strips(1).unwrap(), [ground, (1, row(27..31))]);
        assert!(strips(-1).unwrap().is_empty());
        assert!(strips(2).is_err());
    }
}
