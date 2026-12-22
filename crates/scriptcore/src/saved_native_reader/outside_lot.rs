//! ScriptCore's lot water flag and the search used for an off-screen spawn.

use crate::route_plan::Unsupported;

type Point = [f32; 2];
type Place = (u32, [f32; 3]);
type Answer<T> = Result<T, Unsupported>;

/// Before the lot descriptor stored the sea flag, loading a lot tested its
/// ground-level perimeter vertices. Interior depressions do not set it.
fn wet_edge(
    [width, depth]: [u32; 2],
    sea: f32,
    mut height: impl FnMut([u32; 2]) -> Answer<f64>,
) -> Answer<bool> {
    for z in 0..=depth {
        if height([0, z])? < f64::from(sea) || height([width, z])? < f64::from(sea) {
            return Ok(true);
        }
    }
    for x in 1..width {
        if height([x, 0])? < f64::from(sea) || height([x, depth])? < f64::from(sea) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// No managed type filter or ordering is involved. Any confirmed hit is
/// sufficient, even if another body has an unresolved shape.
fn occupied(records: impl IntoIterator<Item = (bool, Option<bool>)>) -> Answer<bool> {
    let mut result = Ok(false);
    for (shown, inside) in records {
        if !shown {
            continue;
        }
        match inside {
            Some(true) => return Ok(true),
            Some(false) => {}
            None => result = Err(Unsupported),
        }
    }
    result
}

/// Step out one metre from each edge midpoint. If all four probes still
/// land on lots, the last edge supplies the search line anyway.
fn line(
    corners: [Point; 4],
    mut on_lot: impl FnMut(Point) -> Answer<bool>,
) -> Answer<(Point, Point)> {
    for i in 0..4 {
        let [x, z] = corners[i];
        let [u, v] = corners[(i + 1) % 4];
        let (dx, dz) = (u - x, v - z);
        let norm = (f64::from(dz).powi(2) + f64::from(dx).powi(2)).sqrt();
        if !(norm.is_finite() && norm > 0.) {
            return Err(Unsupported);
        }
        let inverse = norm.recip() as f32;
        let normal = [-dz * inverse, dx * inverse];
        let point = [(x + u) * 0.5 + normal[0], (z + v) * 0.5 + normal[1]];
        if !on_lot(point)? || i == 3 {
            return Ok((point, [normal[1], -normal[0]]));
        }
    }
    unreachable!()
}

fn find(
    corners: [Point; 4],
    far: Point,
    previous: u32,
    on_lot: impl FnMut(Point) -> Answer<bool>,
    mut ground: impl FnMut(Point) -> Answer<f32>,
    mut blocked: impl FnMut([f32; 3]) -> Answer<bool>,
) -> Answer<Option<Place>> {
    let (start, step) = line(corners, on_lot)?;
    let limit = far[0].min(far[1]) as u32;
    // The stored value is the index of the last success. Both 0 and 1
    // address the centre, then +1, -1, +2, -2, ... along the edge.
    for index in previous.wrapping_add(1)..limit {
        let distance = (index >> 1) as f32;
        let offset = if index & 1 == 0 { distance } else { -distance };
        let x = start[0] + step[0] * offset;
        let z = start[1] + step[1] * offset;
        let point = [x, ground([x, z])?, z];
        if !blocked(point)? {
            return Ok(Some((index, point)));
        }
    }
    Ok(None)
}

#[cfg(native_stubs)]
pub(crate) use mounted::{find_place, partially_in_sea};

#[cfg(native_stubs)]
mod mounted {
    use oh_dbpf::{Package, Tgi};
    use oh_formats::{lot, types};
    use std::ffi::c_void;

    use super::super::{
        ground_height, record_unimplemented, with_query_cache, RangeRecord, Reader, READERS,
    };
    use super::{find, occupied, wet_edge, Answer, Unsupported};
    use crate::{pond_water::NO_WATER, route_search::world_lot::LotView, save_resource_scope};

    /// A missing lot is an ordinary result for both APIs. A known lot
    /// whose resources cannot be resolved is a diagnostic instead.
    fn query<T: Copy>(
        id: u64,
        entry: &'static str,
        missing: T,
        run: impl FnOnce(&Reader, &Package) -> Answer<T>,
    ) -> T {
        let execute = || {
            let readers = READERS.lock().map_err(|_| Unsupported)?;
            let Some(reader) = readers.active.as_ref().filter(|r| r.lot_ids.contains(&id)) else {
                return Ok(missing);
            };
            let package = save_resource_scope::active_package()
                .map_err(|_| Unsupported)?
                .ok_or(Unsupported)?;
            run(reader, &package)
        };
        execute().unwrap_or_else(|Unsupported| {
            record_unimplemented(entry);
            missing
        })
    }

    pub(crate) fn partially_in_sea(id: u64) -> i8 {
        i8::from(query(
            id,
            "World_GetLotIsPartiallyInSea",
            true,
            |reader, package| sea_flag(reader, package, id),
        ))
    }
    fn sea_flag(reader: &Reader, package: &Package, id: u64) -> Answer<bool> {
        let read = |key| {
            let entry = package
                .entries()
                .iter()
                .find(|e| e.tgi == key)
                .ok_or(Unsupported)?;
            package.read(entry).map_err(|_| Unsupported)
        };
        let bytes = read(Tgi {
            type_id: types::LDES,
            group: 0,
            instance: id,
        })?;
        let lot = lot::parse_description(&bytes).map_err(|_| Unsupported)?;
        if lot.version >= 58 {
            return Ok(*lot.tail.get(9).ok_or(Unsupported)? != 0);
        }
        if lot.houseboat || (lot.class, lot.subtype) == (1, Some(0x50)) {
            return Ok(false);
        }
        let sea = reader
            .routing
            .as_ref()
            .ok_or(Unsupported)?
            .sea_level
            .unwrap_or(NO_WATER)
            - lot.origin[1];
        let bytes = read(lot::floors::height_grid_key(id))?;
        let heights = lot::floors::HeightGrid::parse(&bytes).map_err(|_| Unsupported)?;
        let layer = lot.level_range[0]
            .checked_neg()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or(Unsupported)?;
        wet_edge(lot.dimensions, sea, |p| {
            heights
                .height(p.map(|v| v as f32), layer)
                .ok_or(Unsupported)
        })
    }

    /// Same unit-sphere body query as GetObjectsInRange, including the
    /// lowered sample of a human capsule. No proxy lookup is involved.
    fn body_in_range(
        reader: &Reader,
        guid: u64,
        record: &RangeRecord,
        point: [f32; 3],
    ) -> Option<bool> {
        let (inside, _) = record.answer(point, 1.);
        if inside.is_some() || !matches!(record, RangeRecord::Unshaped(_)) {
            return inside;
        }
        // A pure effect or a transformed model can have a physical body
        // even when no managed range-query record was reconstructed.
        reader
            .route_body_center(guid)
            .ok()
            .flatten()
            .and_then(|centre| super::super::record_in_range(centre, 0., point, 1., 0.))
    }

    fn search(
        reader: &Reader,
        package: &Package,
        id: u64,
        previous: u32,
    ) -> Answer<Option<super::Place>> {
        let routing = reader.routing.as_ref().ok_or(Unsupported)?;
        let [_, _, max_x, max_z] = routing.extents.ok_or(Unsupported)?;
        let corners = LotView::read(package, id).ok_or(Unsupported)?.corners();
        let on_lot = |[x, z]: super::Point| {
            for lot in &routing.lots {
                if !lot.contains_world_xz([x, 0., z]) {
                    continue;
                }
                let view = LotView::read(package, lot.id()).ok_or(Unsupported)?;
                if view.contains(view.local([x, 0., z])) {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        let ground = |[x, z]: super::Point| ground_height(reader, package, x, z).ok_or(Unsupported);
        with_query_cache(reader, |cache| {
            let range = cache.range(reader);
            // The managed range cache holds scripted objects. Native-only
            // bodies and newly joined objects participate in this test too.
            let extra: Vec<_> = reader
                .world
                .iter()
                .filter(|obj| {
                    obj.spatial.physics_visible_for_los.is_some()
                        && obj.spatial.query_visible
                        && !range.spatial.contains_key(&obj.guid)
                        && reader
                            .dynamic
                            .get(&obj.guid)
                            .map_or(true, |object| object.manager.is_some())
                })
                .map(|obj| (obj.guid, RangeRecord::new(reader, obj.guid)))
                .collect();
            find(corners, [max_x, max_z], previous, on_lot, ground, |point| {
                let evaluate = |i: usize| {
                    (
                        range.visible[i],
                        body_in_range(reader, range.guids[i], &range.records[i], point),
                    )
                };
                let others = extra
                    .iter()
                    .map(|(guid, record)| (true, body_in_range(reader, *guid, record, point)));
                match range.grid.candidates(point, 1.) {
                    Some(indices) => occupied(
                        indices
                            .into_iter()
                            .map(|i| evaluate(i as usize))
                            .chain(others),
                    ),
                    None => occupied((0..range.records.len()).map(evaluate).chain(others)),
                }
            })
        })
    }

    /// # Safety
    /// Non-null pointers must designate writable managed references to
    /// a UInt32 and a Vector3 respectively. Only the UInt32 is read.
    #[allow(unsafe_code)]
    pub(crate) unsafe fn find_place(id: u64, index: *mut c_void, out: *mut c_void) -> i8 {
        if index.is_null() || out.is_null() {
            return 0;
        }
        let index = index.cast::<u32>();
        let previous = unsafe { index.read_unaligned() };
        let Some((next, position)) =
            query(id, "World_FindPlaceOutsideLot", None, |reader, package| {
                search(reader, package, id, previous)
            })
        else {
            return 0;
        };
        unsafe {
            out.cast::<[u8; 12]>()
                .write_unaligned(crate::native::write_vector3(position));
            index.write_unaligned(next);
        }
        1
    }

    #[cfg(test)]
    #[test]
    fn stored_flag_overrides_the_water_plane_and_search_uses_the_lot_transform() {
        let package = crate::route_search::world_lot::tests::lot_package(0., [0, 0]);
        let mut routing = crate::saved_world_routing::routing_fixture(0, false);
        routing.extents = Some([0., 0., 16., 16.]);
        routing.sea_level = Some(100.);
        let _guard = super::super::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lots = vec![crate::saved_lot_groups::SavedLotBinding {
            id: 0x77,
            editable: 1,
            reserved: 0,
        }];
        let _world = super::super::SavedNativeReader::mount(
            oh_world::native_objects::NativeObjects::from_saved([]).unwrap(),
            [],
            Vec::new(),
            0x99,
            lots,
            Default::default(),
            Some(routing),
        )
        .unwrap();
        let active = READERS.lock().unwrap();
        let reader = active.active.as_ref().unwrap();
        assert_eq!(sea_flag(reader, &package, 0x77), Ok(false));
        assert_eq!(
            search(reader, &package, 0x77, 0),
            Ok(Some((1, [-1., -100., 1.])))
        );
        assert_eq!(
            search(reader, &package, 0x77, 1),
            Ok(Some((2, [-1., -100., 2.])))
        );

        let entry = package
            .entries()
            .iter()
            .find(|e| e.tgi.type_id == types::LDES)
            .unwrap();
        let mut data = package.read(entry).unwrap().into_owned();
        let tail = data.len() - lot::parse_description(&data).unwrap().tail.len();
        data[tail + 9] = 1;
        let mut writer = oh_dbpf::PackageWriter::new();
        writer.add(entry.tgi, &data, false).unwrap();
        let wet = Package::from_bytes(writer.finish().unwrap()).unwrap();
        assert_eq!(sea_flag(reader, &wet, 0x77), Ok(true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOT: [Point; 4] = [[10., 20.], [10., 28.], [20., 28.], [20., 20.]];

    #[test]
    fn first_query_and_retries_walk_the_edge_in_alternating_order() {
        for (cursor, index, z) in [
            (u32::MAX, 0, 24.),
            (0, 1, 24.),
            (1, 2, 25.),
            (2, 3, 23.),
            (3, 4, 26.),
        ] {
            let result = find(
                LOT,
                [64., 64.],
                cursor,
                |_| Ok(false),
                |_| Ok(4.5),
                |_| Ok(false),
            );
            assert_eq!(result, Ok(Some((index, [9., 4.5, z]))));
        }
    }

    #[test]
    fn chooses_the_first_edge_outside_every_lot_and_keeps_the_last_if_all_are_occupied() {
        let expected = [[9., 24.], [15., 29.], [21., 24.], [15., 19.]];
        for occupied in 0..=4 {
            let mut seen = Vec::new();
            let result = find(
                LOT,
                [64., 64.],
                0,
                |p| {
                    seen.push(p);
                    Ok(seen.len() <= occupied)
                },
                |_| Ok(0.),
                |_| Ok(false),
            );
            let chosen = occupied.min(3);
            assert_eq!(seen, &expected[..=chosen]);
            let [x, z] = expected[chosen];
            assert_eq!(result, Ok(Some((1, [x, 0., z]))));
        }
    }

    #[test]
    fn candidates_use_the_selected_tangent_and_their_own_ground_heights() {
        let mut tested = Vec::new();
        let result = find(
            LOT,
            [64., 64.],
            0,
            |p| Ok(p == [9., 24.]),
            |[x, z]| Ok(x + z),
            |p| {
                tested.push(p);
                Ok(tested.len() < 3)
            },
        );
        assert_eq!(tested, [[15., 44., 29.], [16., 45., 29.], [14., 43., 29.]]);
        assert_eq!(result, Ok(Some((3, [14., 43., 29.]))));
    }

    #[test]
    fn far_edge_minimum_is_truncated_and_exclusive() {
        let mut count = 0;
        let result = find(
            LOT,
            [4.75, 8.],
            0,
            |_| Ok(false),
            |_| Ok(0.),
            |_| {
                count += 1;
                Ok(true)
            },
        );
        assert_eq!(result, Ok(None));
        assert_eq!(count, 3);
        assert_eq!(
            find(
                LOT,
                [100., 4.75],
                3,
                |_| Ok(false),
                |_| panic!(),
                |_| panic!()
            ),
            Ok(None)
        );
        assert_eq!(
            find(
                LOT,
                [64., 64.],
                0,
                |_| Ok(false),
                |_| Err(Unsupported),
                |_| panic!()
            ),
            Err(Unsupported)
        );
    }

    #[test]
    fn the_unit_outward_normal_and_tangent_follow_a_rotated_lot() {
        let lot = [[12., 10.], [15., 14.], [23., 8.], [20., 4.]];
        let result = find(lot, [64., 64.], 1, |_| Ok(false), |_| Ok(1.), |_| Ok(false));
        let Some((index, [x, y, z])) = result.unwrap() else {
            panic!()
        };
        assert_eq!((index, y), (2, 1.));
        assert!((x - 13.3).abs() < 1e-5);
        assert!((z - 13.4).abs() < 1e-5);
    }

    #[test]
    fn legacy_sea_test_only_reads_perimeter_vertices_and_uses_strict_depth() {
        for low in [[0, 0], [0, 2], [3, 1], [2, 0], [3, 2], [1, 2], [1, 1]] {
            let result = wet_edge([3, 2], 1., |p| Ok(if p == low { 0.5 } else { 1. }));
            assert_eq!(result, Ok(low != [1, 1]));
        }
        assert_eq!(wet_edge([3, 2], 1., |_| Err(Unsupported)), Err(Unsupported));
    }

    #[test]
    fn a_confirmed_blocker_resolves_uncertainty_and_hidden_bodies_do_not_block() {
        assert_eq!(occupied([(false, None), (true, Some(false))]), Ok(false));
        assert_eq!(occupied([(true, None), (true, Some(true))]), Ok(true));
        assert_eq!(
            occupied([(true, None), (false, Some(true))]),
            Err(Unsupported)
        );
    }

    #[cfg(native_stubs)]
    #[test]
    #[allow(unsafe_code)]
    fn missing_lot_preserves_both_managed_values() {
        let _guard = super::super::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(partially_in_sea(0), 1);
        let mut index = 27u32;
        let mut position = [1f32, 2., 3.];
        let result = unsafe {
            find_place(
                0,
                std::ptr::addr_of_mut!(index).cast(),
                std::ptr::addr_of_mut!(position).cast(),
            )
        };
        assert_eq!(result, 0);
        assert_eq!((index, position), (27, [1., 2., 3.]));
    }
}
