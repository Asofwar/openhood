//! The height that a road bridge gives to a point.
//!
//! The load of a world sets up every bridge before a script can ask: the
//! straight line between the outer routing slots of the bridge object replaces
//! the saved spline, unless the spline keeps its shape. The three slots also
//! give the profile of the deck.

use super::{Reader, OUTSIDE_WORLD_HEIGHT};
use crate::{
    route_plan::Unsupported,
    route_search::height::bridge::{deck_height, footprint_holds, routing_slots},
};

/// The deck or the `ground` under it, whichever is higher. `None` where no
/// bridge holds the point.
pub(super) fn height(
    reader: &Reader,
    point: [f32; 2],
    ground: impl FnOnce() -> Option<f32>,
) -> Result<Option<f32>, Unsupported> {
    let Some(routing) = &reader.routing else {
        return Ok(None);
    };
    let Some(roads) = &routing.roads else {
        return Ok(None);
    };
    let bridge = roads.bridge_for_point(
        point,
        |object| routing_slots(&reader.world, object),
        |object| footprint_holds(&reader.world, &reader.footprints, object, point),
    )?;
    let Some(bridge) = bridge else {
        return Ok(None);
    };
    let ground = ground().ok_or(Unsupported)?;
    // A bridge at the border of the world reaches over it, its height does not.
    if ground == OUTSIDE_WORLD_HEIGHT {
        return Ok(Some(ground));
    }
    // A bridge without a profile has the surface below it as its deck, which
    // is the sea where that is higher than the ground.
    let deck = bridge.slots.and_then(|slots| deck_height(slots, point));
    Ok(Some(
        deck.or(routing.sea_level)
            .map_or(ground, |deck| deck.max(ground)),
    ))
}

#[cfg(test)]
mod tests;
