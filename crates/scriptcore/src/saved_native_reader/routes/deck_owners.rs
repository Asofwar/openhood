//! Owners of the platforms and pools of a lot: their lists, passages and
//! areas.
//!
//! The original keeps one object for each platform room and for each pool.
//! After an edit of the lot it goes through the rooms and finds the owner by
//! the first tile of the room. A room with another first tile gets a new
//! owner, and an owner without a room is destroyed. This happens after undo
//! and redo as well, so no command keeps an owner.
//!
//! A lot of the library has lists without rows. When the original places such
//! a lot, it destroys the helpers of platforms and pools that came with it and
//! makes an owner for every room. The helpers of built fountains stay and get
//! no row.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    catalog_foundation,
    footprint::{Area, Footprint},
    lot::{self, floors, managers, pools::Curve},
    lot_routing::{LotPlacement, PortalCost, PortalEndpoint},
    types,
};

use super::{
    super::{
        footprints::{outdated, ObjectFootprint},
        motion,
        tool_edit::structure::{
            platforms::{barriers, is_open, sides, Kinds, Sector, Side, DEFINITION, TOWARDS},
            pools::{curve_tiles, BUILT_FOUNTAIN, POOL},
        },
        Reader, READERS,
    },
    built_lots,
    obstruction::query_world,
    slot_portals::{self, Generated, Kind},
};
use crate::{
    catalog_products::lists,
    footprints::{load_ungenerated, FootprintState, SavedFootprint},
    object_factory,
    route_plan::Unsupported,
    route_search::{
        height::foundation::{deck_bytes, sector_mask},
        world::RouteFilter,
    },
    save_resource_scope::{active_package, install_lot},
    saved_world_routing::SavedWorldRouting,
};

const LIST_ROW: usize = 14;
/// The room number of an owner without a room.
const NO_ROOM: i16 = 0;

/// Half the width of the obstacle along a side of a platform.
const RIM: f32 = 0.01;
/// How many points of its edge the obstacles of a curve have.
const CURVE_POINTS: u32 = 5;

/// The first tile of a room: X, Z, the mask of its sectors there and the
/// level. Of the tiles with the lowest Z it has the lowest X. The list of the
/// lot finds an owner by it.
type First = [i8; 4];

/// A list of owners that the engine keeps for a lot.
#[derive(Clone, Copy, PartialEq, Eq)]
enum List {
    Platforms,
    Pools,
}

impl List {
    const ALL: [Self; 2] = [Self::Platforms, Self::Pools];

    fn type_id(self) -> u32 {
        match self {
            Self::Platforms => managers::PLATFORMS_TYPE,
            Self::Pools => managers::POOLS_TYPE,
        }
    }

    fn version(self) -> u32 {
        match self {
            Self::Platforms => 1,
            Self::Pools => 7,
        }
    }

    /// The name of a failure in the log.
    fn manager(self) -> &'static str {
        match self {
            Self::Platforms => "PlatformManager",
            Self::Pools => "PoolManager",
        }
    }

    /// The helper that a placed lot does not keep.
    fn replaced(self) -> Kind {
        match self {
            Self::Platforms => Kind::Platform,
            Self::Pools => Kind::Pool,
        }
    }

    /// The room definition that the engine takes the rooms from.
    fn definition(self) -> i32 {
        match self {
            Self::Platforms => DEFINITION,
            Self::Pools => 2,
        }
    }

    /// What an owner on a foundation of this catalog kind is.
    fn kind(self, foundation: Option<u32>) -> Option<Kind> {
        match (self, foundation) {
            // The catalog kind of fountain foundations is that of platforms.
            (Self::Platforms, Some(catalog_foundation::FOUNTAIN)) => Some(Kind::Platform),
            (Self::Pools, Some(POOL)) => Some(Kind::Pool),
            (Self::Pools, Some(BUILT_FOUNTAIN)) => Some(Kind::Fountain),
            _ => None,
        }
    }
}

/// Distances of the ends of a passage from the side and how much higher than
/// the owner its outer end lies.
fn reach(kind: Kind) -> ([f32; 2], i32) {
    match kind {
        Kind::Platform => ([0.22, 0.18], 0),
        _ => ([0.229, 0.746], 1),
    }
}

/// A platform or a pool of a lot.
struct Deck {
    kind: Kind,
    room: i16,
    level: i32,
    area: BTreeSet<Sector>,
    first: First,
    /// The curved corners of a pool.
    curves: Vec<Curve>,
}

fn resource(package: &Package, key: Tgi) -> Result<Option<Vec<u8>>> {
    Ok(package.stream(key)?.map(|bytes| bytes.into_owned()))
}

fn key(type_id: u32, lot: u64) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance: lot,
    }
}

/// The platforms or pools of a lot in the order of their room numbers.
fn decks(package: &Package, lot: u64, list: List) -> Result<Vec<Deck>> {
    let rooms = lot::rooms::definition_key(lot, list.definition());
    let Some(raw) = resource(package, rooms)? else {
        return Ok(Vec::new());
    };
    let Some(deck) = resource(package, floors::deck_foundation_key(lot))? else {
        return Ok(Vec::new());
    };
    let description = resource(package, key(types::LDES, lot))?.context("no lot descriptor")?;
    let description = lot::parse_description(&description)?;
    let lowest = description.level_range[0];
    let [width, depth, layers] = lot::rooms::parse(&raw)?.dimensions();
    let deck = deck_bytes(
        deck.into(),
        description.dimensions,
        description.level_range,
        description.version,
    )?;
    let deck = floors::DeckFoundationLayer::parse(&deck)?;

    let mut rooms = BTreeMap::<i16, (u32, BTreeSet<Sector>)>::new();
    let mut cells = raw[16..].chunks_exact(2);
    for layer in 0..layers {
        for x in 0..i32::try_from(width)? {
            for z in 0..i32::try_from(depth)? {
                for sector in 0..4 {
                    let cell = cells.next().context("short room grid")?;
                    let room = i16::from_le_bytes([cell[0], cell[1]]);
                    if !matches!(room, 0 | -1) {
                        let (_, area) = rooms.entry(room).or_insert((layer, BTreeSet::new()));
                        area.insert((x, z, sector));
                    }
                }
            }
        }
    }
    let curves = match list {
        List::Platforms => None,
        List::Pools => resource(package, lot::pools::resource_key(lot))?,
    };
    let curves = curves.map_or(Ok(Vec::new()), |raw| lot::pools::parse(&raw))?;
    let mut kinds = Kinds::default();
    let mut found = Vec::new();
    for (room, (layer, area)) in rooms {
        let first = area.iter().min_by_key(|&&(x, z, sector)| (z, x, sector));
        let &(x, z, sector) = first.context("empty room")?;
        // The grid has other rooms as well, such as a hole in a platform.
        let products = deck.products([x, z], layer).unwrap_or([-1; 4]);
        let Some(kind) = list.kind(kinds.kind(products[sector])?) else {
            continue;
        };
        let sectors = area.iter().filter(|&&(a, b, _)| (a, b) == (x, z));
        let mask = sectors.fold(0, |mask, &(.., sector)| mask | 1 << sector);
        let level = lowest + i32::try_from(layer)?;
        let mut curves = curves.clone();
        curves.retain(|curve| {
            curve.base_level == level && curve_tiles(curve).all(|[x, z]| area.contains(&(x, z, 0)))
        });
        found.push(Deck {
            kind,
            room,
            level,
            area,
            first: [x as i8, z as i8, mask, level as i8],
            curves,
        });
    }
    Ok(found)
}

/// The listed owners by the first tile of their room.
fn listed(package: &Package, lot: u64, list: List) -> Result<Vec<(First, u64)>> {
    let Some(raw) = resource(package, key(list.type_id(), lot))? else {
        return Ok(Vec::new());
    };
    match list {
        List::Platforms => drop(managers::platform_owners(&raw)?),
        List::Pools => drop(managers::pool_rooms(&raw)?),
    }
    let mut rows = Vec::new();
    for row in raw.get(8..).unwrap_or_default().chunks_exact(LIST_ROW) {
        let first = [row[2], row[3], row[4], row[5]].map(|byte| byte as i8);
        rows.push((first, u64::from_le_bytes(row[6..].try_into()?)));
    }
    Ok(rows)
}

/// Both lists of a lot that comes from the library: a version and no rows.
/// The original writes them so, and of any other list it reads the version
/// alone.
pub(crate) fn lists_without_owners(lot: u64) -> [(Tgi, Vec<u8>); 2] {
    List::ALL.map(|list| {
        let version = list.version().to_le_bytes();
        (key(list.type_id(), lot), version.to_vec())
    })
}

/// The helpers of these kinds on a lot, with the lot-local place of each.
fn helpers(reader: &Reader, lot: u64, kinds: &[Kind]) -> Vec<(u64, Kind, [f32; 2], i32)> {
    let Some(plot) = plot(reader, lot) else {
        return Vec::new();
    };
    let on_lot = |guid| super::super::manager_of_object(reader, guid) == Some(lot);
    let helpers = reader.world.iter().filter(|object| on_lot(object.guid));
    let mut found: Vec<_> = helpers
        .filter_map(|object| {
            let kind = Kind::of_helper(object.catalog).filter(|kind| kinds.contains(kind))?;
            let [x, _, z] = plot.world_to_local(object.world_position()?);
            Some((object.guid, kind, [x, z], object.location?.level))
        })
        .collect();
    found.sort_unstable_by_key(|helper| helper.0);
    found
}

fn encode(list: List, rows: &[(i16, First, u64)]) -> Result<Vec<u8>> {
    let mut raw = list.version().to_le_bytes().to_vec();
    raw.extend(u32::try_from(rows.len())?.to_le_bytes());
    for (room, first, owner) in rows {
        raw.extend(room.to_le_bytes());
        raw.extend(first.map(|byte| byte as u8));
        raw.extend(owner.to_le_bytes());
    }
    Ok(raw)
}

fn plot(reader: &Reader, lot: u64) -> Option<LotPlacement> {
    let lots = &reader.routing.as_ref()?.lots;
    lots.iter().find(|plot| plot.id() == lot).copied()
}

/// Gives each platform and pool of an edited lot its owner, passages and
/// areas. A failure is only logged, since no script called for this. Returns
/// whether there was none. `movable` tells whether no script uses the owner; one in use keeps its
/// passages, except those that a wall closes.
///
/// The scripts of new and removed owners run here, so no lock may be held.
pub(in crate::saved_native_reader) fn settle(lot: u64, movable: impl Fn(u64) -> bool) -> bool {
    let mut settled = true;
    for list in List::ALL {
        if let Err(error) = settle_list(lot, list, &movable) {
            let name = list.manager();
            eprintln!("{name} cannot settle the owners of lot {lot:016X}: {error:#}");
            settled = false;
        }
    }
    settled
}

fn settle_list(lot: u64, list: List, movable: &impl Fn(u64) -> bool) -> Result<()> {
    let package = active_package()?.context("no mounted world")?;
    let owners = key(list.type_id(), lot);
    let before = resource(&package, owners)?;
    let mut old = listed(&package, lot, list)?;
    let decks = decks(&package, lot, list)?;
    let placed = before.as_deref().is_some_and(managers::version_only);
    if placed {
        take_replaced(lot, list)?;
    } else if old.is_empty() && decks.is_empty() {
        return Ok(());
    }

    // A failure of one owner must not keep the others from their places.
    let mut failed = Vec::new();
    let mut rows = Vec::new();
    let mut owned = Vec::new();
    for deck in decks {
        let known = {
            let readers = READERS.lock().map_err(|_| anyhow!("no reader"))?;
            row_of(readers.active.as_ref().context("no reader")?, &old, &deck)
        };
        let (owner, free) = match known {
            Some(at) => {
                let (_, owner) = old.swap_remove(at);
                (owner, movable(owner))
            }
            // A refused creation is counted where it failed.
            // TODO: an edit could make the owner of a new fountain as well.
            None if deck.kind == Kind::Fountain && !placed => continue,
            None => match create(&package, lot, &deck) {
                Ok(Some(owner)) => (owner, true),
                Ok(None) => continue,
                Err(error) => {
                    failed.push(error);
                    continue;
                }
            },
        };
        rows.push((deck.room, deck.first, owner));
        owned.push((owner, free, deck));
    }

    // Without its room a built fountain waits in the list for the undo of the
    // edit: no other owner can be created for it yet.
    let mut waiting = Vec::new();
    if list == List::Pools {
        let readers = READERS.lock().map_err(|_| anyhow!("no reader"))?;
        let reader = readers.active.as_ref().context("no reader")?;
        for (first, owner) in std::mem::take(&mut old) {
            if is_owner_of(reader, owner, Kind::Fountain) {
                rows.insert(waiting.len(), (NO_ROOM, first, owner));
                waiting.push(owner);
            } else {
                old.push((first, owner));
            }
        }
    }

    // The scripts may have changed the lot meanwhile.
    let package = active_package()?.context("no mounted world")?;
    let after = encode(list, &rows)?;
    let listed_anew = before.as_ref() != Some(&after);
    if listed_anew {
        let next = package.with_overlay(vec![(owners, Some(after))])?;
        install_lot(&package, next, &BTreeSet::from([owners]), || Some(()))
            .context("concurrent lot edit")?;
    }
    let gone: Vec<u64> = old.into_iter().map(|(_, owner)| owner).collect();
    {
        let mut readers = READERS.lock().map_err(|_| anyhow!("no reader"))?;
        let reader = readers.active.as_mut().context("no reader")?;
        if listed_anew {
            // Without a new row the lot is as the edit left it.
            built_lots::mark(reader, lot);
        }
        reader.query_revision = reader.query_revision.wrapping_add(1);
        for &owner in &gone {
            let routing = reader.routing.as_mut().context("no routing")?;
            if routing.remove_portals(lot, owner) {
                reader.portal_edits.remove(lot, owner);
            }
        }
        for owner in gone.iter().chain(&waiting) {
            reader.busy_owners.remove(&(lot, *owner));
        }
        for &owner in &waiting {
            if let Err(error) = dry(reader, lot, owner) {
                failed.push(error.context(format!("owner {owner:016X}")));
            }
        }
        for (owner, free, deck) in &owned {
            if *free {
                reader.busy_owners.remove(&(lot, *owner));
            } else {
                reader.busy_owners.insert((lot, *owner));
            }
            if let Err(error) = lay(reader, lot, *owner, deck, *free) {
                failed.push(error.context(format!("owner {owner:016X}")));
            }
        }
    }
    for owner in gone {
        object_factory::destroy(owner);
    }
    let failed: Vec<_> = failed.iter().map(|error| format!("{error:#}")).collect();
    ensure!(failed.is_empty(), "{}", failed.join("; "));
    Ok(())
}

#[cfg(test)]
pub(crate) fn is_fountain(owner: u64) -> bool {
    let readers = READERS.lock().unwrap();
    let world = &readers.active.as_ref().unwrap().world;
    let object = world
        .handle_for_guid(owner)
        .and_then(|handle| world.get(handle));
    object.is_some_and(|object| Kind::of_helper(object.catalog) == Some(Kind::Fountain))
}

/// Destroys the platform or pool helpers that came with a lot of the library.
fn take_replaced(lot: u64, list: List) -> Result<()> {
    let gone = {
        let mut readers = READERS.lock().map_err(|_| anyhow!("no reader"))?;
        let reader = readers.active.as_mut().context("no reader")?;
        let gone = helpers(reader, lot, &[list.replaced()]);
        for &(owner, ..) in &gone {
            let routing = reader.routing.as_mut().context("no routing")?;
            if routing.remove_portals(lot, owner) {
                reader.portal_edits.remove(lot, owner);
            }
        }
        gone
    };
    for (owner, ..) in gone {
        object_factory::destroy(owner);
    }
    Ok(())
}

/// Lays the passages of the owners that a script used during an edit, once
/// for each that is out of use by now. `movable` asks the script, which knows
/// only while the lot is edited; in play an open lane tells of a Sim on it.
pub(in crate::saved_native_reader) fn settle_busy(movable: impl Fn(u64) -> bool) {
    let (busy, editing) = {
        let Ok(readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_ref() else {
            return;
        };
        if reader.busy_owners.is_empty() {
            return;
        }
        (reader.busy_owners.clone(), reader.play_mode.editor())
    };
    for (lot, owner) in busy {
        // No lock may be held while the script answers.
        if editing && !movable(owner) {
            continue;
        }
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut() else {
            return;
        };
        if !editing && has_open_lane(reader, owner) || !reader.busy_owners.remove(&(lot, owner)) {
            continue;
        }
        // It names its own failure, and the owner keeps what it has.
        let _ = relay(reader, lot, owner);
    }
}

fn has_open_lane(reader: &Reader, owner: u64) -> bool {
    match (reader.lanes.get(&owner), reader.footprints.get(&owner)) {
        (Some(state), _) | (None, Some(ObjectFootprint::Loaded(state))) => state.is_switched(),
        _ => false,
    }
}

/// Whether the listed object can keep a deck of the kind. A pool and a
/// built fountain have owners of different products, and a fountain that waits
/// for its water may be listed with the same first tile as a pool.
fn is_owner_of(reader: &Reader, owner: u64, kind: Kind) -> bool {
    let world = &reader.world;
    let object = world.handle_for_guid(owner).and_then(|at| world.get(at));
    kind == Kind::Platform
        || object.is_some_and(|object| Kind::of_helper(object.catalog) == Some(kind))
}

/// The place in the list of the owner of a deck.
fn row_of(reader: &Reader, rows: &[(First, u64)], deck: &Deck) -> Option<usize> {
    rows.iter()
        .position(|&(first, owner)| first == deck.first && is_owner_of(reader, owner, deck.kind))
}

/// Takes the passages and areas of a fountain away with its water.
fn dry(reader: &mut Reader, lot: u64, owner: u64) -> Result<()> {
    let routing = reader.routing.as_mut().context("no routing")?;
    if routing.remove_portals(lot, owner) {
        reader.portal_edits.remove(lot, owner);
    }
    let state = built(reader, owner, Vec::new())?;
    set_areas(reader, owner, state);
    Ok(())
}

fn create(package: &Package, lot: u64, deck: &Deck) -> Result<Option<u64>> {
    let plot = {
        let readers = READERS.lock().map_err(|_| anyhow!("no reader"))?;
        let reader = readers.active.as_ref().context("no reader")?;
        plot(reader, lot).context("no lot")?
    };
    let [x, z, mask, _] = deck.first;
    let mut centre = [f32::from(x) + 0.5, f32::from(z) + 0.5];
    for (sector, towards) in TOWARDS.into_iter().enumerate() {
        if mask & 1 << sector != 0 {
            for (at, step) in centre.iter_mut().zip(towards) {
                *at += step as f32 / 3.;
            }
        }
    }
    let heights = resource(package, floors::height_grid_key(lot))?.context("no elevations")?;
    let lowest = resource(package, key(types::LDES, lot))?.context("no lot descriptor")?;
    let lowest = lot::parse_description(&lowest)?.level_range[0];
    let layer = u32::try_from(deck.level - lowest)?;
    let height = floors::HeightGrid::parse(&heights)?.height(centre, layer);
    let height = height.context("deck outside its lot")? as f32;
    let position = plot.local_to_world([centre[0], height, centre[1]]);
    let ahead = plot.local_to_world([centre[0], height, centre[1] + 1.]);
    let facing = std::array::from_fn(|axis| ahead[axis] - position[axis]);

    let product = match deck.kind {
        Kind::Pool => lists::pool_owner(),
        Kind::Fountain => lists::fountain_owner(),
        _ => lists::platform_owner(),
    };
    let product = product.context("no helper for the owner in the catalog")?;
    let owner = object_factory::create_pinned(product, &[]);
    if owner == 0 {
        return Ok(None);
    }
    if super::super::add_object_to_managers(owner, lot, position, facing) == 0 {
        object_factory::destroy(owner);
        return Ok(None);
    }
    Ok(Some(owner))
}

/// Lays the passages of a deck on its open sides and, for a free owner,
/// builds its areas anew. Returns whether something was not there yet.
fn lay(reader: &mut Reader, lot: u64, owner: u64, deck: &Deck, free: bool) -> Result<bool> {
    let refused = |_| anyhow!("cannot lay the passages of {owner:016X}");
    let package = active_package()?.context("no mounted world")?;
    let blocked = barriers(&package, lot, deck.level + reach(deck.kind).1)?;
    let crossings = crossings(deck);
    let wanted = if free {
        passages(reader, lot, owner, deck, &crossings, &blocked).map_err(refused)?
    } else {
        let routing = reader.routing.as_ref().context("no routing")?;
        let closed: Vec<_> = crossings
            .iter()
            .filter(|crossing| !crossing.is_open(deck, &blocked))
            .map(|crossing| crossing.ends(deck))
            .collect();
        let kept = routing.portals_for_owner(lot, owner).filter(|portal| {
            let taken = |[start, end]: &[PortalEndpoint; 2]| {
                let side = PortalCost {
                    owner,
                    start: *start,
                    end: *end,
                    cost: portal.cost,
                };
                slot_portals::matches_pair(portal, &side)
            };
            !closed.iter().any(taken)
        });
        kept.map(|&portal| Generated::kept(portal)).collect()
    };
    let changed =
        slot_portals::apply(reader, owner, lot, deck.kind.into(), wanted).map_err(refused)?;
    if !free {
        return Ok(changed);
    }
    let state = areas(reader, lot, owner, deck)?;
    if !changed && is_current(reader, owner, &state) {
        return Ok(false);
    }
    set_areas(reader, owner, state);
    Ok(true)
}

/// A place on the edge of a deck where a Sim can cross it.
struct Crossing {
    at: [f32; 2],
    /// The direction from there into the deck.
    inward: [f32; 2],
    /// The straight side that it lies on.
    side: Option<Side>,
}

/// Where the edge of a deck can be crossed if nothing stands there.
fn crossings(deck: &Deck) -> Vec<Crossing> {
    let straight = |side: Side| {
        let (at, inward) = middle(&side);
        Crossing {
            at,
            inward,
            side: Some(side),
        }
    };
    let sides = sides(&deck.area).into_iter();
    if deck.kind == Kind::Platform {
        return sides.map(straight).collect();
    }
    // A curve takes the place of the sides that do not end at its anchor.
    let curved = |side: &Side| {
        let (x, z, _) = side.sector;
        deck.curves.iter().any(|curve| {
            let anchor = curve.anchor.map(|n| (2. * n).round() as i32);
            let [a, b] = side.ends;
            let beside = |axis: usize| a[axis] == b[axis] && a[axis] == anchor[axis];
            curve_tiles(curve).any(|tile| tile == [x, z]) && !beside(0) && !beside(1)
        })
    };
    let mut crossings: Vec<_> = sides
        .filter(|side| {
            let (x, z, sector) = side.sector;
            let [dx, dz] = TOWARDS[sector];
            // The water has to go on behind the first tile.
            !curved(side) && deck.area.contains(&(x - dx, z - dz, sector))
        })
        .map(straight)
        .collect();
    for curve in &deck.curves {
        let count = 2 * curve.size[0].max(curve.size[1]);
        crossings.extend((0..count).filter_map(|at| {
            let share = (at as f32 + 0.5) / count as f32;
            let (at, inward) = on_curve(curve, share);
            goes_on(&deck.area, at, inward).then_some(Crossing {
                at,
                inward,
                side: None,
            })
        }));
    }
    crossings
}

/// Whether the water of a pool goes on behind a point of its curved edge: the
/// four sectors around the inner corner of the tile there belong to it.
fn goes_on(area: &BTreeSet<Sector>, at: [f32; 2], inward: [f32; 2]) -> bool {
    let [x, z] = at.map(|n| n.floor() as i32);
    let [right, down] = inward.map(|n| n > 0.);
    let (dx, towards_x, back_x) = if right { (1, 1, 3) } else { (-1, 3, 1) };
    let (dz, towards_z, back_z) = if down { (1, 2, 0) } else { (-1, 0, 2) };
    [
        (x + dx, z, towards_z),
        (x, z + dz, towards_x),
        (x + dx, z + dz, back_x),
        (x + dx, z + dz, back_z),
    ]
    .iter()
    .all(|sector| area.contains(sector))
}

/// The point after a share of the edge of a curve and the direction from
/// there into the water.
fn on_curve(curve: &Curve, share: f32) -> ([f32; 2], [f32; 2]) {
    let (sin, cos) = (share * std::f32::consts::FRAC_PI_2).sin_cos();
    let [width, depth] = curve.size.map(|n| n as f32);
    let [x, z] = [width * cos, depth * sin];
    let point = if curve.interior {
        [x, z]
    } else {
        [width - x, depth - z]
    };
    let (nx, nz) = (depth * cos, width * sin);
    let length = nx.hypot(nz);
    let inward = turned(curve, [-nx / length, -nz / length]);
    let [x, z] = turned(curve, point);
    ([curve.anchor[0] + x, curve.anchor[1] + z], inward)
}

/// A vector of the catalog shape of a curve in the frame of the lot.
fn turned(curve: &Curve, [x, z]: [f32; 2]) -> [f32; 2] {
    match curve.direction {
        2 => [z, -x],
        4 => [-x, -z],
        6 => [-z, x],
        _ => [x, z],
    }
}

impl Crossing {
    /// Both ends of the passage, in the frame of the lot.
    fn ends(&self, deck: &Deck) -> [PortalEndpoint; 2] {
        let ([outside, inside], up) = reach(deck.kind);
        [(-outside, up), (inside, 0)].map(|(by, up)| PortalEndpoint {
            x: self.at[0] + self.inward[0] * by,
            z: self.at[1] + self.inward[1] * by,
            level: deck.level + up,
        })
    }

    /// Whether nothing stands on the edge or, before a pool, on the sector
    /// that the outer end lies on.
    fn is_open(&self, deck: &Deck, blocked: &BTreeSet<[[i32; 2]; 2]>) -> bool {
        if deck.kind == Kind::Platform {
            return self.side.is_some_and(|side| is_open(blocked, &side));
        }
        let [end, _] = self.ends(deck);
        let tile = [end.x.floor(), end.z.floor()];
        let mask = sector_mask([end.x - tile[0], end.z - tile[1]]);
        let sector = mask.trailing_zeros() as usize;
        let [x, z] = tile.map(|n| 2 * n as i32);
        let corner = |at: usize| [[x, z], [x + 2, z], [x + 2, z + 2], [x, z + 2]][at % 4];
        // A wall across the tile keeps a Sim away as well.
        [
            (sector, sector + 1),
            (sector, sector + 2),
            (sector + 1, sector + 3),
        ]
        .into_iter()
        .all(|(a, b)| {
            let sector = (x / 2, z / 2, sector);
            let ends = [corner(a), corner(b)];
            is_open(blocked, &Side { sector, ends })
        })
    }
}

/// Where the centre of the sector lies on its side, and the direction from
/// there into the deck. Only on a side through the tile is that not the middle.
fn middle(side: &Side) -> ([f32; 2], [f32; 2]) {
    let [a, b] = side.ends.map(|end| end.map(|n| n as f32 / 2.));
    let middle = [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.];
    let (x, z, sector) = side.sector;
    let [dx, dz] = TOWARDS[sector].map(|n| n as f32 / 3.);
    let inner = [x as f32 + 0.5 + dx, z as f32 + 0.5 + dz];
    let [dx, dz] = [b[0] - a[0], b[1] - a[1]];
    let length = dx.hypot(dz);
    let mut inward = [-dz / length, dx / length];
    if inward[0] * (inner[0] - middle[0]) + inward[1] * (inner[1] - middle[1]) < 0. {
        inward = inward.map(|n| -n);
    }
    let depth = inward[0] * (inner[0] - middle[0]) + inward[1] * (inner[1] - middle[1]);
    let at = [inner[0] - inward[0] * depth, inner[1] - inward[1] * depth];
    (at, inward)
}

fn passages(
    reader: &Reader,
    lot: u64,
    owner: u64,
    deck: &Deck,
    crossings: &[Crossing],
    blocked: &BTreeSet<[[i32; 2]; 2]>,
) -> Result<Vec<Generated>, Unsupported> {
    let pets = crate::resources::installed_product_flags() & 0x200 != 0;
    query_world(reader, RouteFilter::default(), |world| {
        let view = world.lot(lot).ok_or(Unsupported)?;
        let [width, depth] = view.dimensions();
        let mut wanted = Vec::new();
        for crossing in crossings {
            if !crossing.is_open(deck, blocked) {
                continue;
            }
            let [start, end] = crossing.ends(deck);
            // Nobody can stand beyond the edge of the lot.
            if !(0. ..=width).contains(&start.x) || !(0. ..=depth).contains(&start.z) {
                continue;
            }
            let pair = PortalCost {
                owner,
                start,
                end,
                cost: deck.kind.cost(),
            };
            let water = |point| slot_portals::in_water(view, deck.kind, point);
            wanted.push(Generated::new(deck.kind, pair, pets, water)?);
        }
        Ok(wanted)
    })
}

/// The areas that the engine builds for the owner: the obstacles on its
/// edge, which only a passage crosses, and the two places of each passage.
fn areas(reader: &Reader, lot: u64, owner: u64, deck: &Deck) -> Result<FootprintState> {
    let plot = plot(reader, lot).context("no lot")?;
    let pose = reader.world.world_pose(owner).context("no pose")?;
    let (right, forward) = (pose.x_axis(), pose.z_axis());
    let own = |[x, z]: [f32; 2]| {
        let at = plot.local_to_world([x, 0., z]);
        let [x, z] = [at[0] - pose.position[0], at[2] - pose.position[2]];
        [x * right[0] + z * right[2], x * forward[0] + z * forward[2]]
    };
    let obstacles: Vec<Obstacle> = match deck.kind {
        Kind::Platform => sides(&deck.area).iter().map(rim).collect(),
        // Around straight water the rooms of the lot keep a Sim away.
        _ => deck.curves.iter().flat_map(curve_obstacles).collect(),
    };
    let mut areas: Vec<Area> = obstacles
        .into_iter()
        .map(|(points, level_offset)| {
            let points: Vec<_> = points.into_iter().map(own).collect();
            let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for &[x, z] in &points {
                bounds[0] = bounds[0].min(x);
                bounds[1] = bounds[1].min(z);
                bounds[2] = bounds[2].max(x);
                bounds[3] = bounds[3].max(z);
            }
            Area {
                name: 0,
                priority: 0,
                flags: 6,
                points,
                intersection: 8,
                surface_type: 3,
                extra_mask: None,
                surface_attributes: 3,
                level_offset,
                height: None,
                bounds,
            }
        })
        .collect();
    let lanes = super::super::rooms::lane_areas(reader, owner)?;
    areas.extend(lanes.context("the owner is not listed")?);
    built(reader, owner, areas)
}

/// The state of an owner with these areas.
fn built(reader: &Reader, owner: u64, areas: Vec<Area>) -> Result<FootprintState> {
    let (registered, resources) = match reader.footprints.get(&owner) {
        Some(ObjectFootprint::Saved(saved)) => (saved.registered, saved.resources),
        Some(ObjectFootprint::Loaded(state)) => (state.registered, state.resources),
        Some(ObjectFootprint::Created(resources, registered)) => (*registered, *resources),
        Some(ObjectFootprint::Unavailable) | None => anyhow::bail!("no footprint"),
    };
    let saved = SavedFootprint {
        registered,
        angle: None,
        resources,
        states: [areas.iter().map(|area| area.flags).collect(), Vec::new()],
    };
    let built = Footprint {
        version: 0,
        areas,
        slots: Vec::new(),
    };
    FootprintState::new(saved, [Some(&built), None]).context("no areas")
}

/// The points of an obstacle in the frame of the lot and how many levels
/// above the owner it lies.
type Obstacle = (Vec<[f32; 2]>, i8);

/// The obstacle along a side of a platform.
fn rim(side: &Side) -> Obstacle {
    let (_, [nx, nz]) = middle(side);
    let [a, b] = side.ends.map(|end| end.map(|n| n as f32 / 2.));
    let points = [(b, -RIM), (a, -RIM), (a, RIM), (b, RIM)];
    let points = points.map(|([x, z], by)| [x + nx * by, z + nz * by]);
    (points.to_vec(), 0)
}

/// The obstacles of a curved corner: the water, on the level of the Sims that
/// walk around it, and the ground beside it, on the level of the pool. The
/// part that is not convex consists of triangles.
fn curve_obstacles(curve: &Curve) -> Vec<Obstacle> {
    let edge = |at: u32| on_curve(curve, at as f32 / (CURVE_POINTS - 1) as f32).0;
    let edge: Vec<_> = (0..CURVE_POINTS).map(edge).collect();
    let [x, z] = turned(curve, curve.size.map(|n| n as f32));
    let near = curve.anchor;
    let far = [near[0] + x, near[1] + z];
    let whole = |centre| [&[centre][..], &edge].concat();
    let parts = |corner| {
        edge.windows(2)
            .map(move |pair| vec![corner, pair[0], pair[1]])
    };
    if curve.interior {
        let ground = parts(far).map(|points| (points, 0));
        [(whole(near), 1)].into_iter().chain(ground).collect()
    } else {
        let water = parts(near).map(|points| (points, 1));
        water.chain([(whole(far), 0)]).collect()
    }
}

/// The owner already has these obstacles.
fn is_current(reader: &Reader, owner: u64, state: &FootprintState) -> bool {
    match reader.footprints.get(&owner) {
        Some(ObjectFootprint::Loaded(own)) => {
            let levels = state.shape_levels();
            own.shape_levels() == levels
                && levels.iter().all(|&level| {
                    own.shape_outlines(false, level) == state.shape_outlines(false, level)
                })
        }
        _ => outdated::fits(reader, owner, state),
    }
}

fn set_areas(reader: &mut Reader, owner: u64, mut state: FootprintState) {
    state.forget_saved_shapes();
    let shown = state.registered;
    reader.lanes.remove(&owner);
    reader
        .footprints
        .insert(owner, ObjectFootprint::Loaded(state));
    if let Some(routing) = reader.routing.as_mut() {
        routing.mark_shapes_stale(owner);
    }
    reader.touch(owner);
    if shown {
        motion::place_shapes(reader, owner, false);
    }
}

/// Lays the passages of one owner again, as its script asks.
pub(super) fn relay(reader: &mut Reader, lot: u64, owner: u64) -> Result<bool, Unsupported> {
    let run = |reader: &mut Reader| -> Result<bool> {
        let package = active_package()?.context("no mounted world")?;
        for list in List::ALL {
            let rows = listed(&package, lot, list)?;
            let Some(at) = rows.iter().position(|row| row.1 == owner) else {
                continue;
            };
            let decks = decks(&package, lot, list)?;
            let own = |deck: &&Deck| row_of(reader, &rows, deck) == Some(at);
            return match decks.iter().find(own) {
                Some(deck) => lay(reader, lot, owner, deck, true),
                None => Ok(false),
            };
        }
        // The script asks for a new owner before the list has it.
        Ok(false)
    };
    run(reader).map_err(|error| {
        eprintln!("{error:#}");
        Unsupported
    })
}

/// The lots with a list of platforms or pools.
pub(super) fn lots(reader: &Reader) -> Result<Vec<u64>> {
    let package = active_package()?.context("no mounted world")?;
    let lots = reader.routing.iter().flat_map(|routing| &routing.lots);
    let mut found = Vec::new();
    for lot in lots.map(LotPlacement::id) {
        for list in List::ALL {
            if resource(&package, key(list.type_id(), lot))?.is_some() {
                found.push(lot);
                break;
            }
        }
    }
    Ok(found)
}

/// The owner has obstacles by its saved words, but no shape that shows where
/// they are.
fn is_unshaped(reader: &Reader, owner: u64) -> bool {
    let saved = reader.footprints.get(&owner);
    let shaped = |routing: &SavedWorldRouting| routing.has_lot_shape(owner);
    matches!(saved, Some(ObjectFootprint::Saved(saved)) if saved.routes())
        && !reader.routing.as_ref().is_some_and(shaped)
}

/// Builds the areas of the owners on a lot that came without a shape. Their
/// passages stay as the world has them. A helper that neither list names gets
/// the areas of its resource. Returns whether there was such an owner.
pub(super) fn shape(reader: &mut Reader, lot: u64) -> Result<bool> {
    let package = active_package()?.context("no mounted world")?;
    let mut changed = false;
    let mut named = BTreeSet::new();
    for list in List::ALL {
        let rows = listed(&package, lot, list)?;
        named.extend(rows.iter().map(|row| row.1));
        if !rows.iter().any(|row| is_unshaped(reader, row.1)) {
            continue;
        }
        for deck in decks(&package, lot, list)? {
            let owner = row_of(reader, &rows, &deck).map(|at| rows[at].1);
            let Some(owner) = owner.filter(|&owner| is_unshaped(reader, owner)) else {
                continue;
            };
            match areas(reader, lot, owner, &deck) {
                Ok(state) => {
                    set_areas(reader, owner, state);
                    changed = true;
                }
                // The others can still get theirs.
                Err(error) => eprintln!("Cannot build the areas of {owner:016X}: {error:#}"),
            }
        }
    }
    for (owner, ..) in helpers(reader, lot, &[Kind::Platform, Kind::Pool, Kind::Fountain]) {
        if !named.contains(&owner) {
            changed |= shape_unnamed(reader, owner)?;
        }
    }
    Ok(changed)
}

/// A helper that no list names, as the pool that an edit left in Moonlight
/// Falls. The generator goes through the lists only and never comes to it, so
/// it keeps the areas of its resource. Returns whether it had no shape.
pub(in crate::saved_native_reader) fn shape_unnamed(
    reader: &mut Reader,
    owner: u64,
) -> Result<bool> {
    if !is_unshaped(reader, owner) {
        return Ok(false);
    }
    let Some(ObjectFootprint::Saved(saved)) = reader.footprints.get(&owner) else {
        return Ok(false);
    };
    let files = &reader.resources().footprints;
    let state = load_ungenerated(files, saved.clone())?.context("no areas of the resource")?;
    set_areas(reader, owner, state);
    Ok(true)
}

/// Lists the owners of a lot that an earlier OpenHood placed from the library
/// and saved without rows. No script can make new owners while the world loads,
/// so the helpers that came with the lot keep their rooms: each stands on a
/// tile of its own, which was the first one before the lot was turned.
fn adopt(package: &std::sync::Arc<Package>, reader: &Reader, lot: u64, list: List) -> Result<()> {
    let kinds = [list.replaced(), Kind::Fountain];
    let mut helpers = helpers(reader, lot, &kinds);
    let mut rows = Vec::new();
    for deck in decks(package, lot, list)? {
        let of_deck = |&(_, kind, at, level): &(u64, Kind, [f32; 2], i32)| {
            let [x, z] = at.map(|n| n.floor() as i32);
            (kind, level) == (deck.kind, deck.level)
                && (0..4).any(|sector| deck.area.contains(&(x, z, sector)))
        };
        // Without a row for each room the next edit makes all owners anew.
        let at = helpers.iter().position(of_deck).with_context(|| {
            format!("no owner of the room at {:?} came with the lot", deck.first)
        })?;
        rows.push((deck.room, deck.first, helpers.swap_remove(at).0));
    }
    let owners = key(list.type_id(), lot);
    let next = package.with_overlay([(owners, Some(encode(list, &rows)?))])?;
    install_lot(package, next, &BTreeSet::from([owners]), || Some(()))
        .context("concurrent lot edit")
}

/// Lays the passages and areas of the platforms and pools of a lot in a save
/// that OpenHood wrote, which keeps the tables of an earlier moment. Returns
/// whether something was not there yet.
pub(in crate::saved_native_reader) fn restore(reader: &mut Reader, lot: u64) -> Result<bool> {
    let mut changed = false;
    for list in List::ALL {
        let mut package = active_package()?.context("no mounted world")?;
        let saved = resource(&package, key(list.type_id(), lot))?;
        if saved.as_deref().is_some_and(managers::version_only) {
            if let Err(error) = adopt(&package, reader, lot, list) {
                let name = list.manager();
                eprintln!("{name} cannot list the owners of lot {lot:016X}: {error:#}");
            }
            package = active_package()?.context("no mounted world")?;
        }
        let mut rows = listed(&package, lot, list)?;
        if rows.is_empty() {
            continue;
        }
        for deck in decks(&package, lot, list)? {
            let Some(at) = row_of(reader, &rows, &deck) else {
                let first = deck.first;
                eprintln!("Lot {lot:016X} lists no owner of the room at {first:?}");
                continue;
            };
            let (_, owner) = rows.swap_remove(at);
            if reader.world.handle_for_guid(owner).is_none() {
                eprintln!("The listed owner {owner:016X} is not in the world");
                continue;
            }
            match lay(reader, lot, owner, &deck, true) {
                Ok(false) => {}
                Ok(true) => {
                    changed = true;
                }
                // The others can still be brought up to date.
                Err(error) => eprintln!("Cannot restore the passages of {owner:016X}: {error:#}"),
            }
        }
        // The saved tables still have what a waiting fountain had.
        rows.retain(|&(_, owner)| is_owner_of(reader, owner, Kind::Fountain));
        for (_, owner) in rows.into_iter().filter(|_| list == List::Pools) {
            match dry(reader, lot, owner) {
                Ok(()) => changed = true,
                Err(error) => eprintln!("Cannot empty the fountain {owner:016X}: {error:#}"),
            }
        }
    }
    Ok(changed)
}

/// The rows of both lists of a lot and how many of them name no room of the
/// kind that their object says.
#[cfg(test)]
pub(in crate::saved_native_reader) fn unmatched(lot: u64) -> Result<[usize; 2]> {
    let package = active_package()?.context("no mounted world")?;
    let mut found = [0; 2];
    let readers = READERS.lock().map_err(|_| anyhow!("no reader"))?;
    let world = &readers.active.as_ref().context("no reader")?.world;
    let kind = |owner| {
        let object = world.handle_for_guid(owner).and_then(|at| world.get(at));
        object.and_then(|object| Kind::of_helper(object.catalog))
    };
    for list in List::ALL {
        let rows = listed(&package, lot, list)?;
        let rooms = decks(&package, lot, list)?;
        let lost = |row: &&(First, u64)| {
            let mut rooms = rooms.iter();
            !rooms.any(|room| room.first == row.0 && kind(row.1) == Some(room.kind))
        };
        found[0] += rows.len();
        found[1] += rows.iter().filter(lost).count();
    }
    Ok(found)
}

/// The lot, owner, whole tiles and level of a built fountain in the save, on
/// a lot that can be edited. The tile that names the room comes first.
#[cfg(test)]
pub(in crate::saved_native_reader) fn saved_fountain(
    lots: &[u64],
) -> Option<(u64, u64, Vec<[u32; 2]>, i32)> {
    let package = active_package().unwrap().unwrap();
    for &lot in lots {
        let raw = resource(&package, key(types::LDES, lot)).unwrap();
        let editable = raw.is_some_and(|raw| {
            let description = lot::parse_description(&raw).unwrap();
            description.build_buy_enabled
        });
        if !editable {
            continue;
        }
        let rows = listed(&package, lot, List::Pools).unwrap();
        for deck in decks(&package, lot, List::Pools).unwrap() {
            let row = rows.iter().find(|row| row.0 == deck.first);
            if let (Kind::Fountain, Some(&(_, owner))) = (deck.kind, row) {
                let tiles: BTreeSet<_> = deck.area.iter().map(|&(x, z, _)| (z, x)).collect();
                let tiles = tiles.into_iter().map(|(z, x)| [x as u32, z as u32]);
                return Some((lot, owner, tiles.collect(), deck.level));
            }
        }
    }
    None
}
