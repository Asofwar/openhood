//! Construction owners and style keys in the current lot snapshot.

use super::{build::key, query, resource, LotView, READERS};
use crate::route_search::world_lot::LotPoint;
use anyhow::{Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{self, managers, ModularStairPlacement},
    types,
};
use std::{collections::BTreeMap, ffi::c_void};

fn at_position<T: Default>(
    entry: &'static str,
    position: [f32; 3],
    f: impl FnOnce(&Package, &LotView, LotPoint, i32) -> Result<T>,
) -> T {
    if !position.into_iter().all(f32::is_finite) {
        return T::default();
    }
    let run = || -> Result<T> {
        let Some(package) = crate::save_resource_scope::active_package()? else {
            return Ok(T::default());
        };
        let readers = READERS.lock().map_err(|_| anyhow::anyhow!("world lock"))?;
        let Some(reader) = readers.active.as_ref().filter(|r| r.routing.is_some()) else {
            return Ok(T::default());
        };
        super::super::lot_queries::with_world(reader, Some(&package), |world| {
            let Some(view) = world.lot_containing(position[0], position[2])? else {
                return Ok(Ok(T::default()));
            };
            let p = view.local(position);
            let level = view.floor_level(p)?;
            Ok(f(&package, view, p, level))
        })
        .ok()
        .context("lot below position")?
    };
    run().unwrap_or_else(|_| {
        super::record_unimplemented(entry);
        T::default()
    })
}

fn pool_table(package: &Package, id: u64) -> Result<BTreeMap<i16, u64>> {
    let Some(bytes) = resource(package, key(id, managers::POOLS_TYPE, 0))? else {
        return Ok(BTreeMap::new());
    };
    Ok(managers::pool_rooms(&bytes)?)
}

fn room_ids(id: u64) -> Vec<i32> {
    query("World_GetPoolRoomsImpl", id, |_, package| {
        Ok(pool_table(package, id)?
            .into_keys()
            .filter(|&room| room != 0)
            .map(i32::from)
            .collect())
    })
}

fn export_rooms(ids: &[i32], original: bool) -> Result<*mut c_void> {
    if original {
        crate::native::safearray::allocate(ids)
    } else {
        let words: Vec<_> = ids.iter().map(|&room| room as u32).collect();
        crate::slots::allocate_words(&words)
    }
}

pub(crate) fn pool_rooms(id: u64, original: bool) -> *mut c_void {
    export_rooms(&room_ids(id), original).unwrap_or_else(|_| {
        super::record_unimplemented("World_GetPoolRoomsImpl");
        std::ptr::null_mut()
    })
}

pub(crate) fn pool_below(point: [f32; 3]) -> u64 {
    at_position(
        "World_GetPoolObjectIdForPoolBelowPositionImpl",
        point,
        |package, view, p, level| {
            let tile = [p.x, p.z].map(|c| i32::from(c.floor() as i32 as i8));
            if !matches!(
                view.foundation_kind(tile, level)
                    .ok()
                    .context("pool foundation")?,
                Some(3 | 6)
            ) {
                return Ok(0);
            }
            let bytes =
                resource(package, lot::rooms::definition_key(view.id, 2))?.context("pool rooms")?;
            let rooms = lot::rooms::parse(&bytes)?;
            let layer = view.layer(level).context("pool level")?;
            let Some(room) = rooms
                .room_in_sector(tile, layer, 0)
                .filter(|r| !matches!(*r, 0 | -1))
            else {
                return Ok(0);
            };
            Ok(pool_table(package, view.id)?
                .get(&room)
                .copied()
                .unwrap_or_default())
        },
    )
}

fn stack_member(stacks: &[Vec<u64>], guid: u64, cap: bool) -> Option<u64> {
    stacks.iter().find_map(|stack| {
        let i = stack.iter().position(|&member| member == guid)?;
        if cap {
            stack.last().copied()
        } else {
            stack.get(i.checked_sub(1)?).copied()
        }
    })
}

pub(crate) fn chimney_cap(lot: u64, owner: u64) -> u64 {
    query(
        "World_ChimneyCapObjectFromFireplaceObjectImpl",
        lot,
        |_, package| {
            let Some(bytes) = resource(package, key(lot, managers::CHIMNEYS_TYPE, 0))? else {
                return Ok(0);
            };
            Ok(stack_member(&managers::chimney_stacks(&bytes)?, owner, true).unwrap_or_default())
        },
    )
}

pub(crate) fn fireplace(lot: u64, owner: u64) -> u64 {
    // The manager resolves the preceding catalog object. The 1.67.2 export
    // clears both words of the return value after that lookup, even on a hit.
    query(
        "World_FireplaceObjectFromChimneyObjectImpl",
        lot,
        |reader, package| {
            let Some(bytes) = resource(package, key(lot, managers::CHIMNEYS_TYPE, 0))? else {
                return Ok(());
            };
            for chain in managers::chimney_stacks(&bytes)? {
                let Some(prev) = stack_member(std::slice::from_ref(&chain), owner, false) else {
                    continue;
                };
                let Some(product) = reader
                    .world
                    .handle_for_guid(prev)
                    .and_then(|h| reader.world.get(h))
                    .and_then(|o| o.catalog)
                    .filter(|key| key.type_id == types::OBJD)
                else {
                    continue;
                };
                let data = match resource(package, product)? {
                    Some(data) => Some(data),
                    None => super::finishes::catalog_resource(product)?,
                };
                if let Some(data) = data {
                    if oh_formats::objd::routing(&data)?.build_categories & (1 << 6) != 0 {
                        break;
                    }
                }
            }
            Ok(())
        },
    );
    0
}

fn on_flight(stair: &ModularStairPlacement, position: [f32; 2], level: i32) -> bool {
    let (a, b) = (stair.from, stair.to);
    if !(b.level..=a.level).contains(&level) {
        return false;
    }
    let signs = match stair.orientation {
        0 => [1., -1.],
        2 => [-1., -1.],
        4 => [-1., 1.],
        6 => [1., 1.],
        _ => return false,
    };
    let first = [a.x, a.z];
    let last = [b.x, b.z];
    (0..2).all(|i| {
        let distance = position[i] * signs[i];
        distance + 0.0001 > first[i] * signs[i] && distance - 0.0001 < last[i] * signs[i]
    })
}

fn keys(point: [f32; 3]) -> [Option<Tgi>; 2] {
    at_position(
        "World_StairsGetProductInformation",
        point,
        |package, view, p, level| {
            let Some(data) = resource(package, key(view.id, lot::MODULAR_STAIRS_TYPE, 0))? else {
                return Ok([None; 2]);
            };
            let groups = lot::parse_modular_stair_groups(&data)?;
            let Some(group) = groups
                .iter()
                .find(|g| on_flight(&g.placement, [p.x, p.z], level))
            else {
                return Ok([None; 2]);
            };
            let data =
                resource(package, key(view.id, types::LOT_KEYS, 0))?.context("stair keys")?;
            let keys = lot::parse_key_table(&data)?.keys;
            let product = keys.get(&group.style.catalog).copied();
            let preset = group
                .style
                .finishes
                .and_then(|finish| keys.get(&finish[2]).copied());
            Ok([product, preset])
        },
    )
}

fn bounds(view: &LotView, stair: &ModularStairPlacement) -> Result<[[f32; 3]; 2]> {
    let (a, b) = (stair.from, stair.to);
    let point = LotPoint {
        x: a.x,
        z: a.z,
        y: 0.,
    };
    let y = view
        .routing_floor(point, a.level, true)
        .ok()
        .context("stair floor")?;
    let [x, z] = view.world_xz([a.x, a.z]);
    let [u, v] = view.world_xz([b.x, b.z]);
    Ok([[x.min(u), y, z.min(v)], [x.max(u), y, z.max(v)]])
}

fn extents(owner: u64) -> Option<[[f32; 3]; 2]> {
    if owner == 0 {
        return None;
    }
    let lot = READERS
        .lock()
        .ok()?
        .active
        .as_ref()?
        .locations
        .get(&owner)?
        .lot;
    query(
        "World_StairsGetFloorCoverExtents",
        lot,
        |reader, package| {
            let Some(stair) = reader
                .routing
                .as_ref()
                .and_then(|r| r.modular_stair(lot, owner))
                .filter(|s| s.id != 0)
            else {
                return Ok(None);
            };
            let Some(obj) = reader
                .world
                .handle_for_guid(owner)
                .and_then(|h| reader.world.get(h))
            else {
                return Ok(None);
            };
            if obj.location.is_none() {
                return Ok(None);
            }
            let view = LotView::read(package, lot).context("stair lot")?;
            bounds(&view, stair).map(Some)
        },
    )
}

/// Both pointers refer to managed out ResourceKey values.
#[allow(unsafe_code)]
pub(crate) unsafe fn product(point: [f32; 3], first: *mut c_void, second: *mut c_void) {
    let values = keys(point);
    for (out, k) in [first, second].into_iter().zip(values) {
        if !out.is_null() {
            // SAFETY: the caller supplied writable storage for one 16-byte key.
            unsafe {
                out.cast::<[u8; 16]>()
                    .write_unaligned(crate::resources::managed_key_bytes(k))
            };
        }
    }
}

/// Missing owners leave both managed out vectors untouched.
#[allow(unsafe_code)]
pub(crate) unsafe fn cover(owner: u64, first: *mut c_void, second: *mut c_void) {
    let Some(values) = extents(owner) else {
        return;
    };
    for (out, v) in [first, second].into_iter().zip(values) {
        if !out.is_null() {
            // SAFETY: the caller supplied writable storage for one 12-byte vector.
            unsafe { out.cast::<[f32; 3]>().write_unaligned(v) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::lot::ModularStairPoint;
    #[test]
    fn chain_queries_only_cross_adjacent_links() {
        let stacks = [vec![5, 6, 7], vec![9, 10]];
        assert_eq!(stack_member(&stacks, 6, true), Some(7));
        assert_eq!(stack_member(&stacks, 6, false), Some(5));
        assert_eq!(stack_member(&stacks, 9, false), None);
        assert_eq!(stack_member(&stacks, 99, true), None);
    }

    #[test]
    #[allow(unsafe_code)]
    fn original_pool_rooms_owns_a_signed_i4_safearray() -> Result<()> {
        use crate::native::safearray;
        assert!(export_rooms(&[], true)?.is_null());
        let ids = [i32::from(i16::MIN), -3, 7, i32::from(i16::MAX)];
        let array = export_rooms(&ids, true)?;
        // SAFETY: this test owns the returned VT_I4 array until destroy.
        let copied = unsafe { safearray::read::<i32>(array) };
        // SAFETY: the caller releases its owned array exactly once.
        unsafe { safearray::destroy(array) };
        assert_eq!(copied, Some(Some(ids.to_vec())));
        Ok(())
    }

    #[test]
    fn stair_floor_extents_use_one_height_and_cover_the_centre_of_the_flight() {
        let package = crate::route_search::world_lot::tests::lot_package(0., [0, 0]);
        let view = LotView::read(&package, 0x77).unwrap();
        let mut stair = ModularStairPlacement {
            id: 1,
            owner: 3,
            orientation: 0,
            from: ModularStairPoint {
                x: 0.,
                z: 2.,
                level: 1,
            },
            to: ModularStairPoint {
                x: 2.,
                z: 1.,
                level: 0,
            },
            state: None,
        };
        assert!(on_flight(&stair, [1., 1.5], 0));
        assert!(on_flight(&stair, [2., 1.], 1));
        assert!(!on_flight(&stair, [1., 1.5], 2));
        assert!(!on_flight(&stair, [2.001, 1.], 0));
        assert_eq!(bounds(&view, &stair).unwrap(), [[0., 8., 1.], [2., 8., 2.]]);
        stair.orientation = 4;
        std::mem::swap(&mut stair.from.x, &mut stair.to.x);
        std::mem::swap(&mut stair.from.z, &mut stair.to.z);
        assert!(on_flight(&stair, [1., 1.5], 1));
    }
}
