//! The portal tables of a saved lot as the planner reads them: the portal
//! objects of the LOT_LOCATION portal section (`0x62C920`, `0x64F590`) and
//! the area table `LotRouting+0x90` of its placement section (`0x6236D0`,
//! `0x622CB0`, `0x622100`).
//!
//! [`LotPortalWorld`] answers [`PortalTable`], [`PortalAreas`] and
//! [`PortalCostWorld`] over one lot. The connectivity refresh `0x63D2F0` is
//! exact while the saved tables are current; recomputing them (`0x63CB90`,
//! `0x6339F0`) is not ported and records a failure. The link resolution
//! `0x633FA0`, the portal state `0x64F2C0` and the point test `0x6338A0`
//! belong to sibling work and record a failure as well. The Russian
//! specification is the "Таблицы порталов участка" section of
//! `docs/scriptcore/RouteSearch.md`.

use std::{cell::Cell, collections::HashMap};

use super::planner::{
    portal_cost::{PortalCostWorld, PortalObject, PortalTable, PortalVariant},
    portal_neighbors::PortalAreas,
    portal_search::{NodePoint, PortalContext},
};

/// Size of the LOT_LOCATION header before the placement section.
const HEADER_SIZE: usize = 16;
/// `0x633FA0`: no linked portal.
const NO_LINK: u16 = 0xFFFF;

/// One record of the area table (0x44 bytes in TS3W).
#[derive(Clone, Debug, Default, PartialEq)]
struct Area {
    /// `+0x00`: the links below are current.
    ready: bool,
    /// `+0x04..+0x08`: portal IDs, resolved through the portal table.
    portals: Vec<u32>,
    /// `+0x34`: per portal, the `(portal index, cost)` entries of its group.
    links: Vec<Vec<(u16, f32)>>,
}

/// The saved portal tables of one lot.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LotPortals {
    /// `LotRouting+0x8C`: the area table is current (`0x63CB90` keeps it).
    current: bool,
    /// `LotRouting+0x14`: index of the main entrance portal, `-1` for none.
    pub(crate) main_entrance: i32,
    /// `LotRouting+0xE0..+0x110`: lot-to-world rows.
    pub(crate) local_to_world: [f32; 16],
    /// `LotRouting+0x16C`: the lot's own area, 4 (5 on a special lot).
    pub(crate) lot_area: u16,
    portals: HashMap<u32, PortalObject>,
    areas: Vec<Area>,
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

    /// `0x8077A0` and `0x80B2C0`: a placement shape — lot and owner,
    /// a float, references, two words and the bounds.
    fn shape(&mut self) -> Option<()> {
        self.skip(20)?;
        let references = self.count()?;
        self.skip(references.checked_mul(4)?)?;
        self.skip(8 + 16)
    }
}

/// `0x64F590` for portal section versions 6 and later.
fn portal(reader: &mut Reader, version: u32, id: u32) -> Option<PortalObject> {
    let owner = reader.u64()?;
    reader.skip(4)?; // +0x10
    let first = reader.point()?;
    let second = reader.point()?;
    let cost = reader.f32()?;
    // +0x30, the two side records +0x34..+0x46.
    reader.skip(4 + 2 + 2 + 2 + 2 + 4 + 2 + 2 + 2 + 2)?;
    let sides = [reader.u16()?, reader.u16()?];
    let flags = reader.u16()?;
    let permissions = reader.u64()?;
    reader.skip(12)?; // +0x4C..+0x54
    if version >= 10 {
        reader.skip(4)?; // +0x6C
    }
    let count = reader.count()?;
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
        ends: [first, second],
        cost,
        sides,
        flags: flags as u8,
        permissions,
        variants,
    })
}

/// `0x622CB0`: one area record.
fn area(reader: &mut Reader, version: u32) -> Option<Area> {
    let portals = (0..reader.count()?)
        .map(|_| reader.u32())
        .collect::<Option<Vec<_>>>()?;
    let second = reader.count()?;
    reader.skip(second.checked_mul(4)?)?; // +0x14
    let pending = reader.count()?;
    reader.skip(pending.checked_mul(2)?)?; // +0x24
    let links = (0..reader.count()?)
        .map(|_| {
            (0..reader.count()?)
                .map(|_| Some((reader.u16()?, reader.f32()?)))
                .collect::<Option<Vec<_>>>()
        })
        .collect::<Option<Vec<_>>>()?;
    let ready = version >= 6 && reader.u8()? != 0;
    Some(Area {
        ready,
        portals,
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
        reader.skip(8 + 12)?; // instance, +0x08..+0x10
        let main_entrance = reader.u32()? as i32;
        reader.skip(8 + 4)?; // +0x18, +0x1C, +0x40
        let current = reader.u8()? != 0;
        let reset = reader.u8()? != 0;
        reader.skip(1 + 64)?; // +0x8E, the world-to-lot matrix
        let mut local_to_world = [0.0; 16];
        for value in &mut local_to_world {
            *value = reader.f32()?;
        }
        reader.skip(4)?; // the shape kind
        reader.shape()?;
        if version >= 11 && reader.u32()? != 0 {
            reader.shape()?;
        }
        let lot_portals = reader.count()?;
        reader.skip(lot_portals.checked_mul(4)?)?;
        let areas = (0..reader.count()?)
            .map(|_| area(&mut reader, version))
            .collect::<Option<Vec<_>>>()?;
        let pairs = reader.count()?;
        reader.skip(pairs.checked_mul(5)?)?; // +0x120
        let pairs = reader.count()?;
        reader.skip(pairs.checked_mul(8)?)?; // +0x140
        reader.skip(4 * (version.min(10) as usize - 7))?; // +0x160..+0x168

        let portals = read_portals(bytes.get(placement_end..)?.get(..portal_size)?)?;
        let known = |id: &u32| portals.contains_key(id);
        if !areas.iter().all(|area| area.portals.iter().all(known)) {
            return None;
        }
        (reader.at == reader.bytes.len()).then_some(Self {
            current: current && !reset,
            main_entrance,
            local_to_world,
            lot_area: if special { 5 } else { 4 },
            portals,
            areas,
        })
    }

    /// The portal of `area.+0x04[index]`.
    pub(crate) fn portal(&self, area: u16, index: u16) -> Option<&PortalObject> {
        let id = self
            .areas
            .get(usize::from(area))?
            .portals
            .get(usize::from(index))?;
        self.portals.get(id)
    }

    /// The portals of an area, in table order.
    pub(crate) fn area_portals(&self, area: u16) -> impl Iterator<Item = &PortalObject> {
        self.areas
            .get(usize::from(area))
            .into_iter()
            .flat_map(|area| area.portals.iter().filter_map(|id| self.portals.get(id)))
    }

    /// `0x63D2F0` before its recomputation: whether the area's links are
    /// usable as saved. False means TS3W would rebuild the tables
    /// (`0x63CB90`) or the area's links (`0x6339F0`).
    pub(crate) fn area_current(&self, area: u16) -> bool {
        self.current
            && self
                .areas
                .get(usize::from(area))
                .map_or(true, |area| area.ready)
    }
}

/// `0x62C920`: the portal section — version, count, then per portal its ID
/// (1..=count) and its body.
fn read_portals(section: &[u8]) -> Option<HashMap<u32, PortalObject>> {
    let mut reader = Reader {
        bytes: section,
        at: 0,
    };
    let version = reader.u32()?;
    if !(6..=10).contains(&version) {
        return None;
    }
    let count = reader.count()?;
    let mut portals = HashMap::with_capacity(count);
    for _ in 0..count {
        let id = reader.u32()?;
        if id == 0 || id as usize > count {
            return None;
        }
        portals.insert(id, portal(&mut reader, version, id)?);
    }
    (reader.at == section.len()).then_some(portals)
}

/// One lot's portal tables for a search with the plan's path type.
pub(crate) struct LotPortalWorld<'a> {
    pub(crate) lot: &'a LotPortals,
    /// `+0x00` of the plan parameters.
    pub(crate) path_type: Option<u32>,
    pub(crate) failed: &'a Cell<bool>,
}

impl PortalTable for LotPortalWorld<'_> {
    fn portal(&self, area: u16, index: u16) -> Option<&PortalObject> {
        self.lot.portal(area, index)
    }
}

impl PortalAreas for LotPortalWorld<'_> {
    fn refresh_area(&self, _: &PortalContext, area: u16) {
        if !self.lot.area_current(area) {
            self.failed.set(true);
        }
    }

    fn area_count(&self) -> usize {
        self.lot.areas.len()
    }

    fn link_group_count(&self, area: u16) -> usize {
        self.lot
            .areas
            .get(usize::from(area))
            .map_or(0, |area| area.links.len())
    }

    fn links(&self, area: u16, portal: u16) -> Vec<u16> {
        self.lot
            .areas
            .get(usize::from(area))
            .and_then(|area| area.links.get(usize::from(portal)))
            .map_or_else(Vec::new, |group| {
                group.iter().map(|&(index, _)| index).collect()
            })
    }

    fn portal_count(&self, area: u16) -> usize {
        self.lot
            .areas
            .get(usize::from(area))
            .map_or(0, |area| area.portals.len())
    }

    /// `0x633FA0` is ported by sibling work.
    fn find_link(&self, _: &PortalContext, _: u16, _: NodePoint) -> u16 {
        self.failed.set(true);
        NO_LINK
    }
}

impl PortalCostWorld for LotPortalWorld<'_> {
    fn path_type(&self) -> Option<u32> {
        self.path_type
    }

    /// `0x64F2C0` is ported by sibling work.
    fn portal_state(&self, _: &PortalObject, _: bool) -> u32 {
        self.failed.set(true);
        0
    }

    /// `0x6338A0` is ported by sibling work.
    fn point_open(&self, _: &PortalContext, _: NodePoint) -> bool {
        self.failed.set(true);
        true
    }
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
        word(bytes, 0);
        point(bytes, 1.0, 2.0, 0);
        point(bytes, 3.0, 4.0, 1);
        bytes.extend(2.5f32.to_le_bytes());
        word(bytes, 0);
        bytes.extend([0x28, 0xB8, 0, 0, 0, 0, 0, 0]);
        word(bytes, 0);
        bytes.extend([0x28, 0xB8, 0, 0, 0, 0, 0, 0]);
        bytes.extend(sides[0].to_le_bytes());
        bytes.extend(sides[1].to_le_bytes());
        bytes.extend(flags.to_le_bytes());
        bytes.extend(0x0000_0001_0000_0080u64.to_le_bytes());
        bytes.extend([0; 12]);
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
        placement.extend([0; 12]);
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
        placement.extend([0; 5]);
        word(&mut placement, 0);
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
    fn reads_the_saved_area_table_and_portals() {
        for version in [10, 11] {
            let lot = LotPortals::read(&lot_location(version, 1, 1), true).unwrap();
            assert_eq!((lot.lot_area, lot.main_entrance), (5, 1));
            let failed = Cell::new(false);
            let world = LotPortalWorld {
                lot: &lot,
                path_type: Some(0x100),
                failed: &failed,
            };
            assert_eq!(world.area_count(), 6);
            assert_eq!((world.portal_count(5), world.link_group_count(5)), (2, 2));
            assert_eq!((world.links(5, 0), world.links(5, 1)), (vec![1], vec![0]));
            let first = world.portal(5, 0).unwrap();
            assert_eq!((first.id, first.owner, first.sides), (1, 0xBB, [5, 0xFFFF]));
            assert!(first.one_way());
            let second = world.portal(5, 1).unwrap();
            assert_eq!((second.owner, second.cost), (0xAA, 2.5));
            assert!(second.shared_ends());
            assert_eq!(second.permissions, 0x0000_0001_0000_0080);
            assert_eq!(second.ends[1].level, 1);
            assert_eq!(second.variants.len(), 1);
            assert_eq!(second.variants[0].points[3].level, 3);
            assert_eq!(second.variants[0].mask, 0x200);
            assert_eq!(world.portal(5, 2), None);
            world.refresh_area(&PortalContext::default(), 5);
            assert!(!failed.get());
        }
    }

    #[test]
    fn stale_tables_fail_the_refresh() {
        for (current, ready) in [(0, 1), (1, 0)] {
            let lot = LotPortals::read(&lot_location(10, current, ready), false).unwrap();
            assert_eq!(lot.lot_area, 4);
            let failed = Cell::new(false);
            let world = LotPortalWorld {
                lot: &lot,
                path_type: None,
                failed: &failed,
            };
            world.refresh_area(&PortalContext::default(), 5);
            assert!(failed.get());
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
            for area in 0..lot.areas.len() as u16 {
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
