//! Placement of a social jig at a pair of actor positions or along a route.
//! Candidate poses only affect a local copy of the routing outline.
use super::super::{lot_queries, motion, record_unimplemented_in, Reader, SavedPayload, READERS};
use crate::{
    route_plan::{PlanState, Unsupported},
    route_search::{world::SavedSearchWorld, world_slots::local_matrix},
};
use oh_world::native_objects::{rotate_vector, slot_rotation, NativeTransform};

type Point = [f32; 3];
type Matrix = [[f32; 4]; 4];

fn minus(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}
fn square([x, y, z]: Point) -> f32 {
    z * z + y * y + x * x
}
fn xyz([x, y, z, _]: [f32; 4]) -> Point {
    [x, y, z]
}
fn yaw([x, _, z]: Point) -> f32 {
    x.atan2(z)
}

#[derive(Clone, Copy)]
struct Slots {
    first: Point,
    other: Option<Point>,
    midpoint: Point,
    heading: f32,
}

impl Slots {
    fn new(first: Matrix, other: Option<Matrix>) -> Self {
        let a = xyz(first[3]);
        let b = other.map(|m| xyz(m[3]));
        let midpoint = b.map_or(a, |b| std::array::from_fn(|i| (a[i] + b[i]) * 0.5));
        let axis = b.map_or_else(|| xyz(first[2]), |b| minus(a, b));
        let heading = if square(axis) < 0.0001 { 0. } else { yaw(axis) };
        Self {
            first: a,
            other: b,
            midpoint,
            heading,
        }
    }

    fn pose(&self, anchor: Point, heading: f32, use_second: bool) -> NativeTransform {
        let (s, c) = (heading - self.heading).sin_cos();
        let rotation = slot_rotation([c, 0., -s], [0., 1., 0.], [s, 0., c]);
        let local = if use_second {
            self.other.unwrap_or(self.first)
        } else {
            self.first
        };
        let position = minus(anchor, rotate_vector(rotation, local));
        NativeTransform {
            position,
            rotation,
            parent: None,
        }
    }

    fn facing(&self, from: Point, to: Point) -> NativeTransform {
        let mut pose = self.pose(from, yaw(minus(to, from)), false);
        // Single-slot jigs use the object origin itself as the pivot.
        pose.position = from;
        pose
    }
}

struct Search<'a, 'b> {
    world: &'a SavedSearchWorld<'b>,
    owner: u64,
    slots: Slots,
    outlines: Vec<&'a [[f32; 2]]>,
    previous: Option<Point>,
    neighbours: Vec<u64>,
}

impl Search<'_, '_> {
    fn fits(&mut self, pose: NativeTransform) -> Result<bool, Unsupported> {
        let mid = rotate_vector(pose.rotation, self.slots.midpoint);
        let centre = std::array::from_fn(|i| pose.position[i] + mid[i]);
        if self
            .previous
            .map_or(true, |old| square(minus(old, centre)) > 2.)
        {
            self.neighbours = self.world.social_neighbours(centre)?;
            self.previous = Some(centre);
        }
        if self.neighbours.is_empty() {
            return Ok(true);
        }
        let Some(lot) = self.world.lot_containing(centre[0], centre[2])? else {
            return Ok(true);
        };
        for &points in &self.outlines {
            let poly: Vec<_> = points
                .iter()
                .map(|&[x, z]| {
                    let v = rotate_vector(pose.rotation, [x, 0., z]);
                    let p = lot.local(std::array::from_fn(|i| v[i] + pose.position[i]));
                    [p.x, p.z]
                })
                .collect();
            if self
                .world
                .social_collision(self.owner, &self.neighbours, &poly)?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn fixed(&mut self, a: Point, b: Point) -> Result<Option<NativeTransform>, Unsupported> {
        let paired = self.slots.other.is_some();
        let delta = minus(a, b);
        let heading = if square(delta) < 0.0001 {
            0.
        } else {
            yaw(delta)
        };
        for [dx, dz] in spiral(if paired { 0.125 } else { 0.25 }) {
            if !paired {
                let pose = self.slots.facing([a[0] + dx, a[1], a[2] + dz], b);
                if self.fits(pose)? {
                    return Ok(Some(pose));
                }
                continue;
            }
            let anchor = [b[0] + dx, b[1], b[2] + dz];
            for offset in angles(10, 180) {
                let pose = self.slots.pose(anchor, heading - offset, true);
                if self.fits(pose)? {
                    return Ok(Some(pose));
                }
            }
        }
        Ok(None)
    }

    fn along(
        &mut self,
        plan: &PlanState,
        b: Point,
    ) -> Result<Option<NativeTransform>, Unsupported> {
        let room = self.world.social_room(b)?;
        for path in plan.subpaths.iter().rev() {
            let Some(end) = path.end_point() else {
                continue;
            };
            let axis = plan
                .end
                .and_then(|p| p.forward)
                .unwrap_or(path.pose_at(path.length)?.direction);
            let mut distance = if square(minus(end, b)) < 1. {
                path.length + 0.5
            } else {
                path.length
            };
            for back in 0..20 {
                let pose = path.pose_at(distance)?;
                let mut origin = pose.position;
                if distance < 0. {
                    for i in 0..3 {
                        origin[i] += distance * axis[i];
                    }
                }
                let step = if back < 2 { 0.0625 } else { 0.25 };
                let extent = if distance < 0. { 1. } else { 0.5 };
                let last = (extent / step) as i32;
                for column in 0..=last {
                    for sign in [1., -1.].into_iter().take(if column == 0 { 1 } else { 2 }) {
                        let offset = sign * step * column as f32;
                        let anchor = [
                            origin[0] - axis[2] * offset,
                            origin[1] + axis[1] * offset,
                            origin[2] + axis[0] * offset,
                        ];
                        if self.slots.other.is_none() {
                            let candidate = self.slots.facing(anchor, b);
                            if self.fits(candidate)? {
                                return Ok(Some(candidate));
                            }
                            continue;
                        }
                        let on_second = distance > path.length + 0.25;
                        let at = if on_second { b } else { anchor };
                        for delta in angles(if back < 2 { 5 } else { 10 }, 20) {
                            let candidate =
                                self.slots
                                    .pose(at, yaw(axis.map(|d| -d)) - delta, on_second);
                            if self.world.social_room(candidate.position)? == room
                                && self.fits(candidate)?
                            {
                                return Ok(Some(candidate));
                            }
                        }
                    }
                }
                distance -= 0.5;
            }
        }
        Ok(None)
    }
}

fn angles(step: usize, max: i32) -> impl Iterator<Item = f32> {
    (0..=max).step_by(step).flat_map(|n| {
        let a = (n as f32).to_radians();
        [a, -a]
            .into_iter()
            .take(if n == 0 || n == 180 { 1 } else { 2 })
    })
}

fn spiral(mut stride: f32) -> impl Iterator<Item = [f32; 2]> {
    let (mut x, mut z, mut side, mut count, mut limit) = (0i32, 0i32, 0usize, 0, 1);
    (0..64).map(move |_| {
        let point = [x as f32 * stride, z as f32 * stride];
        if count == limit {
            count = 0;
            side = (side + 1) % 4;
            if side == 0 {
                stride *= 2.;
            }
            if side == 2 {
                limit += 1;
            }
        } else {
            count += 1;
        }
        match side {
            0 => x += 1,
            1 => z += 1,
            2 => x -= 1,
            _ => z -= 1,
        }
        point
    })
}

fn find(
    r: &Reader,
    actor: Option<Point>,
    path: Option<&PlanState>,
    names: [u32; 2],
    b: Point,
    owner: u64,
) -> Result<Option<NativeTransform>, Unsupported> {
    let Some(key) = r
        .world
        .handle_for_guid(owner)
        .and_then(|h| r.world.get(h))
        .and_then(|o| o.slot_resource)
    else {
        return Ok(None);
    };
    let Some(rows) = crate::slots::find_slot_resource(key, |bytes| {
        Ok(oh_formats::lot::parse_routing_slots(bytes)?)
    })
    .map_err(|_| Unsupported)?
    else {
        return Ok(None);
    };
    let slot = |name| {
        rows.iter()
            .find(|row| row.name_hash == name)
            .map(local_matrix)
    };
    let Some(first) = slot(names[0]) else {
        return Ok(None);
    };
    let other = if rows.len() > 1 {
        let Some(other) = slot(names[1]) else {
            return Ok(None);
        };
        Some(other)
    } else {
        None
    };
    let slots = Slots::new(first, other);
    let Some(state) = super::pair::state(r, owner)? else {
        return Ok(None);
    };
    let package = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?;
    lot_queries::with_world(r, package.as_deref(), |world| {
        let mut search = Search {
            world,
            slots,
            owner,
            outlines: state.routing_outlines(false),
            previous: None,
            neighbours: Vec::new(),
        };
        match (actor, path) {
            (Some(a), _) => search.fixed(a, b),
            (_, Some(plan)) => search.along(plan, b),
            _ => Ok(None),
        }
    })
}

fn place(
    entry: &'static str,
    actor: Option<Point>,
    route: Option<u32>,
    a_name: u32,
    b: Point,
    b_name: u32,
    owner: u64,
) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(r) = readers.active.as_mut() else {
        return 0;
    };
    let plan = if let Some(handle) = route {
        let Some(&slot) = r.object_handles.get(&handle) else {
            return 0;
        };
        let Some(SavedPayload::Route(route)) = r.payloads.get(slot).and_then(Option::as_ref) else {
            return 0;
        };
        let Ok(route) = route.try_borrow() else {
            return 0;
        };
        Some(route.plan_state().clone())
    } else {
        None
    };
    if !b
        .into_iter()
        .chain(actor.into_iter().flatten())
        .all(f32::is_finite)
    {
        return 0;
    }
    match find(r, actor, plan.as_ref(), [a_name, b_name], b, owner) {
        Ok(Some(pose)) if motion::place_pose(r, owner, pose).is_some() => 1,
        Ok(None) => 0,
        _ => {
            record_unimplemented_in(r, entry);
            0
        }
    }
}

pub(crate) fn from_route(handle: u32, a_name: u32, b: Point, b_name: u32, owner: u64) -> i8 {
    place(
        "Route_PlaceSocialFootprint",
        None,
        Some(handle),
        a_name,
        b,
        b_name,
        owner,
    )
}

pub(crate) fn from_positions(a: Point, a_name: u32, b: Point, b_name: u32, owner: u64) -> i8 {
    place(
        "RouteManager_PlaceSocialFootprintObjectImpl",
        Some(a),
        None,
        a_name,
        b,
        b_name,
        owner,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_visits_positive_then_negative_angles_and_never_repeats_half_turn() {
        let a: Vec<_> = angles(10, 180).collect();
        assert_eq!(a.len(), 36);
        assert!(a[1] > 0.);
        assert_eq!(a[1], -a[2]);
        assert_eq!(spiral(0.125).count(), 64);
        assert_eq!(
            spiral(0.125).take(4).collect::<Vec<_>>(),
            [[0., 0.], [0.125, 0.], [0.125, 0.125], [0.125, 0.25]]
        );
    }
    #[test]
    fn rotating_the_jig_keeps_the_requested_anchor() {
        let mut a = [[0.; 4]; 4];
        a[3] = [1., 0., 1., 1.];
        let mut b = a;
        b[3] = [-1., 0., 1., 1.];
        let slots = Slots::new(a, Some(b));
        let pose = slots.pose([4., 2., 5.], 0., true);
        let delta = rotate_vector(pose.rotation, xyz(a[3]));
        let p = std::array::from_fn(|i| pose.position[i] + delta[i]);
        assert!(square(minus(p, [4., 2., 7.])) < 1e-8);
    }
}
