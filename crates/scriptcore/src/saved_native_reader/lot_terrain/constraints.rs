//! Restrictions on changes to one interior vertex of a saved lot.

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    catalog_wall,
    lot::{
        self,
        floors::{self, FloorMask, FloorPatterns, HeightGrid},
    },
    types,
};
use std::{
    cell::{OnceCell, RefCell},
    collections::{BTreeMap, HashMap},
    rc::Rc,
};

use super::{bytes, objects::Objects};
use crate::{route_search::world_lot::LotView, save_handles::WALL_QUERY_GRAPH_GROUP};

/// An edge of the walls that starts and ends at the height of the ground or of
/// the foundation: its number, that floor and both ends.
type Edge = (u32, i32, [[f32; 2]; 2]);

/// What stands on a lot, read once for all the vertices of an edit and not
/// before a vertex asks for it: a wide brush asks for a hundred at each step.
pub(super) struct Built<'a> {
    package: &'a Package,
    id: u64,
    read: RefCell<HashMap<Tgi, Option<Rc<[u8]>>>>,
    view: OnceCell<Option<LotView>>,
    walls: OnceCell<Vec<Edge>>,
    attributes: OnceCell<BTreeMap<u32, lot::WallEdgeAttributes>>,
    keys: OnceCell<BTreeMap<u16, Tgi>>,
}

/// The value of the cell, which a failed read leaves empty.
fn once<T>(cell: &OnceCell<T>, read: impl FnOnce() -> Result<T>) -> Result<&T> {
    if let Some(value) = cell.get() {
        return Ok(value);
    }
    let value = read()?;
    Ok(cell.get_or_init(|| value))
}

impl<'a> Built<'a> {
    pub(super) fn new(package: &'a Package, id: u64) -> Self {
        Self {
            package,
            id,
            read: Default::default(),
            view: OnceCell::new(),
            walls: OnceCell::new(),
            attributes: OnceCell::new(),
            keys: OnceCell::new(),
        }
    }

    fn bytes(&self, key: Tgi) -> Result<Option<Rc<[u8]>>> {
        if let Some(data) = self.read.borrow().get(&key) {
            return Ok(data.clone());
        }
        let data = bytes(self.package, key)?.map(Rc::from);
        self.read.borrow_mut().insert(key, data.clone());
        Ok(data)
    }

    /// The product of a wall, which the lot or the game has.
    fn product(&self, key: Tgi) -> Result<Rc<[u8]>> {
        if let Some(data) = self.bytes(key)? {
            return Ok(data);
        }
        let vfs = crate::resources::player_vfs()?;
        let entry = vfs.get(&key).context("missing wall product")?;
        let data: Rc<[u8]> = vfs.read(&entry)?.into_owned().into();
        self.read.borrow_mut().insert(key, Some(data.clone()));
        Ok(data)
    }
}

fn cells([x, z]: [u32; 2]) -> [[i32; 2]; 4] {
    let [x, z] = [x as i32, z as i32];
    [[x - 1, z - 1], [x, z - 1], [x, z], [x - 1, z]]
}

fn covered(built: &Built<'_>, layer: u32, point: [u32; 2]) -> Result<bool> {
    let Some(patterns) = built.bytes(floors::floor_pattern_key(built.id))? else {
        return Ok(false);
    };
    let patterns = FloorPatterns::parse(&patterns)?;
    let masks = built.bytes(floors::floor_mask_key(built.id))?;
    let masks = masks.as_deref().map(FloorMask::parse).transpose()?;
    for tile in cells(point) {
        let mut patterned = false;
        for sector in 0..4 {
            patterned |= patterns
                .pattern(tile, layer, sector)
                .context("missing floor pattern")?
                != 0;
        }
        if patterned
            && masks
                .as_ref()
                .and_then(|m| m.sectors(tile, layer))
                .context("missing floor mask")?
                != 0
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn basement(
    built: &Built<'_>,
    grid: &HeightGrid<'_>,
    point: [u32; 2],
    layer: u32,
    height: f32,
) -> Result<bool> {
    let Some(mask) = built.bytes(floors::basement_mask_key(built.id))? else {
        return Ok(false);
    };
    let mask = FloorMask::parse_basement(&mask)?;
    // Basement layers count downwards from -1. Check every sector facing
    // any of the nine vertices around and including the edited one.
    for below in 0..layer {
        for x in point[0] - 1..=point[0] + 1 {
            for z in point[1] - 1..=point[1] + 1 {
                for (tile, sectors) in cells([x, z]).into_iter().zip([6, 3, 9, 12]) {
                    if mask.sectors(tile, below).is_some_and(|m| m & sectors != 0) {
                        let base = grid
                            .vertex(point, layer - 1 - below)
                            .context("missing basement height")?;
                        return Ok(height < base + 3.);
                    }
                }
            }
        }
    }
    Ok(false)
}

fn wall(
    built: &Built<'_>,
    grid: &HeightGrid<'_>,
    point: [u32; 2],
    layer: u32,
    height: f32,
) -> Result<bool> {
    let key = |type_id, group| Tgi {
        type_id,
        group,
        instance: built.id,
    };
    let walls = once(&built.walls, || {
        let data = built.bytes(key(types::LOT_WALL, WALL_QUERY_GRAPH_GROUP))?;
        let Some(data) = data else {
            return Ok(Vec::new());
        };
        let graph = lot::parse_walls(&data)?;
        let edges = graph.edges.iter().filter_map(|edge| {
            let [a, b] = edge.vertices.map(|index| &graph.vertices[&index]);
            let low = a.floor == b.floor && (-1..=0).contains(&a.floor);
            low.then_some((edge.id, a.floor, [a.position, b.position]))
        });
        Ok(edges.collect())
    })?;
    let at = point.map(|n| n as f32);
    let mut touching = walls
        .iter()
        .filter_map(|&(edge, floor, [a, b])| {
            if a == at {
                Some((edge, floor, b))
            } else if b == at {
                Some((edge, floor, a))
            } else {
                None
            }
        })
        .peekable();
    if touching.peek().is_none() {
        return Ok(false);
    }
    let attributes = once(&built.attributes, || {
        let data = built.bytes(key(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf))?;
        let data = data.context("missing wall attributes")?;
        Ok(lot::parse_wall_edge_attributes(&data)?)
    })?;
    let keys = once(&built.keys, || {
        let data = built.bytes(key(types::LOT_KEYS, 0))?;
        Ok(lot::parse_key_table(&data.context("missing wall keys")?)?.keys)
    })?;
    for (edge, floor, other) in touching {
        let Some(&key) = attributes.get(&edge).and_then(|a| keys.get(&a.metadata)) else {
            continue;
        };
        if key.type_id != catalog_wall::TYPE {
            continue;
        }
        let product = catalog_wall::parse(&built.product(key)?)?;
        if floor == 0 {
            if product.flags & 8 != 0 {
                return Ok(true);
            }
            if product.field_8c == 1 {
                let distance = (at[0] - other[0]).hypot(at[1] - other[1]);
                let other_y = grid
                    .height(other, layer)
                    .context("missing wall endpoint height")? as f32;
                if (height - other_y).abs() > distance * 3_f32.sqrt() {
                    return Ok(true);
                }
            }
        } else if product.flags & 16 != 0
            && !matches!(key.instance, catalog_wall::POOL | catalog_wall::FOUNTAIN)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the edit leaves the vertex where it is. Such an edit is admitted
/// whatever stands there.
fn unchanged(old: f32, height: f32) -> bool {
    (old - height).abs() <= 1. / 65536.
}

pub(super) fn allowed(
    built: &Built<'_>,
    grid: &HeightGrid<'_>,
    point: [u32; 2],
    layer: u32,
    [old, height]: [f32; 2],
    objects: &Objects,
) -> Result<bool> {
    ensure!(old.is_finite(), "invalid saved ground vertex");
    if unchanged(old, height) {
        return Ok(true);
    }
    if !(-30. ..=30.).contains(&height) || covered(built, layer, point)? {
        return Ok(false);
    }
    if layer != 0 {
        let lot = once(&built.view, || Ok(LotView::read(built.package, built.id)))?;
        let lot = lot.as_ref().context("missing lot foundation data")?;
        for tile in cells(point) {
            if matches!(
                lot.foundation_kind(tile, -1)
                    .ok()
                    .context("invalid foundation")?,
                Some(3 | 6)
            ) {
                return Ok(false);
            }
        }
        if height < old && basement(built, grid, point, layer, height)? {
            return Ok(false);
        }
    }
    // A raised corner may require clearance on successive upper storeys.
    let mut target = height;
    for above in layer + 1..grid.dimensions()[2] {
        target += 0.1875;
        let next = grid
            .vertex(point, above)
            .context("missing floor above vertex")?;
        if target - 0.046875 < next || (target - next).abs() <= 1. / 65536. {
            break;
        }
        if covered(built, above, point)? {
            return Ok(false);
        }
    }
    Ok(!wall(built, grid, point, layer, height)? && !objects.refuse(point))
}
