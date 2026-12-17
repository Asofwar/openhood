//! Build/buy grid subsets use definition 2. A public marker changes only the
//! selection of floor sectors in the editor. It never hides room lighting.
use super::{lot_state, Reader};
use crate::route_search::world_lot::LotView;
use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::lot::rooms;
use oh_world::lot_weather::GridCell;
use std::{
    collections::BTreeSet,
    sync::{Arc, Weak},
};

#[derive(Default)]
pub(super) struct Cache {
    package: Weak<Package>,
    level: i32,
    restricted: bool,
    public: BTreeSet<i16>,
    cells: Vec<GridCell>,
}

pub(super) fn visible(
    reader: &mut Reader,
    package: &Arc<Package>,
    id: u64,
    level: i32,
) -> Result<Vec<GridCell>> {
    let restricted = lot_state::modes::floor_removal_restricted(reader, package, id)?;
    let empty = BTreeSet::new();
    let public = reader.room_markers.rooms(3, id).unwrap_or(&empty);
    let current = Arc::downgrade(package);
    let cached = &mut reader.lot_state.entry(id).or_default().weather.grid;
    if cached.level != level
        || cached.restricted != restricted
        || cached.public != *public
        || !current.ptr_eq(&cached.package)
    {
        *cached = Cache {
            package: current,
            level,
            restricted,
            public: public.clone(),
            cells: build(package, id, level, restricted.then_some(public))?,
        };
    }
    Ok(cached.cells.clone())
}

fn visible_sector(public: &BTreeSet<i16>, room: i16, connected_above: Option<i16>) -> bool {
    let private = |id: i16| id != 0 && !public.contains(&id);
    private(room) && connected_above.map_or(true, private)
}

fn build(
    package: &Package,
    id: u64,
    level: i32,
    restricted: Option<&BTreeSet<i16>>,
) -> Result<Vec<GridCell>> {
    let view = LotView::read(package, id).context("missing editor lot")?;
    let Some(layer) = view.layer(level) else {
        return Ok(Vec::new());
    };
    let [width, depth, layers] = view
        .grid_dimensions()
        .ok()
        .context("invalid editor lot size")?;
    ensure!(width <= 64 && depth <= 64, "lot exceeds editor grid");
    let heights = view.floor_grid().ok().context("missing editor floor")?;
    let key = rooms::definition_key(id, 2);
    let bytes = restricted
        .map(|_| {
            let entry = package
                .entries()
                .iter()
                .find(|entry| entry.tgi == key)
                .context("missing editor rooms")?;
            Ok::<_, anyhow::Error>(package.read(entry)?)
        })
        .transpose()?;
    let grid = bytes.as_deref().map(rooms::parse).transpose()?;
    ensure!(
        grid.as_ref()
            .map_or(true, |rooms| rooms.dimensions() == [width, depth, layers]),
        "incompatible editor rooms"
    );
    let mut cells = Vec::new();
    for x in 0..width {
        for z in 0..depth {
            let tile = [x as i32, z as i32];
            let mut sectors = 0;
            for sector in 0..4 {
                let bit = 1 << sector;
                let floor = view
                    .floor_in_sectors(tile, level, bit)
                    .ok()
                    .context("bad grid sector")?;
                if let (Some(grid), Some(public)) = (&grid, restricted) {
                    let room = grid
                        .room_in_sector(tile, layer, sector)
                        .context("missing grid sector")?;
                    let above = if !floor {
                        grid.room_in_sector(tile, layer + 1, sector)
                    } else {
                        None
                    };
                    if !visible_sector(public, room, above) {
                        continue;
                    }
                }
                if floor || level == 0 {
                    sectors |= bit;
                }
            }
            if sectors != 0 {
                let mut corners = [0.; 4];
                for (h, [dx, dz]) in corners.iter_mut().zip([[0, 0], [0, 1], [1, 1], [1, 0]]) {
                    *h = heights
                        .vertex([x + dx, z + dz], layer)
                        .context("missing editor grid corner")?;
                }
                cells.push(GridCell {
                    cell: [x as u8, z as u8],
                    sectors,
                    heights: corners,
                });
            }
        }
    }
    Ok(cells)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_and_connected_outdoor_sectors_are_excluded_only_in_restricted_mode() {
        let common = BTreeSet::from([2, -7]);
        assert!(!visible_sector(&common, 0, None));
        assert!(!visible_sector(&common, -7, None));
        assert!(!visible_sector(&common, 2, None));
        assert!(!visible_sector(&common, 4, Some(0)));
        assert!(!visible_sector(&common, 4, Some(2)));
        assert!(visible_sector(&common, 4, None));
        assert!(visible_sector(&common, 4, Some(3)));
    }
}
