//! Staged, keyed edits of the lot's structure. This keeps the graph, tile
//! grids and their key ordinals in one snapshot throughout undo and redo.

mod basement;
#[cfg(test)]
mod basement_tests;
mod floors;
mod levels;
#[cfg(test)]
mod outdoor_tests;
pub(in crate::saved_native_reader) mod platforms;
pub(in crate::saved_native_reader) mod pools;
mod posts;
pub(crate) mod price;
mod roof;
mod rooms;
pub(in crate::saved_native_reader) mod stair_state;
mod stairs;
mod walls;

use super::{Reader, READERS};
use crate::{
    route_search::height::foundation::deck_bytes,
    save_resource_scope,
    saved_native_reader::{
        display_level, motion, record_unimplemented_in,
        rooms::{exterior, features},
        routes::built_lots,
    },
    user_tools::funds,
};
use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, lot_routing::LotPlacement, types};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

fn bytes(package: &Package, key: Tgi) -> Result<Option<Vec<u8>>> {
    package
        .entries()
        .iter()
        .find(|item| item.tgi == key && item.has_stream())
        .map(|item| package.read(item).map(|data| data.into_owned()))
        .transpose()
        .map_err(Into::into)
}

struct Stream {
    key: Tgi,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
}

pub(super) struct Change {
    pub(super) lot: u64,
    roof_tool: bool,
    stair: Option<stairs::Path>,
    streams: Vec<Stream>,
    rooms: BTreeSet<i32>,
    added: Option<levels::Added>,
    basin: pools::Basin,
}

impl Change {
    pub(super) fn touches(&self, type_id: u32) -> bool {
        self.streams.iter().any(|item| item.key.type_id == type_id)
    }

    /// How many levels the lot gets below its lowest one.
    pub(super) fn added_levels(&self) -> u32 {
        self.added.map_or(0, |added| added.count)
    }

    pub(super) fn apply(&self, reader: &mut Reader, redo: bool) -> Result<()> {
        ensure!(
            reader.lot_ids.contains(&self.lot),
            "structure outside current world"
        );
        let package = save_resource_scope::active_package()?.context("missing lot package")?;
        let mut edited = BTreeSet::new();
        let mut data = Vec::with_capacity(self.streams.len());
        let mut roof = self.roof_tool.then_some(false);
        for item in &self.streams {
            let expected = if redo {
                item.before.as_deref()
            } else {
                Some(item.after.as_slice())
            };
            ensure!(
                bytes(&package, item.key)?.as_deref() == expected,
                "stale lot structure"
            );
            edited.insert(item.key);
            if item.key.type_id == types::LOT_ROOF {
                let previous = item.before.as_deref().map(lot::parse_roof).transpose()?;
                let previous_count = previous.map_or(0, |roof| roof.pieces.len());
                let next_count = lot::parse_roof(&item.after)?.pieces.len();
                let (from, to) = if redo {
                    (previous_count, next_count)
                } else {
                    (next_count, previous_count)
                };
                roof = Some(from != 0 && to == 0);
            }
            data.push((
                item.key,
                if redo {
                    Some(item.after.clone())
                } else {
                    item.before.clone()
                },
            ));
        }
        let next = package.with_overlay(data)?;
        save_resource_scope::install_lot(&package, next, &edited, || {
            if let Some(stair) = &self.stair {
                stair.update(reader, self.lot, redo)?;
            }
            Some(())
        })
        .context("concurrent lot edit")?;
        if self.added.is_some() {
            let by = self.added_levels() as i32;
            let by = if redo { by } else { -by };
            crate::design::swap::lift_tiles(self.lot, by);
            features::lower(reader, self.lot, by);
            if let Ok(Some(package)) = save_resource_scope::active_package() {
                display_level::follow_edit(&package, self.lot);
            }
        }
        if let Some(removed) = roof {
            crate::saved_native_reader::roofs::invalidate(reader, self.lot, removed);
        }
        built_lots::mark(reader, self.lot);
        reader.terrain_surfaces = Default::default();
        for &room in &self.rooms {
            reader.portal_edits.mark_room(self.lot, room);
        }
        reader.query_revision = reader.query_revision.wrapping_add(1);
        if self
            .streams
            .iter()
            .any(|item| item.key.type_id != types::LOT_ROOF)
        {
            // The edit itself is complete, so its undo stays valid.
            if let Err(error) = motion::refresh_rooms(reader, self.lot) {
                eprintln!("Cannot place the objects of an edited lot: {error:#}");
                record_unimplemented_in(reader, "OnObjectLotUpdate");
            }
        }
        Ok(())
    }

    /// The lot after the edit, which only the caller sees.
    pub(super) fn staged(&self, package: &Package) -> Result<Arc<Package>> {
        let edits = self.streams.iter();
        Ok(package
            .with_overlay(edits.map(|edit| (edit.key, Some(edit.after.clone()))))?
            .into())
    }

    pub(super) fn publish(&self, redo: bool) -> Result<()> {
        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow::anyhow!("reader unavailable"))?;
        self.apply(readers.active.as_mut().context("missing reader")?, redo)
    }
}

pub(crate) fn submit_roof(previous: &Arc<Package>, lot: u64, edits: Vec<(Tgi, Vec<u8>)>) -> bool {
    if !crate::user_tools::running()
        || super::lot() != Some(lot)
        || !super::play_mode().is_some_and(crate::user_tools::PlayMode::editor)
    {
        return false;
    }
    let mut changed = BTreeSet::new();
    let mut streams = Vec::new();
    for (key, after) in edits {
        if key.instance != lot || !changed.insert(key) {
            return false;
        }
        let Ok(before) = bytes(previous, key) else {
            return false;
        };
        if before.as_ref() != Some(&after) {
            streams.push(Stream { key, before, after });
        }
    }
    if streams.is_empty() {
        return false;
    }
    let change = Change {
        lot,
        roof_tool: true,
        stair: None,
        streams,
        rooms: BTreeSet::new(),
        added: None,
        basin: Default::default(),
    };
    // A whole roof only goes here. It returns money, so no family is too poor.
    let paid = funds::price(|cost| change.price(price::RETURNED, cost));
    super::history::structure(change, paid)
}

/// Edits one stream of a lot as a tool does.
#[cfg(test)]
pub(in crate::saved_native_reader) fn build(lot: u64, key: Tgi, after: Vec<u8>) -> Result<bool> {
    let package = save_resource_scope::active_package()?.context("missing lot package")?;
    let before = bytes(&package, key)?;
    let change = Change {
        lot,
        roof_tool: false,
        stair: None,
        streams: vec![Stream { key, before, after }],
        rooms: BTreeSet::new(),
        added: None,
        basin: Default::default(),
    };
    Ok(super::history::structure(change, 0.))
}

/// Brings the objects that the engine keeps for parts of the lot up to an
/// edit. `movable` asks the script whether an owner is out of use.
pub(super) fn settle_owners(lot: u64, movable: impl Fn(u64) -> bool) {
    crate::saved_native_reader::routes::deck_owners::settle(lot, movable);
}

/// Finishes the owners that a script used during the edit.
pub(crate) fn settle_busy_owners() {
    crate::saved_native_reader::routes::deck_owners::settle_busy(|owner| {
        crate::user_tools::events::world(25, owner, 0)
    });
}

/// Walls around one tile of a lot, of the kind that the nearest one has.
#[cfg(test)]
pub(in crate::saved_native_reader) fn wall_in(
    lot: u64,
    [x, z]: [i32; 2],
    level: i32,
) -> Result<()> {
    let mut work = Workspace::open(lot)?;
    let (.., product) = work.nearest_wall([x as f32 + 0.5, z as f32 + 0.5], level)?;
    let corners = [[x, z], [x + 1, z], [x + 1, z + 1], [x, z + 1], [x, z]];
    for pair in corners.windows(2) {
        work.wall(pair[0], pair[1], level, Some(product))?;
    }
    work.finish()?
        .context("the walls were there")?
        .publish(true)
}

/// One thing that a test builds or takes away.
#[cfg(test)]
#[derive(Clone, Copy)]
pub(in crate::saved_native_reader) enum Part {
    /// A straight run of wall edges of the lot's first product of that type.
    Wall(u32, [i32; 2], [i32; 2], i32),
    NoWall([i32; 2], [i32; 2], i32),
    Floor([u32; 2], i32),
    NoFloor([u32; 2], i32),
}

/// Builds the parts and returns what redoes (`true`) or undoes the edit.
#[cfg(test)]
pub(in crate::saved_native_reader) fn build_parts(lot: u64, parts: &[Part]) -> impl Fn(bool) {
    let mut work = Workspace::open(lot).unwrap();
    let product = |work: &Workspace, kind| {
        let mut keys = work.keys.keys();
        *keys.find(|key| key.type_id == kind).unwrap()
    };
    for &part in parts {
        match part {
            Part::Wall(kind, a, b, level) => {
                let product = product(&work, kind);
                work.wall(a, b, level, Some(product)).unwrap();
            }
            Part::NoWall(a, b, level) => work.wall(a, b, level, None).unwrap(),
            Part::Floor(at, level) => {
                let product = product(&work, oh_formats::catalog_wall::TYPE);
                work.floor(at, level, 15, Some(product)).unwrap();
            }
            Part::NoFloor(at, level) => work.cut_floor(at, level, 15).unwrap(),
        }
    }
    applied(work)
}

/// Builds deck tiles of a catalog kind or removes some and returns what
/// redoes (`true`) or undoes the edit. The owners follow with [`settle_owners`].
#[cfg(test)]
pub(in crate::saved_native_reader) fn deck_in(
    lot: u64,
    tiles: &[[u32; 2]],
    level: i32,
    kind: Option<u32>,
) -> impl Fn(bool) {
    use crate::catalog_products::lists::foundation_product;
    let product = kind.map(|kind| foundation_product(kind).expect("a product of the kind"));
    let mut work = Workspace::open(lot).unwrap();
    for &tile in tiles {
        work.deck(tile, level, 15, product).unwrap();
    }
    applied(work)
}

/// A pool of one curved corner with its first tile at `at`, undone as
/// [`deck_in`] is.
#[cfg(test)]
pub(in crate::saved_native_reader) fn curved_pool_in(
    lot: u64,
    at: [u32; 2],
    size: u32,
    level: i32,
) -> impl Fn(bool) {
    use crate::catalog_products::lists::foundation_product;
    let product = foundation_product(pools::POOL).expect("a pool");
    let mut work = Workspace::open(lot).unwrap();
    for by in 0..size * size {
        let tile = [at[0] + by / size, at[1] + by % size];
        work.deck(tile, level, 15, Some(product)).unwrap();
    }
    let anchor = at.map(|n| n as f32);
    work.curve(anchor, [size; 2], level, 0, product, true)
        .unwrap();
    applied(work)
}

/// Pool tiles with their surface on the ground, undone as [`deck_in`] is.
#[cfg(test)]
pub(in crate::saved_native_reader) fn pool_in(lot: u64, tiles: &[[u32; 2]]) -> impl Fn(bool) {
    use crate::catalog_products::lists::foundation_product;
    let product = foundation_product(pools::POOL).expect("a pool");
    let mut work = Workspace::open(lot).unwrap();
    let level = work.water_level(0).unwrap();
    for &tile in tiles {
        work.deck(tile, level, 15, Some(product)).unwrap();
    }
    applied(work)
}

/// The nearest kind of wall from `a` to `b`, undone as [`deck_in`] is.
#[cfg(test)]
pub(in crate::saved_native_reader) fn wall_side(
    lot: u64,
    a: [i32; 2],
    b: [i32; 2],
    level: i32,
) -> impl Fn(bool) {
    let mut work = Workspace::open(lot).unwrap();
    let product = crate::catalog_products::lists::tool_default(0).unwrap();
    work.wall(a, b, level, Some(product)).unwrap();
    applied(work)
}

#[cfg(test)]
fn applied(work: Workspace) -> impl Fn(bool) {
    let change = work.finish().unwrap().expect("something to build");
    change.publish(true).unwrap();
    move |redo| change.publish(redo).unwrap()
}

pub(super) struct Workspace {
    lot: u64,
    roof_tool: bool,
    stair: Option<stairs::Path>,
    /// The lot before the edit.
    base: Arc<Package>,
    /// The same lot with the levels that the edit adds.
    package: Arc<Package>,
    added: Option<levels::Added>,
    basin: pools::Basin,
    /// The basement tiles by level that the edit dug or filled.
    dug: BTreeSet<(i32, [u32; 2])>,
    pub(super) plot: LotPlacement,
    pub(super) size: [u32; 2],
    pub(super) levels: [i32; 2],
    /// Version of the lot descriptor, which no edit changes.
    version: u16,
    /// Whether the lot is open to the tools of Build and Buy mode.
    buildable: bool,
    houseboat: bool,
    heights: Vec<u8>,
    keys: BTreeMap<Tgi, u16>,
    key_data: Vec<u8>,
    old_count: usize,
    key_additions: Vec<(Tgi, u16)>,
    streams: BTreeMap<Tgi, Vec<u8>>,
    rooms: BTreeSet<i32>,
    walls: Vec<walls::Segment>,
    /// Fence posts placed on their own.
    posts: Vec<(i32, [i32; 2], Tgi)>,
    floor_palette: Option<floors::Palette>,
}

impl Workspace {
    pub(super) fn open(id: u64) -> Result<Self> {
        let package = save_resource_scope::active_package()?.context("missing save")?;
        let plot = READERS
            .lock()
            .ok()
            .and_then(|readers| {
                readers
                    .active
                    .as_ref()?
                    .routing
                    .as_ref()?
                    .lots
                    .iter()
                    .find(|lot| lot.id() == id)
                    .copied()
            })
            .context("missing active lot transform")?;
        let work = Self::over(package, plot)?;
        ensure!(work.buildable, "lot does not permit build/buy");
        Ok(work)
    }

    /// The same for a script, which also edits lots closed to the player.
    fn over(package: Arc<Package>, plot: LotPlacement) -> Result<Self> {
        let id = plot.id();
        let key = |type_id| Tgi {
            type_id,
            group: 0,
            instance: id,
        };
        let raw = bytes(&package, key(types::LDES))?.context("missing lot descriptor")?;
        let desc = lot::parse_description(&raw)?;
        let heights =
            bytes(&package, lot::floors::height_grid_key(id))?.context("missing elevations")?;
        let dims = lot::floors::HeightGrid::parse(&heights)?.dimensions();
        ensure!(
            [dims[0] - 1, dims[1] - 1] == desc.dimensions,
            "misaligned elevation grid"
        );
        let key_data = bytes(&package, key(types::LOT_KEYS))?.context("missing lot key table")?;
        let table = lot::parse_editable_key_table(&key_data)?;
        let old_count = table.keys.len();
        let keys = table
            .keys
            .into_iter()
            .map(|(index, key)| (key, index))
            .collect();
        Ok(Self {
            lot: id,
            roof_tool: false,
            stair: None,
            base: package.clone(),
            package,
            added: None,
            basin: Default::default(),
            dug: BTreeSet::new(),
            plot,
            size: desc.dimensions,
            levels: desc.level_range,
            version: desc.version,
            buildable: desc.build_buy_enabled,
            houseboat: desc.houseboat,
            heights,
            keys,
            key_data,
            old_count,
            key_additions: Vec::new(),
            streams: BTreeMap::new(),
            rooms: BTreeSet::new(),
            walls: Vec::new(),
            posts: Vec::new(),
            floor_palette: None,
        })
    }

    fn key(&self, type_id: u32, group: u32) -> Tgi {
        Tgi {
            type_id,
            group,
            instance: self.lot,
        }
    }

    fn ordinal(&mut self, key: Tgi) -> Result<u16> {
        if let Some(&id) = self.keys.get(&key) {
            return Ok(id);
        }
        let occupied = lot::parse_key_table(&self.key_data)?.keys;
        // Zero is the absence sentinel for several style fields. Keep any
        // authored mapping intact, but never allocate zero for a new product.
        let next = (1..u16::MAX)
            .find(|n| !occupied.contains_key(n) && !self.key_additions.iter().any(|(_, i)| i == n))
            .context("lot key table full")?;
        self.key_additions.push((key, next));
        self.keys.insert(key, next);
        Ok(next)
    }

    pub(super) fn lot(&self) -> u64 {
        self.lot
    }

    /// The point of a storey's floor that the eye would see at `point` if
    /// nothing stood in between.
    pub(super) fn behind(&self, point: [f32; 3], eye: [f32; 3], level: i32) -> Option<[f32; 3]> {
        let floor = |at| {
            let [x, _, z] = self.plot.world_to_local(at);
            let inside = (0. ..=self.size[0] as f32).contains(&x)
                && (0. ..=self.size[1] as f32).contains(&z);
            Some(self.point(inside.then_some([x, z])?, level).ok()?[1])
        };
        // A sloping floor needs a second look, and hardly a third.
        let mut at = point;
        let mut height = floor(point).unwrap_or(point[1]);
        for _ in 0..4 {
            at = super::gesture::along_ray(point, eye, height)?;
            height = floor(at)?;
        }
        Some(at)
    }

    /// The saved world that the work starts from.
    pub(super) fn package(&self) -> Arc<Package> {
        self.base.clone()
    }

    pub(super) fn layer(&self, level: i32) -> Result<u32> {
        ensure!(
            (self.levels[0]..=self.levels[1]).contains(&level),
            "level outside lot"
        );
        Ok(u32::try_from(i64::from(level) - i64::from(self.levels[0]))?)
    }

    pub(super) fn point(&self, [x, z]: [f32; 2], level: i32) -> Result<[f32; 3]> {
        let height = lot::floors::HeightGrid::parse(&self.heights)?
            .height([x, z], self.layer(level)?)
            .context("point outside elevation grid")? as f32;
        Ok(self.plot.local_to_world([x, height, z]))
    }

    pub(super) fn level_at(&self, point: [f32; 3]) -> Result<i32> {
        let at = self.plot.world_to_local(point);
        lot::floors::HeightGrid::parse(&self.heights)?
            .level_at(at, self.levels[0], None)
            .context("point outside lot levels")
    }

    /// The stream before the edit. The foundations have a layer for each level
    /// here, which those of an old lot get with their first edit.
    fn saved(&self, key: Tgi) -> Result<Option<Vec<u8>>> {
        let raw = bytes(&self.package, key)?;
        if key != lot::floors::deck_foundation_key(self.lot) {
            return Ok(raw);
        }
        raw.map(|raw| {
            Ok(deck_bytes(raw.into(), self.size, self.levels, self.version)?.into_owned())
        })
        .transpose()
    }

    fn stream(&mut self, key: Tgi) -> Result<&mut Vec<u8>> {
        if !self.streams.contains_key(&key) {
            let saved = self.saved(key)?.context("missing lot stream")?;
            self.streams.insert(key, saved);
        }
        self.streams
            .get_mut(&key)
            .context("missing staged resource")
    }

    /// Lists the outdoor rooms anew after an edit of what can cover a room.
    fn update_outdoors(&mut self) -> Result<()> {
        let covers = [
            lot::rooms::resource_key(self.lot),
            lot::floors::floor_mask_key(self.lot),
            lot::floors::floor_pattern_key(self.lot),
            lot::floors::deck_foundation_key(self.lot),
            lot::pools::resource_key(self.lot),
            self.key(types::LOT_ROOF, 0),
        ];
        if !covers.iter().any(|key| self.streams.contains_key(key)) {
            return Ok(());
        }
        let edits = self.streams.iter();
        let edited = self
            .package
            .with_overlay(edits.map(|(&key, after)| (key, Some(after.clone()))))?;
        // The edit itself stays possible on a lot that cannot be read in full.
        match exterior::update(&edited, self.lot) {
            Ok(list) => self.streams.extend(list),
            Err(error) => eprintln!("Cannot list the outdoor rooms of a lot: {error:#}"),
        }
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<Option<Change>> {
        self.finish_pools()?;
        self.finish_basement()?;
        if !self.walls.is_empty() {
            self.finish_walls()?;
        }
        if let Some(palette) = self.floor_palette.take() {
            palette.write(&mut self)?;
        }
        self.finish_platforms()?;
        if !self.key_additions.is_empty() {
            let key = self.key(types::LOT_KEYS, 0);
            let mut table = std::mem::take(&mut self.key_data);
            let count = u32::try_from(self.old_count + self.key_additions.len())?;
            table[3..7].copy_from_slice(&count.to_le_bytes());
            let tail = table.split_off(7 + 18 * self.old_count);
            for (asset, index) in std::mem::take(&mut self.key_additions) {
                table.extend(asset.type_id.to_le_bytes());
                table.extend(asset.group.to_le_bytes());
                table.extend(asset.instance.to_le_bytes());
                table.extend(index.to_le_bytes());
            }
            table.extend(tail);
            self.streams.insert(key, table);
        }
        self.update_outdoors()?;
        let mut streams = Vec::new();
        // The mask of a basement may be older than its level.
        let basement = lot::floors::basement_mask_key(self.lot);
        let dug = self.added.is_some() && self.streams.contains_key(&basement);
        for (key, after) in std::mem::take(&mut self.streams) {
            let saved = self.saved(key)?;
            if saved.as_ref() != Some(&after) {
                let before = bytes(&self.base, key)?;
                streams.push(Stream { key, before, after });
            }
        }
        if dug || !streams.is_empty() {
            let edited: BTreeSet<_> = streams.iter().map(|stream| stream.key).collect();
            let levels = self.level_streams()?.into_iter();
            streams.extend(levels.filter(|stream| !edited.contains(&stream.key)));
        }
        Ok((!streams.is_empty()).then_some(Change {
            lot: self.lot,
            roof_tool: self.roof_tool,
            stair: self.stair,
            streams,
            rooms: self.rooms,
            added: self.added,
            basin: self.basin,
        }))
    }
}
