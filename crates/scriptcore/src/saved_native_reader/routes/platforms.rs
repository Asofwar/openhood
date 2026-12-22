//! Owners of the platforms of a lot: their list, passages and areas.
//!
//! The original keeps one object for each platform room. After an edit of
//! the lot it goes through the rooms and finds the owner by the first tile
//! of the room. A platform with another first tile gets a new owner, and an
//! owner without a room is destroyed. This happens after undo and redo as
//! well, so no command keeps an owner.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    footprint::{Area, Footprint},
    lot::{self, floors, managers},
    lot_routing::{LotPlacement, PortalCost, PortalEndpoint},
    types,
};

use super::{
    super::{
        footprints::{outdated, ObjectFootprint},
        motion,
        tool_edit::structure::platforms::{
            barriers, is_open, sides, Kinds, Sector, Side, DEFINITION, TOWARDS,
        },
        Reader, READERS,
    },
    obstruction::query_world,
    slot_portals::{self, Generated, Kind},
};
use crate::{
    catalog_products::lists,
    footprints::{FootprintState, SavedFootprint},
    object_factory,
    route_plan::Unsupported,
    route_search::world::RouteFilter,
    save_resource_scope::{active_package, install_lot},
};

const LIST_VERSION: u32 = 1;
const LIST_ROW: usize = 14;

/// Distances of the two ends of a passage from the side.
const OUTSIDE: f32 = 0.22;
const INSIDE: f32 = 0.18;
/// Half the width of the obstacle along a side.
const RIM: f32 = 0.01;

/// The first tile of a room: X, Z, the mask of its sectors there and the
/// level. Of the tiles with the lowest Z it has the lowest X. The list of the
/// lot finds an owner by it.
type First = [i8; 4];

struct Platform {
    room: i16,
    level: i32,
    area: BTreeSet<Sector>,
    first: First,
}

fn resource(package: &Package, key: Tgi) -> Result<Option<Vec<u8>>> {
    let entry = package.entries().iter().find(|entry| entry.tgi == key);
    let entry = entry.filter(|entry| entry.has_stream());
    Ok(entry
        .map(|entry| package.read(entry).map(|bytes| bytes.into_owned()))
        .transpose()?)
}

fn key(type_id: u32, lot: u64) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance: lot,
    }
}

/// The platform rooms of a lot in the order of their numbers.
fn platforms(package: &Package, lot: u64) -> Result<Vec<Platform>> {
    let Some(raw) = resource(package, lot::rooms::definition_key(lot, DEFINITION))? else {
        return Ok(Vec::new());
    };
    let Some(deck) = resource(package, floors::deck_foundation_key(lot))? else {
        return Ok(Vec::new());
    };
    let description = resource(package, key(types::LDES, lot))?.context("no lot descriptor")?;
    let lowest = lot::parse_description(&description)?.level_range[0];
    let [width, depth, layers] = lot::rooms::parse(&raw)?.dimensions();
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
    let mut kinds = Kinds::default();
    let mut found = Vec::new();
    for (room, (layer, area)) in rooms {
        let first = area.iter().min_by_key(|&&(x, z, sector)| (z, x, sector));
        let &(x, z, sector) = first.context("empty room")?;
        // A hole in a platform is a room of the grid as well.
        let products = deck.products([x, z], layer).unwrap_or([-1; 4]);
        if !kinds.is_platform(products[sector])? {
            continue;
        }
        let sectors = area.iter().filter(|&&(a, b, _)| (a, b) == (x, z));
        let mask = sectors.fold(0, |mask, &(.., sector)| mask | 1 << sector);
        let level = lowest + i32::try_from(layer)?;
        found.push(Platform {
            room,
            level,
            area,
            first: [x as i8, z as i8, mask, level as i8],
        });
    }
    Ok(found)
}

/// The listed owners by the first tile of their room.
fn listed(raw: &[u8]) -> Result<Vec<(First, u64)>> {
    let owners = managers::platform_owners(raw)?;
    let rows = raw[8..].chunks_exact(LIST_ROW);
    Ok(rows
        .map(|row| [row[2], row[3], row[4], row[5]].map(|byte| byte as i8))
        .zip(owners)
        .collect())
}

fn list(rows: &[(i16, First, u64)]) -> Result<Vec<u8>> {
    let mut raw = LIST_VERSION.to_le_bytes().to_vec();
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

/// Gives each platform of an edited lot its owner, passages and areas.
/// `movable` tells whether no script uses the owner; one in use keeps its
/// passages, except those that a wall closes.
///
/// The scripts of new and removed owners run here, so no lock may be held.
pub(in crate::saved_native_reader) fn settle(
    lot: u64,
    movable: impl Fn(u64) -> bool,
) -> Result<()> {
    let package = active_package()?.context("no mounted world")?;
    let owners = key(managers::PLATFORMS_TYPE, lot);
    let before = resource(&package, owners)?;
    let mut old = before.as_deref().map_or(Ok(Vec::new()), listed)?;
    let platforms = platforms(&package, lot)?;
    if old.is_empty() && platforms.is_empty() {
        return Ok(());
    }

    // A failure of one owner must not keep the others from their places.
    let mut failed = Vec::new();
    let mut rows = Vec::new();
    let mut owned = Vec::new();
    for platform in platforms {
        let known = old.iter().position(|&(first, _)| first == platform.first);
        let (owner, free) = match known {
            Some(at) => {
                let (_, owner) = old.swap_remove(at);
                (owner, movable(owner))
            }
            // A refused creation is counted where it failed.
            None => match create(&package, lot, &platform) {
                Ok(Some(owner)) => (owner, true),
                Ok(None) => continue,
                Err(error) => {
                    failed.push(error);
                    continue;
                }
            },
        };
        rows.push((platform.room, platform.first, owner));
        owned.push((owner, free, platform));
    }

    // The scripts may have changed the lot meanwhile.
    let package = active_package()?.context("no mounted world")?;
    let after = list(&rows)?;
    if before.as_ref() != Some(&after) {
        let next = package.with_overlay(vec![(owners, Some(after))])?;
        install_lot(&package, next, &BTreeSet::from([owners]), || Some(()))
            .context("concurrent lot edit")?;
    }
    let gone: Vec<u64> = old.into_iter().map(|(_, owner)| owner).collect();
    {
        let mut readers = READERS.lock().map_err(|_| anyhow!("no reader"))?;
        let reader = readers.active.as_mut().context("no reader")?;
        reader.routes.cache = Default::default();
        reader.query_revision = reader.query_revision.wrapping_add(1);
        for &owner in &gone {
            let routing = reader.routing.as_mut().context("no routing")?;
            if routing.remove_portals(lot, owner) {
                reader.portal_edits.remove(lot, owner);
            }
        }
        for owner in &gone {
            reader.busy_owners.remove(&(lot, *owner));
        }
        for (owner, free, platform) in &owned {
            if *free {
                reader.busy_owners.remove(&(lot, *owner));
            } else {
                reader.busy_owners.insert((lot, *owner));
            }
            if let Err(error) = lay(reader, lot, *owner, platform, *free) {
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

fn create(package: &Package, lot: u64, platform: &Platform) -> Result<Option<u64>> {
    let plot = {
        let readers = READERS.lock().map_err(|_| anyhow!("no reader"))?;
        let reader = readers.active.as_ref().context("no reader")?;
        plot(reader, lot).context("no lot")?
    };
    let [x, z, mask, _] = platform.first;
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
    let layer = u32::try_from(platform.level - lowest)?;
    let height = floors::HeightGrid::parse(&heights)?.height(centre, layer);
    let height = height.context("platform outside its lot")? as f32;
    let position = plot.local_to_world([centre[0], height, centre[1]]);
    let ahead = plot.local_to_world([centre[0], height, centre[1] + 1.]);
    let facing = std::array::from_fn(|axis| ahead[axis] - position[axis]);

    let product = lists::platform_owner().context("no platform helper in the catalog")?;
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

/// Lays the passages of a platform on its open sides and, for a free owner,
/// builds its areas anew. Returns whether something was not there yet.
fn lay(reader: &mut Reader, lot: u64, owner: u64, platform: &Platform, free: bool) -> Result<bool> {
    let refused = |_| anyhow!("cannot lay the passages of platform {owner:016X}");
    let package = active_package()?.context("no mounted world")?;
    let blocked = barriers(&package, lot, platform.level)?;
    let sides = sides(&platform.area);
    let wanted = if free {
        passages(reader, lot, owner, platform.level, &sides, &blocked).map_err(refused)?
    } else {
        let routing = reader.routing.as_ref().context("no routing")?;
        let closed: Vec<_> = sides
            .iter()
            .filter(|side| !is_open(&blocked, side))
            .map(|side| ends(side, platform.level))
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
        slot_portals::apply(reader, owner, lot, Kind::Platform.into(), wanted).map_err(refused)?;
    if !free {
        return Ok(changed);
    }
    let state = areas(reader, lot, owner, &sides)?;
    if !changed && is_current(reader, owner, &state) {
        return Ok(false);
    }
    set_areas(reader, owner, state);
    Ok(true)
}

/// Both ends of the passage over a side, in the frame of the lot.
fn ends(side: &Side, level: i32) -> [PortalEndpoint; 2] {
    let ([x, z], [nx, nz]) = middle(side);
    [-OUTSIDE, INSIDE].map(|by| PortalEndpoint {
        x: x + nx * by,
        z: z + nz * by,
        level,
    })
}

/// Where the centre of the sector lies on its side, and the direction from
/// there into the platform. Only on a side through the tile is that not the
/// middle.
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
    level: i32,
    sides: &[Side],
    blocked: &BTreeSet<[[i32; 2]; 2]>,
) -> Result<Vec<Generated>, Unsupported> {
    let pets = crate::resources::installed_product_flags() & 0x200 != 0;
    query_world(reader, RouteFilter::default(), |world| {
        let view = world.lot(lot).ok_or(Unsupported)?;
        let [width, depth] = view.dimensions();
        let mut wanted = Vec::new();
        for side in sides.iter().filter(|side| is_open(blocked, side)) {
            let [start, end] = ends(side, level);
            // Nobody can stand beyond the edge of the lot.
            if !(0. ..=width).contains(&start.x) || !(0. ..=depth).contains(&start.z) {
                continue;
            }
            let pair = PortalCost {
                owner,
                start,
                end,
                cost: Kind::Platform.cost(),
            };
            let water = |point| slot_portals::in_water(&view, Kind::Platform, point);
            wanted.push(Generated::new(Kind::Platform, pair, pets, water)?);
        }
        Ok(wanted)
    })
}

/// The areas that the engine builds for the owner: an obstacle along each
/// side, which only a passage crosses, and the two places of each passage.
fn areas(reader: &Reader, lot: u64, owner: u64, sides: &[Side]) -> Result<FootprintState> {
    let plot = plot(reader, lot).context("no lot")?;
    let pose = reader.world.world_pose(owner).context("no pose")?;
    let (right, forward) = (pose.x_axis(), pose.z_axis());
    let own = |[x, z]: [f32; 2]| {
        let at = plot.local_to_world([x, 0., z]);
        let [x, z] = [at[0] - pose.position[0], at[2] - pose.position[2]];
        [x * right[0] + z * right[2], x * forward[0] + z * forward[2]]
    };
    let mut areas: Vec<Area> = sides
        .iter()
        .map(|side| {
            let (_, [nx, nz]) = middle(side);
            let [a, b] = side.ends.map(|end| end.map(|n| n as f32 / 2.));
            let points = [(b, -RIM), (a, -RIM), (a, RIM), (b, RIM)];
            let points = points.map(|([x, z], by)| own([x + nx * by, z + nz * by]));
            let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for [x, z] in points {
                bounds[0] = bounds[0].min(x);
                bounds[1] = bounds[1].min(z);
                bounds[2] = bounds[2].max(x);
                bounds[3] = bounds[3].max(z);
            }
            Area {
                name: 0,
                priority: 0,
                flags: 6,
                points: points.to_vec(),
                intersection: 8,
                surface_type: 3,
                extra_mask: None,
                surface_attributes: 3,
                level_offset: 0,
                height: None,
                bounds,
            }
        })
        .collect();
    let lanes = super::super::rooms::lane_areas(reader, owner)?;
    areas.extend(lanes.context("the platform is not listed")?);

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

/// The owner already has these obstacles.
fn is_current(reader: &Reader, owner: u64, state: &FootprintState) -> bool {
    match reader.footprints.get(&owner) {
        Some(ObjectFootprint::Loaded(own)) => {
            own.shape_outlines(false, 0) == state.shape_outlines(false, 0)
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

/// Lays the passages of one platform again, as its script asks.
pub(super) fn relay(reader: &mut Reader, lot: u64, owner: u64) -> Result<bool, Unsupported> {
    let run = |reader: &mut Reader| -> Result<bool> {
        let package = active_package()?.context("no mounted world")?;
        let raw = resource(&package, key(managers::PLATFORMS_TYPE, lot))?;
        let rows = raw.as_deref().map_or(Ok(Vec::new()), listed)?;
        // The script asks for a new owner before the list has it.
        let Some(&(first, _)) = rows.iter().find(|row| row.1 == owner) else {
            return Ok(false);
        };
        let platforms = platforms(&package, lot)?;
        match platforms.iter().find(|platform| platform.first == first) {
            Some(platform) => lay(reader, lot, owner, platform, true),
            None => Ok(false),
        }
    };
    run(reader).map_err(|error| {
        eprintln!("{error:#}");
        Unsupported
    })
}

/// The lots with a list of platforms.
pub(super) fn lots(reader: &Reader) -> Result<Vec<u64>> {
    let package = active_package()?.context("no mounted world")?;
    let lots = reader.routing.iter().flat_map(|routing| &routing.lots);
    let mut found = Vec::new();
    for lot in lots.map(LotPlacement::id) {
        if resource(&package, key(managers::PLATFORMS_TYPE, lot))?.is_some() {
            found.push(lot);
        }
    }
    Ok(found)
}

/// Lays the passages and areas of the platforms of a lot in a save that
/// OpenHood wrote, which keeps the tables of an earlier moment. Returns
/// whether something was not there yet.
pub(in crate::saved_native_reader) fn restore(reader: &mut Reader, lot: u64) -> Result<bool> {
    let package = active_package()?.context("no mounted world")?;
    let raw = resource(&package, key(managers::PLATFORMS_TYPE, lot))?;
    let rows = raw.as_deref().map_or(Ok(Vec::new()), listed)?;
    if rows.is_empty() {
        return Ok(false);
    }
    let mut changed = false;
    for platform in platforms(&package, lot)? {
        let first = platform.first;
        let row = rows.iter().find(|(at, _)| *at == first);
        let Some(&(_, owner)) = row else {
            eprintln!("Lot {lot:016X} lists no owner of the room at {first:?}");
            continue;
        };
        if reader.world.handle_for_guid(owner).is_none() {
            eprintln!("The listed owner {owner:016X} is not in the world");
            continue;
        }
        match lay(reader, lot, owner, &platform, true) {
            Ok(false) => {}
            Ok(true) => {
                changed = true;
            }
            // The others can still be brought up to date.
            Err(error) => eprintln!("Cannot restore the passages of {owner:016X}: {error:#}"),
        }
    }
    Ok(changed)
}

/// The rows of the list of a lot and how many of them name no room.
#[cfg(test)]
pub(in crate::saved_native_reader) fn unmatched(lot: u64) -> Result<[usize; 2]> {
    let package = active_package()?.context("no mounted world")?;
    let raw = resource(&package, key(managers::PLATFORMS_TYPE, lot))?;
    let rows = raw.as_deref().map_or(Ok(Vec::new()), listed)?;
    let rooms = platforms(&package, lot)?;
    let lost = |row: &&(First, u64)| !rooms.iter().any(|room| room.first == row.0);
    Ok([rows.len(), rows.iter().filter(lost).count()])
}
