//! What `OPENHOOD_ROUTE_TRACE` says about a search whose goals were all refused.

use std::fmt::Write;

use crate::route_plan::SearchRequest;

use super::{
    candidate::{LotRestriction, Refusal},
    filter::Refused,
    goal_adjustment,
    point::RoutePoint,
};

/// Append the start, the lot and up to eight rooms the goal list names, and up
/// to four reasons that left no goal, each with its count and first goal.
pub(super) fn write_refused(
    trace: &mut String,
    request: &SearchRequest<'_>,
    start: &RoutePoint,
    limit: &LotRestriction,
    refused: &[Refused],
) {
    const REASONS: usize = 4;
    const ROOMS: usize = 8;
    let [x, _, z] = start.xyz();
    let _ = write!(
        trace,
        " filter_start={x},{z},{} filter_goals={} filter_limit=",
        start.level,
        refused.iter().map(|r| r.goals).sum::<usize>()
    );
    let _ = match (limit.active, limit.lot) {
        (false, _) => write!(trace, "none"),
        (true, None) => write!(trace, "missing-lot"),
        (true, Some(lot)) if limit.rooms_active => {
            let rooms = limit.rooms.iter().take(ROOMS);
            let rooms: Vec<_> = rooms.map(i32::to_string).collect();
            let _ = write!(trace, "{lot:016X}/{}", rooms.join("+"));
            match limit.rooms.len() {
                ..=ROOMS => Ok(()),
                all => write!(trace, ",of:{all}"),
            }
        }
        (true, Some(lot)) => write!(trace, "{lot:016X}"),
    };
    if let Some(target) = goal_adjustment::target(request.goal) {
        let _ = write!(trace, " filter_target={target:016X}");
    }
    for Refused {
        reason,
        goals,
        first,
    } in refused.iter().take(REASONS)
    {
        let _ = write!(trace, " filter_refused=");
        let _ = match reason {
            Refusal::Level => write!(trace, "level"),
            Refusal::Lot(None) => write!(trace, "lot:none"),
            Refusal::Lot(Some(lot)) => write!(trace, "lot:{lot:016X}"),
            Refusal::Room(room) => write!(trace, "room:{room}"),
            Refusal::Land => write!(trace, "land"),
            Refusal::Underground => write!(trace, "underground"),
            Refusal::Pool => write!(trace, "pool"),
            Refusal::Disconnected {
                lot,
                from,
                to,
                locked,
            } => write!(
                trace,
                "{}:{lot:016X},from:{from:X},to:{to:X}",
                if *locked { "locked" } else { "disconnected" }
            ),
            Refusal::People => write!(trace, "people"),
            Refusal::Footprint(owner) => write!(trace, "footprint:{owner:016X}"),
            Refusal::Road => write!(trace, "road"),
            Refusal::Bridge => write!(trace, "bridge"),
        };
        let [x, _, z] = first.xyz();
        let _ = write!(trace, ",goals:{goals},at:{x},{z},{}", first.level);
    }
}
