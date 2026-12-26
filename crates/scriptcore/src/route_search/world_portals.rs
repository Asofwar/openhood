//! Saved lot portals and the area references shared by the cell and
//! portal searches. See docs/scriptcore/RoutePortals.md.

mod saved;

use std::{collections::HashMap, sync::Arc};

use super::planner::{
    connectivity::{Area, LotConnectivity, PortalLink},
    portal_cost::{PortalObject, PortalTable, PortalVariant},
    portal_search::NodePoint,
};

/// Size of the LOT_LOCATION header before the placement section.
const HEADER_SIZE: usize = 16;
type Portals = HashMap<u32, Arc<PortalObject>>;

/// The saved portal tables of one lot.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LotPortals {
    /// Level masks and the geometry register, independent of the portal layout.
    pub(crate) geometry: Option<super::geometry::LotGeometry>,
    /// Resolved portal references, component roots and transitions.
    /// Shared by the copies of the tables: an edit of one lot copies them all.
    pub(crate) connectivity: Arc<LotConnectivity>,
    /// `LotRouting+0x14`: index of the main entrance portal, `-1` for none.
    pub(crate) main_entrance: i32,
    /// `LotRouting+0xE0..+0x110`: lot-to-world rows.
    pub(crate) local_to_world: [f32; 16],
    /// `LotRouting+0x16C`: the lot's own area, 4 (5 on a special lot).
    pub(crate) lot_area: u16,
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let value = self.bytes.get(self.at..)?.first_chunk().copied()?;
        self.at += N;
        Some(value)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take::<1>().map(|[byte]| byte)
    }

    fn u16(&mut self) -> Option<u16> {
        self.take().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.take().map(u32::from_le_bytes)
    }

    fn f32(&mut self) -> Option<f32> {
        self.take().map(f32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.take().map(u64::from_le_bytes)
    }

    fn count(&mut self) -> Option<usize> {
        // Counts never exceed the remaining bytes: each element takes one.
        let count = usize::try_from(self.u32()?).ok()?;
        (count <= self.bytes.len().saturating_sub(self.at)).then_some(count)
    }

    fn skip(&mut self, size: usize) -> Option<()> {
        self.at = self.at.checked_add(size)?;
        (self.at <= self.bytes.len()).then_some(())
    }

    fn point(&mut self) -> Option<NodePoint> {
        Some(NodePoint {
            x: self.f32()?,
            z: self.f32()?,
            level: self.u32()? as i32,
        })
    }

    /// Skip a placement shape's lot, owner, float, references, two words and
    /// bounds.
    fn shape(&mut self) -> Option<()> {
        self.skip(20)?;
        let references = self.count()?;
        self.skip(references.checked_mul(4)?)?;
        self.skip(8 + 16)
    }
}

/// Read a portal from section version 5 or later.
fn portal(reader: &mut Reader, version: u32, id: u32) -> Option<PortalObject> {
    let owner = reader.u64()?;
    let number = reader.u32()?;
    let first = reader.point()?;
    let second = reader.point()?;
    let cost = reader.f32()?;
    let extra = reader.u32()?;
    let tag = match reader.u16()? {
        9 => 0xb828,
        17 => 0xb0c2,
        tag => tag,
    };
    reader.skip(6)?;
    let other_extra = reader.u32()?;
    reader.skip(8)?;
    let sides = [reader.u16()?, reader.u16()?];
    let flags = reader.u16()?;
    let permissions = if version >= 6 {
        reader.u64()?
    } else {
        reader.skip(4)?;
        u64::MAX
    };
    let waypoint = reader.u32()?;
    let waypoint_position = [reader.f32()?, reader.f32()?];
    let door = if version >= 10 {
        Some(reader.u32()?).filter(|&door| door != u32::MAX)
    } else {
        None
    };
    let count = if version >= 6 { reader.count()? } else { 0 };
    if count > reader.bytes.len().saturating_sub(reader.at) / 56 {
        return None;
    }
    let mut variants = Vec::with_capacity(count);
    for _ in 0..count {
        let points = [
            reader.point()?,
            reader.point()?,
            reader.point()?,
            reader.point()?,
        ];
        variants.push(PortalVariant {
            points,
            mask: reader.u64()?,
        });
    }
    if version < 10 {
        // TS3W empties the variants of older sections.
        variants.clear();
    }
    Some(PortalObject {
        id: u64::from(id),
        owner,
        number,
        ends: [first, second],
        cost,
        extra,
        other_extra,
        tag,
        waypoint,
        waypoint_position,
        sides,
        flags: flags as u8,
        door,
        permissions,
        variants,
    })
}

/// Read an area record and resolve its portal references.
fn area(reader: &mut Reader, version: u32, lookup: &Portals) -> Option<Area> {
    let portals = (0..reader.count()?)
        .map(|_| Some(Some(Arc::clone(lookup.get(&reader.u32()?)?))))
        .collect::<Option<Vec<_>>>()?;
    let internal = (0..reader.count()?)
        .map(|_| lookup.get(&reader.u32()?).cloned())
        .collect::<Option<Vec<_>>>()?;
    let components = (0..reader.count()?)
        .map(|_| reader.u16())
        .collect::<Option<Vec<_>>>()?;
    let links = (0..reader.count()?)
        .map(|_| {
            (0..reader.count()?)
                .map(|_| {
                    Some(PortalLink {
                        portal: reader.u16()?,
                        weight: reader.f32()?,
                    })
                })
                .collect::<Option<Vec<_>>>()
        })
        .collect::<Option<Vec<_>>>()?;
    let ready = version >= 6 && reader.u8()? != 0;
    Some(Area {
        connected: ready,
        portals,
        internal,
        components,
        links,
    })
}

impl LotPortals {
    /// Reads the tables from LOT_LOCATION bytes; `special` is the lot kind
    /// (`Lot+0x408 == 1 && +0x40C == 0x50`) that picks the lot area.
    /// `None` for a layout TS3W would refuse, or for routing versions before
    /// 7 whose placement fields OpenHood does not read.
    pub(crate) fn read(bytes: &[u8], special: bool) -> Option<Self> {
        let mut header = Reader { bytes, at: 8 };
        let version = header.u32()?;
        if !(7..=11).contains(&version) {
            return None;
        }
        let placement_size = usize::try_from(header.u32()?).ok()?;
        let placement_end = HEADER_SIZE.checked_add(placement_size)?;
        let mut reader = Reader {
            bytes: bytes.get(..placement_end)?,
            at: HEADER_SIZE,
        };
        let portal_size = usize::try_from(reader.u32()?).ok()?;
        let portals = read_portals(bytes.get(placement_end..)?.get(..portal_size)?)?;
        let lot_id = reader.u64()?;
        reader.skip(4)?;
        let internal_count = reader.u32()?;
        let edge_count = reader.u32()?;
        let main_entrance = reader.u32()? as i32;
        let front_doors = [reader.u32()? as i32, reader.u32()? as i32];
        let base_level = reader.u32()? as i32;
        let current = reader.u8()? != 0;
        let reset = reader.u8()? != 0;
        let flags_8d = [false, reader.u8()? != 0];
        let mut matrices = [[[0.0; 4]; 4]; 2];
        for value in matrices.iter_mut().flatten().flatten() {
            *value = reader.f32()?;
        }
        let local_to_world = std::array::from_fn(|i| matrices[1][i / 4][i % 4]);
        reader.skip(4)?; // the shape kind
        reader.shape()?;
        if version >= 11 && reader.u32()? != 0 {
            reader.shape()?;
        }
        let portal_list = (0..reader.count()?)
            .map(|_| portals.get(&reader.u32()?).cloned())
            .collect::<Option<Vec<_>>>()?;
        let areas = (0..reader.count()?)
            .map(|_| area(&mut reader, version, &portals))
            .collect::<Option<Vec<_>>>()?;
        let edge_waypoints = (0..reader.count()?)
            .map(|_| Some((reader.u32()?, reader.u8()?)))
            .collect::<Option<_>>()?;
        let edge_flags = (0..reader.count()?)
            .map(|_| Some((reader.u32()?, reader.u32()?)))
            .collect::<Option<_>>()?;
        reader.skip(4 * (version.min(10) as usize - 7))?; // +0x160..+0x168

        let lot_area = if special { 5 } else { 4 };
        (reader.at == reader.bytes.len()).then_some(Self {
            geometry: super::geometry::LotGeometry::read(bytes),
            connectivity: Arc::new(LotConnectivity {
                lot_id,
                internal_count,
                edge_count,
                edge_waypoints,
                edge_flags,
                main_entrance,
                front_doors,
                base_level,
                portal_list,
                tunnels_built: current && !reset,
                flags_8d,
                areas,
                matrices,
                shared_area: lot_area,
                ..LotConnectivity::default()
            }),
            main_entrance,
            local_to_world,
            lot_area,
        })
    }

    /// The connectivity of this copy alone.
    pub(crate) fn connectivity_mut(&mut self) -> &mut LotConnectivity {
        Arc::make_mut(&mut self.connectivity)
    }

    /// Front-door queries address the lot-wide list, independently of boundary exits.
    #[cfg(any(native_stubs, test))]
    pub(crate) fn front_door(&self, mode: u32) -> u64 {
        let [calculated, selected] = self.connectivity.front_doors;
        let lookup = |index| {
            self.connectivity
                .portal_list
                .get(usize::try_from(index).ok()?)
        };
        match mode {
            0 => lookup(selected).or_else(|| lookup(calculated)),
            1 => lookup(selected),
            2 => lookup(calculated),
            _ => None,
        }
        .map_or(0, |door| door.owner)
    }

    /// Physical neighbours, independent of route permissions, locks and direction.
    #[cfg(any(native_stubs, test))]
    pub(crate) fn adjacent_rooms(&self, area: u16) -> Option<Vec<u32>> {
        self.connectivity.areas.get(usize::from(area))?;
        let mut rooms = std::collections::BTreeSet::new();
        for portal in self.area_portals(area).filter(|p| !p.shared_ends()) {
            for side in portal.sides {
                if side != u16::MAX && side != area {
                    rooms.insert(side.saturating_sub(16) as i16);
                }
            }
        }
        Some(rooms.into_iter().map(|room| room as u32).collect())
    }

    /// The portal of `area.+0x04[index]`.
    pub(crate) fn portal(&self, area: u16, index: u16) -> Option<&PortalObject> {
        self.connectivity.portal(area, index)
    }

    /// The portals of an area, in table order.
    pub(crate) fn area_portals(&self, area: u16) -> impl Iterator<Item = &PortalObject> {
        self.connectivity
            .areas
            .get(usize::from(area))
            .into_iter()
            .flat_map(|area| area.portals.iter().filter_map(Option::as_deref))
    }

    /// Check whether the saved area links are usable. Stale data requires
    /// rebuilding either the tables or this area's links.
    pub(crate) fn area_current(&self, area: u16) -> bool {
        self.connectivity.tunnels_built
            && self
                .connectivity
                .areas
                .get(usize::from(area))
                .map_or(true, |area| area.connected)
    }
}

/// The placement section of LOT_LOCATION with only the portals that `kept`
/// numbers anew. The building is gone, so the lot has no inner portal, and
/// every area waits for its links. `None` for tables that
/// [`LotPortals::read`] cannot read either.
#[cfg(any(native_stubs, test))]
pub(crate) fn keep_portals(bytes: &[u8], kept: &HashMap<u32, u32>) -> Option<Vec<u8>> {
    let mut header = Reader { bytes, at: 8 };
    let version = header.u32()?;
    if !(7..=11).contains(&version) {
        return None;
    }
    let size = usize::try_from(header.u32()?).ok()?;
    let mut reader = Reader {
        bytes: bytes.get(..HEADER_SIZE.checked_add(size)?)?,
        at: HEADER_SIZE,
    };
    // Portal section size, lot, unknown word.
    reader.skip(4 + 8 + 4)?;
    let mut output = reader.bytes[..reader.at].to_vec();
    reader.skip(4)?;
    output.extend(0_u32.to_le_bytes());
    // Edge portals, entrance, front doors, base level, flags, both matrices
    // and the kind of the shape.
    let frame = reader.at;
    reader.skip(5 * 4 + 3 + 2 * 64 + 4)?;
    reader.shape()?;
    if version >= 11 && reader.u32()? != 0 {
        reader.shape()?;
    }
    output.extend(&reader.bytes[frame..reader.at]);
    let list = |reader: &mut Reader, output: &mut Vec<u8>| {
        let ids = (0..reader.count()?)
            .map(|_| reader.u32())
            .collect::<Option<Vec<_>>>()?;
        let ids: Vec<_> = ids.iter().filter_map(|id| kept.get(id)).collect();
        output.extend(u32::try_from(ids.len()).ok()?.to_le_bytes());
        output.extend(ids.into_iter().flat_map(|id| id.to_le_bytes()));
        Some(())
    };
    list(&mut reader, &mut output)?;
    let areas = reader.count()?;
    output.extend(u32::try_from(areas).ok()?.to_le_bytes());
    for _ in 0..areas {
        list(&mut reader, &mut output)?;
        list(&mut reader, &mut output)?;
        let components = reader.count()?;
        reader.skip(components.checked_mul(2)?)?;
        for _ in 0..reader.count()? {
            let links = reader.count()?;
            reader.skip(links.checked_mul(6)?)?;
        }
        reader.skip(1)?;
        // No component, no link, not ready.
        output.extend([0; 4 + 4 + 1]);
    }
    output.extend(&reader.bytes[reader.at..]);
    Some(output)
}

/// Read the portal section's version and count, then each portal's ID
/// (`1..=count`) and body.
fn read_portals(section: &[u8]) -> Option<Portals> {
    let mut reader = Reader {
        bytes: section,
        at: 0,
    };
    let version = reader.u32()?;
    if !(5..=10).contains(&version) {
        return None;
    }
    let count = reader.count()?;
    if count > section.len().saturating_sub(reader.at) / 90 {
        return None;
    }
    let mut portals = HashMap::with_capacity(count);
    for _ in 0..count {
        let id = reader.u32()?;
        if id == 0 || id as usize > count {
            return None;
        }
        if portals
            .insert(id, Arc::new(portal(&mut reader, version, id)?))
            .is_some()
        {
            return None;
        }
    }
    (reader.at == section.len()).then_some(portals)
}

/// A single lot and its current route filter.
pub(crate) struct LotPortalWorld<'a> {
    pub(crate) lot: &'a LotPortals,
    pub(crate) path_type: Option<u32>,
    pub(crate) world: &'a super::world::SavedSearchWorld<'a>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(bytes: &mut Vec<u8>, x: f32, z: f32, level: i32) {
        bytes.extend(x.to_le_bytes());
        bytes.extend(z.to_le_bytes());
        bytes.extend(level.to_le_bytes());
    }

    fn word(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend(value.to_le_bytes());
    }

    /// A version 10 portal record with one variant.
    fn portal_record(bytes: &mut Vec<u8>, id: u32, owner: u64, sides: [u16; 2], flags: u16) {
        word(bytes, id);
        bytes.extend(owner.to_le_bytes());
        word(bytes, 0x1000 + id);
        point(bytes, 1.0, 2.0, 0);
        point(bytes, 3.0, 4.0, 1);
        bytes.extend(2.5f32.to_le_bytes());
        word(bytes, 42);
        bytes.extend([9, 0, 0, 0, 0, 0, 0, 0]);
        word(bytes, 0);
        bytes.extend([0x28, 0xB8, 0, 0, 0, 0, 0, 0]);
        bytes.extend(sides[0].to_le_bytes());
        bytes.extend(sides[1].to_le_bytes());
        bytes.extend(flags.to_le_bytes());
        bytes.extend(0x0000_0001_0000_0080u64.to_le_bytes());
        word(bytes, 0x0081_4006);
        bytes.extend(8.5f32.to_le_bytes());
        bytes.extend(7.25f32.to_le_bytes());
        word(bytes, 0);
        word(bytes, 1);
        for level in 0..4 {
            point(bytes, 5.0, 6.0, level);
        }
        bytes.extend(0x200u64.to_le_bytes());
    }

    fn lot_location(version: u32, current: u8, ready: u8) -> Vec<u8> {
        let mut placement = Vec::new();
        placement.extend(0x77u64.to_le_bytes());
        placement.extend([0; 12]);
        word(&mut placement, 1); // main entrance
        word(&mut placement, 0); // default front door
        word(&mut placement, 1); // selected front door
        word(&mut placement, 0); // base level
        placement.extend([current, 0, 0]);
        placement.extend([0; 128]);
        word(&mut placement, 0);
        // Shape with one reference.
        placement.extend([0; 20]);
        word(&mut placement, 1);
        word(&mut placement, 9);
        placement.extend([0; 24]);
        if version >= 11 {
            word(&mut placement, 0);
        }
        word(&mut placement, 2);
        word(&mut placement, 1);
        word(&mut placement, 2);
        // Areas: five empty, then area 5 with both portals.
        word(&mut placement, 6);
        for _ in 0..5 {
            placement.extend([0; 16]);
            placement.push(1);
        }
        word(&mut placement, 2);
        word(&mut placement, 1);
        word(&mut placement, 2);
        word(&mut placement, 0);
        word(&mut placement, 1);
        placement.extend(1u16.to_le_bytes());
        word(&mut placement, 2);
        bytes_links(&mut placement);
        placement.push(ready);
        word(&mut placement, 1);
        word(&mut placement, 0x2a);
        placement.push(7);
        word(&mut placement, 2);
        for value in [4, 88] {
            word(&mut placement, 0x4a);
            word(&mut placement, value);
        }
        placement.extend(vec![0; 4 * (version.min(10) as usize - 7)]);

        let mut portals = Vec::new();
        word(&mut portals, 10);
        word(&mut portals, 2);
        portal_record(&mut portals, 2, 0xAA, [5, 3], 2);
        portal_record(&mut portals, 1, 0xBB, [5, 0xFFFF], 1);

        let mut bytes = Vec::new();
        word(&mut bytes, 5);
        word(&mut bytes, 2);
        word(&mut bytes, version);
        word(&mut bytes, placement.len() as u32 + 4);
        word(&mut bytes, portals.len() as u32);
        bytes.extend(placement);
        bytes.extend(portals);
        bytes
    }

    fn bytes_links(placement: &mut Vec<u8>) {
        word(placement, 1);
        placement.extend(1u16.to_le_bytes());
        placement.extend(1.0f32.to_le_bytes());
        word(placement, 1);
        placement.extend(0u16.to_le_bytes());
        placement.extend(1.0f32.to_le_bytes());
    }

    #[test]
    fn a_portal_that_stays_alone_keeps_its_place_in_every_list() {
        for version in [7, 10, 11] {
            let bytes = lot_location(version, 1, 1);
            let old = LotPortals::read(&bytes, false).unwrap();
            let mut cleared = keep_portals(&bytes, &HashMap::from([(2, 1)])).unwrap();
            let size = cleared.len() as u32 - 16;
            cleared[12..16].copy_from_slice(&size.to_le_bytes());
            let mut portals = Vec::new();
            word(&mut portals, 10);
            word(&mut portals, 1);
            portal_record(&mut portals, 1, 0xAA, [5, 3], 2);
            cleared[16..20].copy_from_slice(&(portals.len() as u32).to_le_bytes());
            cleared.extend(portals);
            let lot = LotPortals::read(&cleared, false).unwrap();
            assert_eq!(lot.connectivity.portal_list.len(), 1);
            assert_eq!(lot.connectivity.portal_list[0].owner, 0xAA);
            assert_eq!(lot.connectivity.areas.len(), 6);
            let area = &lot.connectivity.areas[5];
            assert_eq!(area.portals.len(), 1);
            assert!(area.internal.is_empty() && area.links.is_empty() && !area.connected);
            assert_eq!(lot.main_entrance, old.main_entrance);
            assert_eq!(lot.local_to_world, old.local_to_world);
            let kept = |lot: &LotPortals| lot.connectivity.edge_flags.clone();
            assert_eq!(kept(&lot), kept(&old));
        }
    }

    #[test]
    fn rejects_unknown_portals_in_lot_and_internal_lists() {
        let mut bytes = lot_location(10, 1, 1);
        let header = [2u32, 1, 2, 6].map(u32::to_le_bytes).concat();
        let count = bytes
            .windows(header.len())
            .position(|v| v == header)
            .unwrap();
        bytes[count + 4..count + 8].copy_from_slice(&3u32.to_le_bytes());
        assert!(LotPortals::read(&bytes, false).is_none());

        // Move the second external entry into the internal list, then
        // make only that internal reference invalid.
        let mut bytes = lot_location(10, 1, 1);
        let area = count + 16 + 5 * 17;
        bytes[area..area + 4].copy_from_slice(&1u32.to_le_bytes());
        bytes[area + 8..area + 12].copy_from_slice(&1u32.to_le_bytes());
        bytes[area + 12..area + 16].copy_from_slice(&2u32.to_le_bytes());
        let lot = LotPortals::read(&bytes, false).unwrap();
        assert_eq!(lot.connectivity.areas[5].internal[0].owner, 0xAA);
        bytes[area + 12..area + 16].copy_from_slice(&3u32.to_le_bytes());
        assert!(LotPortals::read(&bytes, false).is_none());
    }

    #[test]
    fn rejects_truncation_and_duplicate_object_keys() {
        let mut bytes = lot_location(10, 1, 1);
        for len in 0..bytes.len() {
            assert!(LotPortals::read(&bytes[..len], false).is_none());
        }
        let second = bytes.len() - 158;
        bytes[second..second + 4].copy_from_slice(&2u32.to_le_bytes());
        assert!(LotPortals::read(&bytes, false).is_none());
    }

    #[test]
    fn front_doors_index_the_lot_list_and_only_auto_mode_falls_back() {
        let mut lot = LotPortals::read(&lot_location(10, 1, 1), true).unwrap();
        assert_eq!(lot.front_door(0), 0xAA);
        assert_eq!(lot.front_door(1), 0xAA);
        assert_eq!(lot.front_door(2), 0xBB);
        assert_eq!(lot.front_door(3), 0);
        for invalid in [-1, 2] {
            lot.connectivity_mut().front_doors[1] = invalid;
            assert_eq!(lot.front_door(1), 0);
            assert_eq!(lot.front_door(0), 0xBB);
        }
        lot.connectivity_mut().front_doors[0] = -1;
        assert_eq!(lot.front_door(0), 0);
    }

    #[test]
    fn adjacent_rooms_use_both_ends_and_ignore_direction_cost_and_shared_exits() {
        let mut lot = LotPortals::read(&lot_location(10, 1, 1), true).unwrap();
        lot.connectivity_mut().resize_areas(23);
        let area = &mut lot.connectivity_mut().areas[17];
        for (sides, flags) in [
            ([17, 22], 1),
            ([19, 17], 0),
            ([17, 19], 0),
            ([17, 17], 0),
            ([3, 17], 0),
            ([17, 16], 0),
            ([17, 20], 2),
            ([17, u16::MAX], 0),
        ] {
            area.portals.push(Some(Arc::new(PortalObject {
                sides,
                flags,
                cost: 1.0e6,
                ..PortalObject::default()
            })));
        }
        assert_eq!(lot.adjacent_rooms(17), Some(vec![0, 3, 6]));
        assert_eq!(lot.adjacent_rooms(18), Some(vec![]));
        assert_eq!(lot.adjacent_rooms(23), None);
    }

    #[test]
    fn reads_the_saved_area_table_and_portals() {
        for version in [10, 11] {
            let lot = LotPortals::read(&lot_location(version, 1, 1), true).unwrap();
            assert_eq!((lot.lot_area, lot.main_entrance), (5, 1));
            assert_eq!(lot.connectivity.lot_id, 0x77);
            assert_eq!(lot.connectivity.edge_waypoints[&0x2a], 7);
            assert_eq!(lot.connectivity.edge_flags[&0x4a], 88);
            assert_eq!(lot.connectivity.portal_list[0].owner, 0xBB);
            assert_eq!(lot.connectivity.portal_list[1].owner, 0xAA);
            assert_eq!(lot.connectivity.areas[5].components, [1]);
            let world = &lot.connectivity;
            assert_eq!(world.area_count(), 6);
            assert_eq!((world.portal_count(5), world.link_group_count(5)), (2, 2));
            assert_eq!((world.links(5, 0), world.links(5, 1)), (vec![1], vec![0]));
            let first = world.portal(5, 0).unwrap();
            assert_eq!((first.id, first.owner, first.sides), (1, 0xBB, [5, 0xFFFF]));
            assert!(first.one_way());
            assert_eq!((first.number, first.extra, first.tag), (0x1001, 42, 0xb828));
            assert_eq!(first.waypoint, 0x0081_4006);
            assert_eq!(first.waypoint_position, [8.5, 7.25]);
            let second = world.portal(5, 1).unwrap();
            assert_eq!((second.owner, second.cost), (0xAA, 2.5));
            assert!(second.shared_ends());
            assert_eq!(second.permissions, 0x0000_0001_0000_0080);
            assert_eq!(second.ends[1].level, 1);
            assert_eq!(second.variants.len(), 1);
            assert_eq!(second.variants[0].points[3].level, 3);
            assert_eq!(second.variants[0].mask, 0x200);
            assert_eq!(world.portal(5, 2), None);
            assert!(lot.area_current(5));
        }
    }

    /// Such portals are open to every path and have no door and no variants.
    #[test]
    fn reads_the_portals_of_the_oldest_shipped_worlds() {
        let mut section = Vec::new();
        word(&mut section, 5);
        word(&mut section, 2);
        for (id, owner) in [(2, 0xAA), (1, 0xBB)] {
            let mut record = Vec::new();
            portal_record(&mut record, id, owner, [5, 3], 2);
            // The permissions are one word, which the game skips.
            record.splice(74..82, 7u32.to_le_bytes());
            record.truncate(90);
            section.extend(record);
        }
        let portals = read_portals(&section).unwrap();
        let portal = &portals[&1];
        assert_eq!((portal.owner, portal.cost, portal.tag), (0xBB, 2.5, 0xb828));
        assert_eq!((portal.sides, portal.flags), ([5, 3], 2));
        assert_eq!(portal.permissions, u64::MAX);
        assert_eq!(portal.waypoint, 0x0081_4006);
        assert_eq!(portal.waypoint_position, [8.5, 7.25]);
        assert_eq!(portal.door, None);
        assert!(portal.variants.is_empty());
        section.pop();
        assert!(read_portals(&section).is_none());
        section[0] = 4;
        assert!(read_portals(&section).is_none());
    }

    #[test]
    fn stale_areas_need_refresh() {
        for (current, ready) in [(0, 1), (1, 0)] {
            let lot = LotPortals::read(&lot_location(10, current, ready), false).unwrap();
            assert_eq!(lot.lot_area, 4);
            assert!(!lot.area_current(5));
        }
    }

    #[test]
    #[ignore = "requires OPENHOOD_TEST_SAVE_WORLD pointing to the Aurora Skies P01 save"]
    fn reads_every_saved_lot_table() {
        use oh_dbpf::Package;
        use oh_formats::types;
        let file = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("save");
        let package = Package::open(std::path::PathBuf::from(file)).unwrap();
        let mut lots = 0;
        let mut door = None;
        for entry in package
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == types::LOT_LOCATION)
        {
            let bytes = package.read(entry).unwrap();
            let lot = LotPortals::read(&bytes, false)
                .unwrap_or_else(|| panic!("lot {:016X}", entry.tgi.instance));
            lots += 1;
            for area in 0..lot.connectivity.areas.len() as u16 {
                for portal in lot.area_portals(area) {
                    if portal.owner == 0x880f_00e0_9464_10b0 {
                        door = Some((entry.tgi.instance, portal.cost));
                    }
                }
            }
        }
        assert_eq!(lots, 84);
        assert_eq!(door, Some((0xae66_0050_4969_0af0, 1.0)));
    }
}
