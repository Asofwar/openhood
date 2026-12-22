//! Reconcile the enabled routing-slot pairs of one owner with its live portals.
use super::super::{record_unimplemented_in, Reader, READERS};
use crate::{
    route_plan::Unsupported,
    route_search::{
        world::RouteFilter,
        world_lot::{LotPoint, LotView},
        world_slots::local_matrix,
    },
    saved_world_routing::SavedWorldRouting,
};
use oh_formats::{
    lot::ModularStairPlacement,
    lot_routing::{PortalCost, PortalEndpoint as End},
    objd, types,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Pool,
    Ladder,
    Stairs,
    Platform,
    Board,
    Slide,
    Fountain,
}
impl Kind {
    fn resolve(explicit: u8, key: Option<oh_dbpf::Tgi>) -> Option<Self> {
        match explicit {
            3 => Some(Self::Stairs),
            5 => Some(Self::Board),
            6 => Some(Self::Slide),
            _ => Self::of_helper(key),
        }
    }

    /// The kind of an engine-made helper object, by its catalog key. The
    /// installed name table leads from the helper's name to that key.
    pub(super) fn of_helper(key: Option<oh_dbpf::Tgi>) -> Option<Self> {
        let key = key.filter(|k| k.type_id == types::OBJD && k.group == 0 && k.instance != 0)?;
        [
            ("PoolHelper", Self::Pool),
            ("PoolLadder", Self::Ladder),
            ("StairsHelper", Self::Stairs),
            ("PlatformHelper", Self::Platform),
            ("FountainHelper", Self::Fountain),
        ]
        .into_iter()
        .find_map(|(name, kind)| {
            (crate::resources::guid_by_name(Some(name)) == key.instance).then_some(kind)
        })
    }

    fn one_way(self) -> bool {
        matches!(self, Self::Board | Self::Slide)
    }
    pub(super) fn cost(self) -> f32 {
        match self {
            Self::Pool | Self::Fountain => 300.,
            Self::Ladder => 296.,
            Self::Stairs => 5.,
            Self::Platform => 6.,
            Self::Board => 295.,
            Self::Slide => 295.5,
        }
    }
    fn indices(self, len: usize) -> Option<Vec<[usize; 2]>> {
        if self.one_way() {
            return (len == 3).then(|| vec![[0, 2]]);
        }
        if len % 2 != 0 {
            return None;
        }
        Some(
            (0..len)
                .step_by(2)
                .map(|i| {
                    if self == Self::Stairs {
                        [i + 1, i]
                    } else {
                        [i, i + 1]
                    }
                })
                .collect(),
        )
    }
}

pub(super) struct Generated {
    pub(super) pair: PortalCost,
    pub(super) permissions: u64,
    pub(super) variants: Vec<([End; 4], u64)>,
}

impl Generated {
    /// `in_water` tells whether a point lies in the pool or fountain that
    /// the kind leads into.
    pub(super) fn new(
        kind: Kind,
        pair: PortalCost,
        pets: bool,
        in_water: impl Fn(End) -> Result<bool, Unsupported>,
    ) -> Result<Self, Unsupported> {
        let mut generated = Self {
            pair,
            permissions: u64::MAX,
            variants: Vec::new(),
        };
        if !pets {
            return Ok(generated);
        }
        generated.permissions = if kind == Kind::Fountain { 0 } else { 0x7ff };
        if kind.one_way() || kind == Kind::Ladder {
            return Ok(generated);
        }
        let Some(legs) = legs(pair) else {
            return Ok(generated);
        };
        let (dx, dz) = (pair.end.x - pair.start.x, pair.end.z - pair.start.z);
        let offsets: &[([f32; 4], u64)] = match kind {
            Kind::Stairs if quarters_over_landing(dx, dz) != 1. => {
                &[([0.359, 0., 0., 0.], 0xdb_0780)]
            }
            Kind::Stairs => &[
                (
                    [0.04100001, 0.43559998, 0.025399998, -0.029999971],
                    0x18_0780,
                ),
                (
                    [0.32699996, 0.07959999, 0.025399998, -0.22299999],
                    0xc3_0780,
                ),
            ],
            Kind::Platform => &[
                ([0., 0.455, 0., 0.455], 0x18_0780),
                ([0., 0.169, 0., 0.126], 0xc3_0780),
                ([-0.234, 1.212, -0.269, 1.223], 0x6780),
                ([-0.08, 0.678, -0.14, 0.661], 0x1780),
            ],
            Kind::Pool | Kind::Fountain => &[
                ([0., 0.301, -0.301, 0.41], 0x18_0780),
                ([0., -0.217, 0.19, 0.097], 0xc0_0780),
            ],
            _ => &[],
        };
        for &(offset, mask) in offsets {
            let points = legs(offset);
            if kind == Kind::Stairs
                || (in_water(points[1])?
                    && in_water(points[2])?
                    && !in_water(points[0])?
                    && !in_water(points[3])?)
            {
                generated.variants.push((points, mask));
            }
        }
        Ok(generated)
    }

    /// A passage that is there already and stays.
    pub(super) fn kept(pair: PortalCost) -> Self {
        Self {
            pair,
            permissions: u64::MAX,
            variants: Vec::new(),
        }
    }

    /// The passage of a door for people and pets. `wide` tells whether a
    /// gate has room for large animals.
    pub(super) fn door(pair: PortalCost, record: &objd::Routing, wide: bool) -> Self {
        // Bit 8 of the build categories opens the default ends to one more
        // class of path types.
        let mut permissions = 0xffff_ffff_c0e7_8fff;
        permissions |= u64::from(record.build_categories >> 8 & 1) << 26;
        let mut variants = Vec::new();
        if let Some(legs) = legs(pair) {
            variants.push((legs([0.066, 0.271, 0.066, 0.271]), 0x18_0780));
            // A wide gate that the catalog does not close to large animals.
            if record.build_categories & (1 << 3) != 0
                && wide
                && record.secondary_flags & (1 << 4) == 0
            {
                variants.push((legs([-0.325, 1.6, -0.325, 1.6]), 0x100_7780));
                variants.push((legs([-0.325, 3.5, -0.325, 3.5]), 0x2000_0780));
            }
        }
        Self {
            pair,
            permissions,
            variants,
        }
    }
}

/// Four offsets along the axis of the pair make the two points of the way
/// there and the two of the return leg. That one starts at the opposite end,
/// so its offsets have the opposite sign.
fn legs(pair: PortalCost) -> Option<impl Fn([f32; 4]) -> [End; 4]> {
    let PortalCost {
        start: a, end: b, ..
    } = pair;
    let (dx, dz) = (b.x - a.x, b.z - a.z);
    let norm = dx * dx + dz * dz;
    if norm <= 0. || !norm.is_finite() {
        return None;
    }
    let inv = crate::estimates::inverse_sqrt(norm, 2);
    let shift = move |p: End, d: f32| End {
        x: p.x + d * (dx * inv),
        z: p.z + d * (dz * inv),
        ..p
    };
    Some(move |[s, e, t, u]: [f32; 4]| [shift(a, s), shift(b, e), shift(b, -t), shift(a, -u)])
}

/// How many quarter metres a stair pair is longer than 0.83 m, to the
/// nearest whole number with ties to even. At exactly one, cats and small
/// dogs start and end elsewhere than large dogs. Every other length moves
/// only the start of the way there, alike for all of them.
fn quarters_over_landing(dx: f32, dz: f32) -> f32 {
    let length = (f64::from(dx) * f64::from(dx) + f64::from(dz) * f64::from(dz)).sqrt();
    (((length - f64::from(0.83f32)) * 4.) as f32).round_ties_even()
}

pub(super) fn in_water(view: &LotView, kind: Kind, p: End) -> Result<bool, Unsupported> {
    let point = LotPoint {
        x: p.x,
        y: 0.,
        z: p.z,
    };
    if kind == Kind::Platform {
        view.fountain(point, p.level)
    } else {
        view.in_pool(point, p.level)
    }
}

/// The level of a slot is that of the floor below it: those of a ladder lie
/// nearer to the floor above.
fn slot_level(
    view: &LotView,
    slot: LotPoint,
    terrain: impl FnOnce() -> Result<f32, Unsupported>,
) -> Result<i32, Unsupported> {
    if view.contains(slot) {
        view.floor_level(slot)
    } else {
        view.floor_level_over_terrain(slot, terrain()?)
    }
}

fn generate(
    reader: &Reader,
    owner: u64,
    lot: u64,
    kind: Kind,
    resource: oh_dbpf::Tgi,
) -> Result<Option<Vec<Generated>>, Unsupported> {
    let Some(slots) = crate::slots::find_slot_resource(resource, |bytes| {
        Ok(oh_formats::lot::parse_routing_slots(bytes)?)
    })
    .map_err(|_| Unsupported)?
    else {
        return Err(Unsupported);
    };
    let Some(pairs) = kind.indices(slots.len()) else {
        return Ok(None);
    };
    let pose = reader.world.transform_pose(owner).ok_or(Unsupported)?;
    let pets = pets_installed();
    super::obstruction::query_world(reader, RouteFilter::default(), |world| {
        let view = world.lot(lot).ok_or(Unsupported)?;
        let end = |i: usize| -> Result<End, Unsupported> {
            let [x, y, z, _] = local_matrix(&slots[i])[3];
            let position = pose.transform_point([x, y, z]);
            let p = view.local(position);
            Ok(End {
                x: p.x,
                z: p.z,
                level: slot_level(view, p, || {
                    let [x, _, z] = position;
                    world.ground_sample([x, z], 0, false, false, false)
                })?,
            })
        };
        let mut generated = Vec::new();
        for [a, b] in pairs {
            if !reader.world.slot_enabled(owner, slots[a].name_hash)
                || !reader.world.slot_enabled(owner, slots[b].name_hash)
            {
                continue;
            }
            let pair = PortalCost {
                owner,
                start: end(a)?,
                end: end(b)?,
                cost: kind.cost(),
            };
            let water = |p| in_water(view, kind, p);
            generated.push(Generated::new(kind, pair, pets, water)?);
        }
        Ok(Some(generated))
    })
}

/// The passages of a modular flight, one per lane. Such a flight has no slot
/// table of its own, its record gives the lanes.
fn flight(stair: &ModularStairPlacement, pets: bool) -> Result<Vec<Generated>, Unsupported> {
    SavedWorldRouting::stair_lanes(stair)
        .ok_or(Unsupported)?
        .into_iter()
        .map(|pair| Generated::new(Kind::Stairs, pair, pets, |_| Err(Unsupported)))
        .collect()
}

fn reconcile_flight(reader: &mut Reader, owner: u64, lot: u64) -> Result<bool, Unsupported> {
    let routing = reader.routing.as_mut().ok_or(Unsupported)?;
    let Some(stair) = routing.modular_stair(lot, owner) else {
        if routing.portals_for_owner(lot, owner).next().is_some() {
            return Err(Unsupported);
        }
        // The script of a new flight starts before its record is written, and
        // a demolished one has none. A flight of the save must have one. It
        // stays closed without it, which is no reason to end the session.
        let expected =
            !reader.dynamic.contains_key(&owner) && !reader.unmanaged.contains_key(&owner);
        if expected {
            let call = "RouteManager_AddStairPortals";
            routing.refuse_once(call, owner, "no readable record, the flight stays closed");
        }
        return Ok(false);
    };
    let generated = flight(stair, pets_installed())?;
    apply(reader, owner, lot, Kind::Stairs.into(), generated)
}

/// Put a modular flight on its lot or take it away, with its passages.
///
/// `open` tells whether the flight had passages before: a hidden one has
/// none, and putting it back leaves it closed.
pub(in crate::saved_native_reader) fn edit_flight(
    reader: &mut Reader,
    lot: u64,
    stair: ModularStairPlacement,
    present: bool,
    open: bool,
) -> Option<()> {
    let routing = reader.routing.as_mut()?;
    routing.edit_stair(lot, stair, present);
    if present && open {
        reconcile_flight(reader, stair.owner, lot).ok()?;
    } else if routing.remove_portals(lot, stair.owner) {
        reader.portal_edits.remove(lot, stair.owner);
    }
    Some(())
}

fn pets_installed() -> bool {
    crate::resources::installed_product_flags() & 0x200 != 0
}

pub(super) fn reconcile(
    reader: &mut Reader,
    owner: u64,
    explicit: u8,
) -> Result<bool, Unsupported> {
    let Some(object) = reader
        .world
        .handle_for_guid(owner)
        .and_then(|h| reader.world.get(h))
    else {
        return Ok(false);
    };
    let lot = object.group;
    if lot == reader.global_object_group
        || object.transform.is_none()
        || !reader
            .routing
            .as_ref()
            .is_some_and(|w| w.portal_locks.contains_key(&lot))
    {
        return Ok(false);
    }
    let Some(kind) = Kind::resolve(explicit, object.catalog) else {
        return Ok(false);
    };
    let Some(key) = object.slot_resource else {
        return match kind {
            Kind::Platform => super::deck_owners::relay(reader, lot, owner),
            Kind::Stairs if object.has_slots() => reconcile_flight(reader, owner, lot),
            _ => Ok(false),
        };
    };
    let Some(generated) = generate(reader, owner, lot, kind, key)? else {
        return Ok(false);
    };
    apply(reader, owner, lot, kind.into(), generated)
}

/// How [`apply`] marks new passages and what it does with the others.
#[derive(Clone, Copy)]
pub(super) struct Marks {
    pub(super) tag: u32,
    pub(super) one_way: bool,
    /// The object did not move. Passages that match nothing stay, and one at
    /// the same place matches on any level.
    pub(super) unmoved: bool,
}

impl From<Kind> for Marks {
    fn from(kind: Kind) -> Self {
        Self {
            tag: 0xb0c2,
            one_way: kind.one_way(),
            unmoved: false,
        }
    }
}

/// Keep the live passages that match a generated one, add the missing ones
/// and remove the rest.
pub(super) fn apply(
    reader: &mut Reader,
    owner: u64,
    lot: u64,
    marks: Marks,
    generated: Vec<Generated>,
) -> Result<bool, Unsupported> {
    let routing = reader.routing.as_mut().ok_or(Unsupported)?;
    let mut saved: Vec<_> = routing.portals_for_owner(lot, owner).copied().collect();
    let mut changed = false;
    for candidate in generated {
        let same = |p: &PortalCost| match marks.unmoved {
            true => same_place(p, &candidate.pair),
            false => matches_pair(p, &candidate.pair),
        };
        if let Some(i) = saved.iter().position(same) {
            saved.remove(i);
            continue;
        }
        if !routing.add_portal(lot, candidate.pair) {
            continue;
        }
        changed = true;
        let handle = reader.portal_edits.add(
            lot,
            candidate.pair,
            marks.tag,
            i32::from(marks.one_way),
            candidate.permissions,
        );
        for (points, mask) in candidate.variants {
            reader.portal_edits.add_variant(handle, points, mask);
        }
        reader.portal_edits.destroy_handle(handle);
    }
    if marks.unmoved {
        return Ok(changed);
    }
    for pair in saved {
        if routing.remove_portal_pair(lot, pair) {
            reader.portal_edits.remove_pair(lot, pair);
            changed = true;
        }
    }
    Ok(changed)
}

pub(super) fn matches_pair(left: &PortalCost, right: &PortalCost) -> bool {
    let levels = |p: &PortalCost| [p.start.level, p.end.level];
    levels(left) == levels(right) && same_place(left, right)
}

/// Matches on any level.
fn same_place(left: &PortalCost, right: &PortalCost) -> bool {
    let close = |a: End, b: End| (a.x - b.x).abs() < 0.005 && (a.z - b.z).abs() < 0.005;
    left.owner == right.owner && close(left.start, right.start) && close(left.end, right.end)
}

pub(crate) fn refresh(owner: u64, kind: u8) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    match reconcile(reader, owner, kind) {
        Ok(changed) => i8::from(changed),
        Err(_) => {
            let name = match kind {
                3 => "RouteManager_AddStairPortals",
                4 => "RouteManager_AddPlatformPortals",
                5 => "RouteManager_AddDivingBoardPortals",
                6 => "RouteManager_AddWaterSlidePortals",
                _ => "RouteManager_AddPoolPortals",
            };
            record_unimplemented_in(reader, name);
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::lot::{self, ModularStairPoint};
    #[test]
    fn enabled_pairs_follow_the_direction_of_the_slot_table() {
        assert_eq!(Kind::Stairs.indices(4).unwrap(), [[1, 0], [3, 2]]);
        assert_eq!(Kind::Slide.indices(3).unwrap(), [[0, 2]]);
        assert_eq!(Kind::Pool.indices(4).unwrap(), [[0, 1], [2, 3]]);
        assert!(Kind::Ladder.indices(3).is_none());
        assert!(Kind::Board.indices(2).is_none());
    }
    #[test]
    fn a_cost_change_does_not_replace_a_directed_portal() {
        let mut a = PortalCost::default();
        a.start.x = 1.;
        let mut b = a;
        b.cost = 19.;
        b.start.x += 0.004;
        assert!(matches_pair(&a, &b));
        b.start.level = 1;
        assert!(!matches_pair(&a, &b) && same_place(&a, &b));
        b.start.level = 0;
        std::mem::swap(&mut b.start, &mut b.end);
        assert!(!matches_pair(&a, &b));
    }

    #[test]
    #[ignore = "requires the installed game"]
    fn the_installed_name_table_names_every_helper() {
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        crate::resources::oh_xml_enable(Some(no_xml));
        for (instance, kind) in [
            (2295, Kind::Pool),
            (1603, Kind::Stairs),
            (10_003_078, Kind::Platform),
            (10_003_475, Kind::Fountain),
        ] {
            let key = oh_dbpf::Tgi {
                type_id: types::OBJD,
                group: 0,
                instance,
            };
            assert_eq!(Kind::of_helper(Some(key)), Some(kind));
            assert_eq!(Kind::resolve(0, Some(key)), Some(kind));
        }
        let door = oh_dbpf::Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 1811,
        };
        assert_eq!(Kind::of_helper(Some(door)), None);
    }

    fn stairs(start: End, end: End) -> Generated {
        let pair = PortalCost {
            owner: 1,
            start,
            end,
            cost: Kind::Stairs.cost(),
        };
        Generated::new(Kind::Stairs, pair, true, |_| unreachable!()).unwrap()
    }

    #[test]
    fn with_pets_installed_every_kind_restricts_its_default_ends() {
        let pair = PortalCost {
            end: End {
                x: 1.08,
                ..End::default()
            },
            ..PortalCost::default()
        };
        // (kind, permissions, number of variants)
        for (kind, permissions, variants) in [
            (Kind::Pool, 0x7ff, 2),
            (Kind::Ladder, 0x7ff, 0),
            (Kind::Stairs, 0x7ff, 2),
            (Kind::Platform, 0x7ff, 4),
            (Kind::Board, 0x7ff, 0),
            (Kind::Slide, 0x7ff, 0),
            (Kind::Fountain, 0, 2),
        ] {
            // Water begins halfway between the ends.
            let water = |point: End| Ok(point.x > 0.54);
            let made = Generated::new(kind, pair, true, water).unwrap();
            assert_eq!(made.permissions, permissions, "{kind:?}");
            assert_eq!(made.variants.len(), variants, "{kind:?}");
            let made = Generated::new(kind, pair, false, water).unwrap();
            assert_eq!(made.permissions, u64::MAX, "{kind:?}");
            assert!(made.variants.is_empty(), "{kind:?}");
        }
    }

    #[test]
    fn a_slot_beyond_the_lot_takes_its_level_from_the_terrain() {
        let package = crate::route_search::world_lot::tests::lot_package(0., [0, 0]);
        let view = LotView::read(&package, 0x77).unwrap();
        // The lot ends at 2 m and its origin lies at a height of 5 m.
        let at = |x, y| LotPoint { x, y, z: 0.5 };
        let inside = slot_level(&view, at(0.5, 2.75), || unreachable!());
        assert_eq!(inside, Ok(0));
        for (terrain, y, level) in [(5., 2.75, 0), (5., 3., 1), (4., 2., 1), (6., 3., 0)] {
            let beyond = slot_level(&view, at(2.5, y), || Ok(terrain));
            assert_eq!(beyond, Ok(level), "{terrain} {y}");
        }
    }

    #[test]
    fn only_a_stair_pair_of_one_step_length_has_two_pet_variants() {
        let masks = |length: f32| {
            let end = End {
                x: length,
                z: 0.,
                level: 1,
            };
            let generated = stairs(End::default(), end);
            assert_eq!(generated.permissions, 0x7ff);
            let masks = generated.variants.into_iter().map(|(_, mask)| mask);
            masks.collect::<Vec<_>>()
        };
        for length in [0.96, 1.08, 1.2] {
            assert_eq!(masks(length), [0x18_0780, 0xc3_0780], "{length}");
        }
        for length in [0.5, 0.95, 1.21, 1.58, 4.83] {
            assert_eq!(masks(length), [0xdb_0780], "{length}");
        }
    }

    #[test]
    #[ignore = "requires the Aurora Skies P01 saved world"]
    fn stair_variants_match_every_saved_stair_passage() {
        use crate::route_search::world_portals::LotPortals;
        let path = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("P01 save world");
        let package = oh_dbpf::Package::open(std::path::PathBuf::from(path)).unwrap();
        let mut found = [0; 3];
        let mut worst = 0f32;
        for entry in package.entries() {
            if entry.tgi.type_id != types::LOT_LOCATION {
                continue;
            }
            let bytes = package.read(entry).unwrap();
            let Some(lot) = LotPortals::read(&bytes, false) else {
                continue;
            };
            for portal in &lot.connectivity.portal_list {
                if portal.cost != Kind::Stairs.cost() || portal.permissions != 0x7ff {
                    continue;
                }
                let end = |i: usize| End {
                    x: portal.ends[i].x,
                    z: portal.ends[i].z,
                    level: portal.ends[i].level,
                };
                let made = stairs(end(0), end(1)).variants;
                let context = format!("{:016X} {:?}", portal.owner, portal.ends);
                assert_eq!(made.len(), portal.variants.len(), "{context}");
                found[made.len()] += 1;
                for ((points, mask), saved) in made.iter().zip(&portal.variants) {
                    assert_eq!(*mask, saved.mask, "{context}");
                    for (point, saved_point) in points.iter().zip(&saved.points) {
                        assert_eq!(point.level, saved_point.level, "{context}");
                        let gap = (point.x - saved_point.x).hypot(point.z - saved_point.z);
                        worst = worst.max(gap);
                        assert!(gap < 1e-3, "{context}: {points:?} {:?}", saved.points);
                    }
                }
            }
        }
        println!("{found:?} saved stair passages, worst gap {worst} m");
        assert_eq!(found, [0, 510, 2]);
    }

    fn record(orientation: u32, from: [f32; 2], to: [f32; 2]) -> ModularStairPlacement {
        let point = |[x, z]: [f32; 2], level| ModularStairPoint { x, z, level };
        ModularStairPlacement {
            owner: 7,
            id: 1,
            state: None,
            orientation,
            from: point(from, 1),
            to: point(to, 0),
        }
    }

    #[test]
    fn a_modular_flight_has_one_passage_per_lane_with_its_pet_variants() {
        // Sixteen steps of 0.25 m along X, two lanes across Z.
        let wide = record(0, [3., 6.], [7., 4.]);
        let made = flight(&wide, true).unwrap();
        let ends: Vec<_> = made.iter().map(|g| [g.pair.start, g.pair.end]).collect();
        let point = |x, z, level| End { x, z, level };
        let expected = [
            [point(7.626, 5.5, 0), point(2.794, 5.5, 1)],
            [point(7.626, 4.5, 0), point(2.794, 4.5, 1)],
        ];
        for (made, expected) in ends.iter().zip(expected) {
            for (made, expected) in made.iter().zip(expected) {
                assert_eq!(made.level, expected.level);
                assert!((made.x - expected.x).abs() < 1e-4, "{ends:?}");
                assert!((made.z - expected.z).abs() < 1e-4, "{ends:?}");
            }
        }
        for passage in &made {
            assert_eq!((passage.pair.owner, passage.pair.cost), (7, 5.));
            assert_eq!(passage.permissions, 0x7ff);
            assert_eq!(passage.variants.len(), 1);
            assert_eq!(passage.variants[0].1, 0xdb_0780);
        }
        // One step.
        let step = flight(&record(4, [3., 4.], [2.75, 5.]), true).unwrap();
        assert_eq!(step.len(), 1);
        assert_eq!(step[0].variants.len(), 2);
        let plain = flight(&wide, false).unwrap();
        assert!(plain
            .iter()
            .all(|g| g.permissions == u64::MAX && g.variants.is_empty()));
        assert!(flight(&record(1, [3., 6.], [7., 4.]), true).is_err());
    }

    #[test]
    #[ignore = "requires the Aurora Skies P01 saved world"]
    fn every_saved_modular_flight_gets_exactly_its_saved_passages() {
        use crate::route_search::world_portals::LotPortals;
        let path = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("P01 save world");
        let package = oh_dbpf::Package::open(std::path::PathBuf::from(path)).unwrap();
        let entry = |type_id, instance| {
            let mut entries = package.entries().iter();
            entries.find(|e| e.tgi.type_id == type_id && e.tgi.instance == instance)
        };
        let (mut flights, mut passages, mut worst) = (0, 0, 0f32);
        for lot in package.entries() {
            if lot.tgi.type_id != types::LOT_LOCATION {
                continue;
            }
            let Some(stairs) = entry(lot::MODULAR_STAIRS_TYPE, lot.tgi.instance) else {
                continue;
            };
            let table = LotPortals::read(&package.read(lot).unwrap(), false).unwrap();
            for stair in lot::parse_modular_stairs(&package.read(stairs).unwrap()).unwrap() {
                let list = table.connectivity.portal_list.iter();
                let mut saved: Vec<_> = list.filter(|p| p.owner == stair.owner).collect();
                // The order they were made in; the saved list has another one.
                saved.sort_by_key(|p| p.number);
                let made = flight(&stair, true).unwrap();
                assert_eq!(made.len(), saved.len(), "{stair:?}");
                for (made, saved) in made.iter().zip(saved) {
                    assert_eq!(made.pair.cost, saved.cost);
                    assert_eq!(made.permissions, saved.permissions);
                    assert_eq!(made.variants.len(), saved.variants.len());
                    let ends = [made.pair.start, made.pair.end];
                    let mut points: Vec<_> = ends.into_iter().zip(saved.ends).collect();
                    for ((made, mask), saved) in made.variants.iter().zip(&saved.variants) {
                        assert_eq!(*mask, saved.mask);
                        points.extend(made.iter().copied().zip(saved.points));
                    }
                    for (made, saved) in points {
                        assert_eq!(made.level, saved.level);
                        let gap = (made.x - saved.x).abs().max((made.z - saved.z).abs());
                        // The limit within which the original takes them for the same.
                        assert!(gap < 0.005, "{stair:?}: {made:?} {saved:?}");
                        worst = worst.max(gap);
                    }
                    passages += 1;
                }
                flights += 1;
            }
        }
        println!("{flights} flights, {passages} passages, worst gap {worst} m");
        assert_eq!(flights, 188);
    }
}
