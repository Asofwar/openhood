//! RouteManager's idle check. See docs/scriptcore/RouteManager.md.

use super::{query_world, record_unimplemented_in, Reader, RouteFilter, Unsupported, READERS};

pub(crate) fn idle_at_current_location(
    guid: u64,
    ignore_ids: impl FnOnce() -> Option<Option<Vec<u64>>>,
    radius: f32,
    flags: u32,
) -> u32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    check(reader, guid, ignore_ids, radius, flags).unwrap_or_else(|refused| {
        if tracing() {
            let position = world_position(reader, guid);
            eprintln!("{}", refusal_line(guid, &refused, radius, flags, position));
        }
        record_unimplemented_in(reader, "RouteManager_IsOkToIdleAtCurrentLocation");
        0
    })
}

fn tracing() -> bool {
    std::env::var_os("OPENHOOD_ROUTE_TRACE").is_some()
}

/// The step of the check OpenHood could not answer. For `sim_range`, and
/// only while tracing, also the Sim whose range record is uncertain and its
/// distance from the query point when that can be measured.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Refusal {
    pub(super) check: &'static str,
    pub(super) other: Option<(u64, Option<f32>)>,
}

impl From<&'static str> for Refusal {
    fn from(check: &'static str) -> Self {
        Self { check, other: None }
    }
}

/// One `IDLE_FAIL` line naming the step of the check OpenHood could not answer.
fn refusal_line(
    guid: u64,
    refused: &Refusal,
    radius: f32,
    flags: u32,
    position: Option<[f32; 3]>,
) -> String {
    let check = refused.check;
    let mut line = format!(
        "IDLE_FAIL guid={guid:016X} check={check} radius={radius} flags={flags:08X} position={position:?}"
    );
    if let Some((other, distance)) = refused.other {
        line += &format!(" other={other:016X} distance={distance:?}");
    }
    line
}

// A saved slot chain composes rigid transforms. Its affine basis can
// round the child translation differently at an obstruction boundary.
fn world_position(reader: &Reader, guid: u64) -> Option<[f32; 3]> {
    reader
        .world
        .saved_world_transform(guid)
        .map(|transform| transform.position)
        .or_else(|| reader.world.transform_pose(guid).map(|pose| pose.position))
}

/// An `Err` names the refusing step: `ignore_ids`, `position`, `sim_range`,
/// `search_world` or a step of the lot-side `idle_rejection`.
pub(super) fn check(
    reader: &Reader,
    guid: u64,
    ignore_ids: impl FnOnce() -> Option<Option<Vec<u64>>>,
    radius: f32,
    flags: u32,
) -> Result<u32, Refusal> {
    if guid == 0 {
        return Ok(0);
    }
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
        .filter(|o| o.spatial.steering)
    else {
        return Ok(0);
    };
    if reader.routes.followers.contains_key(&guid) {
        return Ok(2);
    }
    let ignored = ignore_ids().ok_or("ignore_ids")?.unwrap_or_default();
    if object.transform.is_none() || reader.dynamic.get(&guid).is_some_and(|v| !v.has_transform) {
        return Ok(0);
    }
    let position = world_position(reader, guid).ok_or("position")?;
    let [x, _, z] = position;
    if let Some(roads) = reader
        .routing
        .as_ref()
        .and_then(|routing| routing.roads.as_ref())
    {
        if roads.on_road([x, z]) || roads.on_sidewalk([x, z], true) {
            return Ok(128);
        }
    }
    if reader
        .route_person_except(position, radius, &ignored, None)
        .map_err(|Unsupported| Refusal {
            check: "sim_range",
            other: tracing()
                .then(|| reader.uncertain_route_person(position, radius, &ignored))
                .flatten(),
        })?
        .is_some()
    {
        return Ok(4);
    }
    if reader.routing.is_none() {
        return Ok(0);
    }
    // The current room may differ from the cached one. Only lot and level
    // belong to the placement; the door query reads the room under the Sim.
    let location = object.location.map(|loc| {
        if let Some(placed) = reader.locations.get(&guid) {
            return (placed.lot, placed.level);
        }
        let lot = reader
            .resolved_location(guid, loc)
            .map(|(lot, _, _)| lot)
            .or_else(|| reader.lot_ids.get(&object.group).copied())
            .unwrap_or(0);
        (lot, loc.level)
    });
    query_world(reader, RouteFilter::default(), |world| {
        Ok(world.idle_rejection(position, location, &ignored, radius, flags))
    })
    .map_err(|Unsupported| "search_world")?
    .map_err(Refusal::from)
}

#[cfg(test)]
mod tests {
    use super::{refusal_line, Refusal};

    #[test]
    fn a_refusal_line_names_the_check_and_its_inputs() {
        assert_eq!(
            refusal_line(
                0x8B09_0051_4BB8_3EB0,
                &"room".into(),
                0.25,
                0x2110,
                Some([1.5, 2., -3.])
            ),
            "IDLE_FAIL guid=8B0900514BB83EB0 check=room radius=0.25 flags=00002110 \
             position=Some([1.5, 2.0, -3.0])"
        );
    }

    #[test]
    fn a_range_refusal_line_names_the_uncertain_sim_and_its_distance() {
        let refused = Refusal {
            check: "sim_range",
            other: Some((0x42, Some(0.25))),
        };
        assert_eq!(
            refusal_line(7, &refused, 0.25, 0x2110, None),
            "IDLE_FAIL guid=0000000000000007 check=sim_range radius=0.25 flags=00002110 \
             position=None other=0000000000000042 distance=Some(0.25)"
        );
    }
}
