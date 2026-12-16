//! Reconcile the enabled routing-slot pairs of one owner with its live portals.
use super::super::{record_unimplemented_in, Reader, READERS};
use crate::{
    route_plan::Unsupported,
    route_search::{
        world::RouteFilter,
        world_lot::{LotPoint, LotView},
        world_slots::local_matrix,
    },
};
use oh_formats::{
    lot_routing::{PortalCost, PortalEndpoint as End},
    types,
};
use oh_world::native_objects::NativeTransform;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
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
            _ => {
                let key = key.filter(|k| k.type_id == types::OBJD && k.group == 0)?;
                [
                    ("PoolHelper", Self::Pool),
                    ("PoolLadder", Self::Ladder),
                    ("StairsHelper", Self::Stairs),
                    ("PlatformHelper", Self::Platform),
                    ("FountainHelper", Self::Fountain),
                ]
                .into_iter()
                .find_map(|(name, kind)| {
                    (crate::clip_ids::name_hash(name.as_bytes()) == key.instance).then_some(kind)
                })
            }
        }
    }
    fn one_way(self) -> bool {
        matches!(self, Self::Board | Self::Slide)
    }
    fn cost(self) -> f32 {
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

struct Generated {
    pair: PortalCost,
    permissions: u64,
    variants: Vec<([End; 4], u64)>,
}

impl Generated {
    fn new(view: &LotView, kind: Kind, pair: PortalCost, pets: bool) -> Result<Self, Unsupported> {
        let mut generated = Self {
            pair,
            permissions: u64::MAX,
            variants: Vec::new(),
        };
        if !pets || kind == Kind::Ladder {
            return Ok(generated);
        }
        generated.permissions = if kind == Kind::Fountain { 0 } else { 0x7ff };
        if kind.one_way() {
            return Ok(generated);
        }
        let a = pair.start;
        let b = pair.end;
        let dx = b.x - a.x;
        let dz = b.z - a.z;
        let norm = dx * dx + dz * dz;
        if norm <= 0. || !norm.is_finite() {
            return Ok(generated);
        }
        let inv = crate::estimates::inverse_sqrt(norm, 2);
        let shift = |p: End, d: f32| End {
            x: p.x + d * (dx * inv),
            z: p.z + d * (dz * inv),
            ..p
        };
        // Four offsets run along the portal axis. The return leg starts at
        // the opposite endpoint, so its offsets have the opposite sign.
        let offsets: &[([f32; 4], u64)] = match kind {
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
        let inside = |p: End| {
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
        };
        for &([s, e, t, u], mask) in offsets {
            let points = [shift(a, s), shift(b, e), shift(b, -t), shift(a, -u)];
            if kind == Kind::Stairs
                || (inside(points[1])?
                    && inside(points[2])?
                    && !inside(points[0])?
                    && !inside(points[3])?)
            {
                generated.variants.push((points, mask));
            }
        }
        Ok(generated)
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
    let pose = reader.world.world_pose(owner).ok_or(Unsupported)?;
    let pets = crate::resources::installed_product_flags() & 0x200 != 0;
    super::obstruction::query_world(reader, RouteFilter::default(), |world| {
        let view = world.lot(lot).ok_or(Unsupported)?;
        let end = |i: usize| -> Result<End, Unsupported> {
            let [x, y, z, _] = local_matrix(&slots[i])[3];
            let position = pose
                .compose_child(NativeTransform {
                    position: [x, y, z],
                    rotation: [0., 0., 0., 1.],
                    parent: None,
                })
                .position;
            let p = view.local(position);
            Ok(End {
                x: p.x,
                z: p.z,
                level: view.nearest_level(p, false)?,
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
            generated.push(Generated::new(view, kind, pair, pets)?);
        }
        Ok(Some(generated))
    })
}

fn reconcile(reader: &mut Reader, owner: u64, explicit: u8) -> Result<bool, Unsupported> {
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
        if kind == Kind::Stairs
            && object.has_slots()
            && !reader
                .routing
                .as_ref()
                .is_some_and(|w| w.stair_portals_unchanged(lot, owner))
        {
            return Err(Unsupported);
        }
        return Ok(false);
    };
    let Some(generated) = generate(reader, owner, lot, kind, key)? else {
        return Ok(false);
    };
    let routing = reader.routing.as_mut().ok_or(Unsupported)?;
    let mut saved: Vec<_> = routing.portals_for_owner(lot, owner).copied().collect();
    let mut changed = false;
    for candidate in generated {
        if let Some(i) = saved.iter().position(|p| matches_pair(p, &candidate.pair)) {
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
            0xb0c2,
            i32::from(kind.one_way()),
            candidate.permissions,
        );
        for (points, mask) in candidate.variants {
            reader.portal_edits.add_variant(handle, points, mask);
        }
        reader.portal_edits.destroy_handle(handle);
    }
    for pair in saved {
        if routing.remove_portal_pair(lot, pair) {
            reader.portal_edits.remove_pair(lot, pair);
            changed = true;
        }
    }
    Ok(changed)
}

fn matches_pair(left: &PortalCost, right: &PortalCost) -> bool {
    let close = |a: End, b: End| {
        a.level == b.level && (a.x - b.x).abs() < 0.005 && (a.z - b.z).abs() < 0.005
    };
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
        std::mem::swap(&mut b.start, &mut b.end);
        assert!(!matches_pair(&a, &b));
    }
}
