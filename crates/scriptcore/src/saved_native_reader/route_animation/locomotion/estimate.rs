//! Estimate one leg without advancing the controller or changing its selection.
//! The caller receives thirty-Hz ticks, including entry and exit turns.
use super::super::{angle, decode_spec, KEEP_REAR_OFFSET};
use super::{clip_speed, fit, timeline, Motion, Phase, Table, Unsupported, Variant};
use crate::{
    route_search::planner::path::{advance::Cursor, RoutingPath},
    saved_native_reader::{self as reader, SavedPayload, READERS},
};
use oh_world::native_objects::rotate_vector;
use std::sync::Arc;

#[derive(Clone, Copy, Default)]
struct Timing {
    distance: f32,
    seconds: f32,
}

impl Timing {
    fn from_motion(motion: Option<Motion>) -> Self {
        motion.map_or_else(Self::default, |m| Self {
            distance: m.length,
            seconds: m.delta.map_or(0., |delta| delta.seconds),
        })
    }
}

struct Leg<'a> {
    path: &'a RoutingPath,
    position: [f32; 3],
    forward: [f32; 3],
    keep_rear: bool,
}

fn xyz([x, y, z, _]: [f32; 4]) -> [f32; 3] {
    [x, y, z]
}

impl Leg<'_> {
    fn start_turn(&self) -> f32 {
        let index = Cursor::default()
            .projection(self.path, self.position)
            .map_or(0, |p| p.0);
        self.path
            .nodes
            .iter()
            .skip(index)
            .find(|node| {
                (node.length >= 0.005 || self.path.length - node.start_distance >= 0.15)
                    && (node.direction[0] != 0. || node.direction[2] != 0.)
            })
            .map_or(0., |node| angle(self.forward, xyz(node.direction)))
    }

    fn end_turn(&self) -> f32 {
        if self.path.rotation.iter().all(|x| x.abs() <= 1. / 65536.) {
            return 0.;
        }
        let forward = rotate_vector(self.path.rotation, [0., 0., 1.]);
        self.path
            .nodes
            .last()
            .map_or(0., |n| angle(xyz(n.direction), forward))
    }
}

impl Table {
    fn timing(
        &self,
        row: &Variant,
        phase: Phase,
        distance: f32,
        angle: f32,
    ) -> Result<Timing, Unsupported> {
        let Some(&index) = row.phases.get(&phase) else {
            return Ok(Timing::default());
        };
        let selected = self.cycles[index].select(clip_speed::motion, distance, 0., angle)?;
        Ok(Timing::from_motion(selected))
    }

    fn estimate(&self, leg: Leg<'_>, spec: [u32; 4]) -> Result<f32, Unsupported> {
        let Ok(requested) = self.selection(spec, false, None) else {
            return Ok(0.);
        };
        let styles = self.progression(spec[0], spec[1] | spec[3], None);
        let target = styles.iter().rposition(|s| *s == spec[0]).unwrap_or(0);
        let profile = requested.profile;
        let mut chain = Vec::new();
        let mut row = requested.clone();
        if target > 0 {
            for &style in &styles[..=target] {
                row = self.selection(
                    [style, profile.age, profile.gender, profile.species],
                    true,
                    Some(&row),
                )?;
                chain.push(row.clone());
            }
        }
        let base = chain.first().unwrap_or(&requested);
        let mut entry = 0.;
        if base.phases.contains_key(&Phase::Turn) {
            let turn = leg.start_turn();
            if turn.abs() > 15f32.to_radians() {
                entry = timeline::turn_time(turn, base.profile.species)?;
            }
        }
        let rear = if leg.keep_rear {
            let key = 1u32.wrapping_shl(base.profile.age) | base.profile.species;
            crate::resources::steering_dimensions(key)
                .map_err(|_| Unsupported)?
                .map_or(0., |d| d[1])
        } else {
            0.
        };
        let length = (leg.path.length - rear).max(0.);
        let start = self.timing(base, Phase::Start, 2000., 0.)?;
        let stop = self.timing(base, Phase::Stop, 2000., 0.)?;
        let step = match base.phases.get(&Phase::Step) {
            Some(&index) => self.cycles[index].phase(clip_speed::motion)?.0,
            None => 0.,
        };
        let step = if step == f32::MAX { 0. } else { step };
        let (min, max) = requested.scales();
        let mut chosen = base;
        let mut up = Timing::default();
        let mut down = Timing::default();
        let mut transitions = stop.distance + start.distance;
        for row in chain.iter().skip(1) {
            let a = self.timing(row, Phase::SpeedInto, 2000., 0.)?;
            let b = self.timing(row, Phase::SlowOutOf, 2000., 0.)?;
            let peak = (down.distance + b.distance) + (up.distance + a.distance);
            if length <= ((peak + stop.distance + start.distance) * min).max(step) {
                break;
            }
            up.distance += a.distance;
            up.seconds += a.seconds;
            down.distance += b.distance;
            down.seconds += b.seconds;
            transitions += a.distance + b.distance;
            chosen = row;
        }
        let mut walking = 0.;
        if base.phases.contains_key(&Phase::Cycle) {
            let cycle = self.timing(chosen, Phase::Cycle, 2000., 0.)?;
            let fit = fit::fit(length, transitions, cycle.distance, [min, max], false)?;
            if fit.cycles > 0 {
                let motion = self.timing(chosen, Phase::Cycle, fit.scale * cycle.distance, 0.)?;
                walking = (f64::from(motion.seconds) * f64::from(fit.cycles)) as f32;
            }
        }
        let turn = leg.end_turn();
        let exit = if turn.abs() > 15f32.to_radians() {
            self.timing(base, Phase::Turn, 0., turn)?.seconds
        } else {
            0.
        };
        Ok(
            (exit + (down.seconds + up.seconds) + walking + stop.seconds + start.seconds + entry)
                * 29.999_998,
        )
    }
}

pub(crate) fn estimated_travel_time(handle: u32, index: u32, owner: u64, spec: [u8; 16]) -> f32 {
    // Snapshot both owners under one guard. The expensive part can then
    // read the player's mounted clips with the reader unlocked.
    let (paths, pose, keep_rear) = {
        let Ok(readers) = READERS.lock() else {
            return 0.;
        };
        let Some(reader) = readers.active.as_ref() else {
            return 0.;
        };
        let Some(&slot) = reader.object_handles.get(&handle) else {
            return 0.;
        };
        let Some(SavedPayload::Route(route)) = reader.payloads.get(slot).and_then(Option::as_ref)
        else {
            return 0.;
        };
        let Ok(route) = route.try_borrow() else {
            return 0.;
        };
        if !reader
            .components
            .get(&owner)
            .is_some_and(reader::component_queries::SavedComponents::has_animation_component)
        {
            return 0.;
        }
        let Some(pose) = reader.world.transform_pose(owner) else {
            return 0.;
        };
        (
            Arc::clone(&route.plan_state().subpaths),
            pose,
            route.get_option(KEEP_REAR_OFFSET as i64, false),
        )
    };
    let Some(path) = paths.get(index as usize) else {
        return 0.;
    };
    let leg = Leg {
        path,
        position: pose.position,
        forward: pose.z_axis(),
        keep_rear,
    };
    super::table()
        .and_then(|t| t.estimate(leg, decode_spec(spec)))
        .unwrap_or_else(|_| {
            reader::record_unimplemented("Route_GetEstimatedTravelTime");
            0.
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::planner::path::PathNode;
    #[test]
    fn estimate_uses_owner_heading_and_terminal_rotation_independently() {
        let path = RoutingPath {
            nodes: vec![PathNode {
                direction: [1., 0., 0., 1.],
                length: 3.,
                ..PathNode::default()
            }],
            length: 3.,
            rotation: [0., 0., 0., 1.],
            ..RoutingPath::default()
        };
        let leg = Leg {
            path: &path,
            position: [0.; 3],
            forward: [0., 0., 1.],
            keep_rear: false,
        };
        assert_eq!(leg.start_turn(), std::f32::consts::FRAC_PI_2);
        assert_eq!(leg.end_turn(), -std::f32::consts::FRAC_PI_2);
    }
}
