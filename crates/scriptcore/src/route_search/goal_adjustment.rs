//! Live lot and room restrictions shared by every route with the same goal.

use oh_formats::save_native::route::{DestinationShape, RouteGoal};

use super::{
    candidate::{CandidateWorld, LotRestriction},
    world::SavedSearchWorld,
};
use crate::route_plan::Unsupported;

/// Find the first nonzero attachment before looking up its object. A missing
/// object does not let a later destination take its place.
pub(super) fn target(goal: &RouteGoal) -> Option<u64> {
    goal.destinations.iter().find_map(|destination| {
        let id = match &destination.shape {
            DestinationShape::Radial { target_id, .. } => *target_id,
            DestinationShape::SlotArray { object_fields, .. } => object_fields[1],
            DestinationShape::Point { .. } | DestinationShape::Lot { .. } => 0,
        };
        (id != 0).then_some(id)
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GoalLocation {
    lot: u64,
    rooms: Vec<i32>,
}

impl GoalLocation {
    pub(crate) fn from_goal(goal: &RouteGoal) -> Self {
        Self {
            lot: goal.trailing_objects[0],
            rooms: goal
                .trailing_values
                .iter()
                .map(|room| room.to_bits() as i32)
                .collect(),
        }
    }

    fn follow(&mut self, lot: u64, room: i32) {
        if !self.rooms.contains(&room) {
            self.rooms.push(room);
        }
        self.lot = lot;
    }

    pub(super) fn restriction(
        self,
        world: &(impl CandidateWorld + ?Sized),
        kind: u32,
    ) -> Result<LotRestriction, Unsupported> {
        LotRestriction::new(world, self.lot, self.rooms, kind)
    }
}

impl SavedSearchWorld<'_> {
    pub(super) fn current_goal(
        &self,
        goal: &RouteGoal,
        target: Option<u64>,
    ) -> Result<GoalLocation, Unsupported> {
        let mut current = self
            .adjustment
            .borrow()
            .clone()
            .unwrap_or_else(|| GoalLocation::from_goal(goal));
        if let Some(id) = target {
            if let Some((lot, room)) = self.target_location(id)? {
                current.follow(lot, room);
                self.adjustment.replace(Some(current.clone()));
            }
        }
        Ok(current)
    }

    fn target_location(&self, id: u64) -> Result<Option<(u64, i32)>, Unsupported> {
        let location = self
            .objects
            .handle_for_guid(id)
            .and_then(|handle| self.objects.get(handle))
            .and_then(|object| object.location);
        if let Some(location) = location {
            #[cfg(native_stubs)]
            if let Some(reader) = self.reader {
                let (lot, _, room) = reader.resolved_location(id, location).ok_or(Unsupported)?;
                return Ok(Some((lot, room)));
            }
            #[cfg(not(native_stubs))]
            let _ = location;
            return Err(Unsupported);
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_targets_accumulate_distinct_rooms_in_their_original_order() {
        let goal = RouteGoal {
            destination_version: 4,
            destinations: Vec::new(),
            trailing_word: 2,
            trailing_objects: [10, 91],
            trailing_values: vec![f32::from_bits(u32::MAX), f32::from_bits(74)],
        };
        let mut adjusted = GoalLocation::from_goal(&goal);
        adjusted.follow(12, -1);
        assert_eq!(adjusted.lot, 12);
        assert_eq!(adjusted.rooms, [-1, 74]);
        adjusted.follow(0, 5);
        adjusted.follow(13, 5);
        assert_eq!(adjusted.lot, 13);
        assert_eq!(adjusted.rooms, [-1, 74, 5]);
        assert_eq!(GoalLocation::from_goal(&goal).lot, 10);
    }
}
