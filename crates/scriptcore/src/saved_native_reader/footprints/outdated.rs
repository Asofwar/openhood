//! Saved shapes that do not fit the records of their objects.
//!
//! The original writes the routing data of the lots together with the
//! objects. OpenHood writes the objects alone and leaves that data as the
//! original wrote it, so in its saves the shapes are those of an earlier
//! moment: an object may have moved, changed its flags, come or gone since.

use std::collections::HashMap;

use anyhow::{anyhow, Context, Result};
use oh_formats::lot_routing::{LotPlacement, ObjectShape};
use oh_world::native_objects::NativeWorldPose;

use super::{
    super::{motion, routes::door_portals},
    with_frames, ObjectFootprint,
};
use crate::{
    footprints::{read_resources, FootprintState},
    saved_native_reader::{Reader, SavedNativeReader, READERS},
    saved_world_routing::OUTLINE_TOLERANCE,
};

/// What the load did about the shapes that did not fit.
pub(crate) struct Rebuilt {
    /// The owners of those shapes, in order.
    pub(crate) owners: Vec<u64>,
    /// Those among them whose new shape was refused.
    pub(crate) refused: Vec<u64>,
}

type Shapes<'a> = Vec<(&'a LotPlacement, &'a ObjectShape)>;

impl SavedNativeReader {
    /// Builds the shapes of the objects that the saved ones do not fit, once
    /// the world is mounted.
    pub(crate) fn register_outdated_shapes(&self) -> Result<Rebuilt> {
        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?;
        let reader = readers
            .active
            .as_mut()
            .filter(|reader| reader.handle == self.handle)
            .context("saved native reader was unmounted")?;
        let owners = register(reader);
        let stale = |guid: &u64| {
            let routing = reader.routing.as_ref();
            routing.is_some_and(|r| r.stale_shapes().contains(guid) && !r.owner_removed(*guid))
        };
        let refused = owners.iter().copied().filter(stale).collect();
        Ok(Rebuilt { owners, refused })
    }
}

/// Builds the shapes of the objects that the saved ones do not fit, takes out
/// those of objects that are gone and of Sims that left them, and returns the
/// owners in order.
pub(in crate::saved_native_reader) fn register(reader: &mut Reader) -> Vec<u64> {
    let Found {
        outdated,
        gone: mut owners,
        left,
    } = find(reader);
    for (guid, pose) in left {
        owners.push(guid);
        // Should the contour return, it lies around the Sim.
        reader.shape_poses.insert(guid, motion::ShapePose::at(pose));
    }
    if let Some(routing) = reader.routing.as_mut() {
        owners.retain(|&owner| routing.remove_owner_shapes(owner));
    }
    for (guid, mut state) in outdated {
        owners.push(guid);
        let shown = state.registered;
        state.forget_saved_shapes();
        reader
            .footprints
            .insert(guid, ObjectFootprint::Loaded(state));
        let pose = reader.world.transform_pose(guid);
        if let Some(pose) = pose {
            let poses = motion::ShapePose::at(pose);
            reader.shape_poses.entry(guid).or_insert(poses);
        }
        let Some(routing) = reader.routing.as_mut() else {
            continue;
        };
        routing.mark_shapes_stale(guid);
        if !shown {
            routing.set_footprint_registration(guid, false);
        } else if pose.is_none() {
            routing.wait_for_place(guid);
        } else {
            motion::place_shapes(reader, guid, false);
        }
    }
    owners.sort_unstable();
    owners
}

#[derive(Default)]
struct Found {
    /// Objects whose shapes have to be built, in order.
    outdated: Vec<(u64, FootprintState)>,
    /// Owners of saved shapes that no longer exist.
    gone: Vec<u64>,
    /// Sims that stand outside their saved contour, each with its pose moved
    /// to the middle of that contour.
    left: Vec<(u64, NativeWorldPose)>,
}

fn find(reader: &Reader) -> Found {
    let Some(routing) = reader.routing.as_ref() else {
        return Found::default();
    };
    let mut shapes = HashMap::<u64, Shapes>::new();
    for (lot, shape) in routing.saved_shapes() {
        shapes.entry(shape.owner).or_default().push((lot, shape));
    }
    let object = |guid| reader.world.get(reader.world.handle_for_guid(guid)?);
    let gone = shapes.keys().copied();
    let mut found = Found {
        gone: gone.filter(|&guid| object(guid).is_none()).collect(),
        ..Found::default()
    };

    let transitions = routing.transition_owners();
    // Portals stay where they were saved, so an owner that left them keeps
    // its saved shapes as well. Those of a door follow it.
    let left_portals = |guid| {
        transitions.contains(&guid)
            && match motion::standing_place(reader, guid) {
                (Some(lot), Some(level)) => !routing.saved_at(guid, lot, level),
                _ => true,
            }
            && !door_portals::owns(reader, guid)
    };
    // Thousands of objects share a few hundred resources.
    let mut resources = HashMap::new();
    for (&guid, own) in &shapes {
        if motion::is_sim(reader, guid) && !routing.has_transition(guid) {
            found.left.extend(left_contour(reader, guid, own));
        }
    }
    for (&guid, footprint) in &reader.footprints {
        // A Sim has the shape of its body. The one of a vehicle that is
        // away stays on its parking space.
        if object(guid).map_or(true, |object| object.spatial.sim)
            || motion::is_loose_vehicle(reader, guid)
            || left_portals(guid)
            || routing.blockers.exterior_info(guid).is_some()
        {
            continue;
        }
        let own = shapes.get(&guid).map_or(&[][..], Vec::as_slice);
        if own.is_empty()
            && (super::on_carrier(reader, guid)
                || motion::standing_place(reader, guid).0 == Some(0))
        {
            continue;
        }
        let state = match footprint {
            ObjectFootprint::Loaded(state) => Some(state.clone()),
            ObjectFootprint::Saved(saved) => {
                // Without an open area it needs no shape, and a hidden one
                // gets its shape when it is shown.
                let open = |&word: &u32| word & 0x6 == 0x6;
                let open = saved.registered && saved.states.iter().flatten().any(open);
                if own.is_empty() && !open {
                    continue;
                }
                let read = resources
                    .entry(saved.resources)
                    .or_insert_with(|| read_resources(saved.resources).ok());
                read.as_ref().and_then(|read| {
                    FootprintState::new(saved.clone(), read.each_ref().map(Option::as_ref))
                })
            }
            _ => None,
        };
        // The engine builds the areas of stairs and pools itself.
        let Some(state) = state else {
            continue;
        };
        let fits = if own.is_empty() {
            !state.registered || state.shape_levels().is_empty()
        } else {
            state.registered && fit(reader, guid, own, &state)
        };
        if !fits {
            found.outdated.push((guid, state));
        }
    }
    found.outdated.sort_unstable_by_key(|&(guid, _)| guid);
    found
}

/// The scripts put a contour around a standing Sim, and the save does not tell
/// whether one that has left it since has another. Without this the old one
/// would follow every later move at the distance that it has now.
fn left_contour(
    reader: &Reader,
    guid: u64,
    shapes: &[(&LotPlacement, &ObjectShape)],
) -> Option<(u64, NativeWorldPose)> {
    let mut pose = reader.world.transform_pose(guid)?;
    let (placement, shape) = shapes.first()?;
    let points = shape.groups.iter().flat_map(|group| &group.contours);
    let (mut low, mut high) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for point in points.flatten() {
        for axis in 0..2 {
            low[axis] = low[axis].min(point[axis]);
            high[axis] = high[axis].max(point[axis]);
        }
    }
    if low[0] > high[0] {
        return None;
    }
    let [x, _, z] = placement.world_to_local(pose.position);
    let inside = [x, z]
        .into_iter()
        .enumerate()
        .all(|(axis, at)| (low[axis]..=high[axis]).contains(&at));
    let stays = match motion::standing_place(reader, guid) {
        (Some(lot), Some(level)) => {
            let routing = reader.routing.as_ref()?;
            lot == placement.id() && routing.saved_at(guid, lot, level)
        }
        _ => false,
    };
    if inside && stays {
        return None;
    }
    let middle = [(low[0] + high[0]) / 2., 0., (low[1] + high[1]) / 2.];
    let [x, _, z] = placement.local_to_world(middle);
    pose.position = [x, pose.position[1], z];
    Some((guid, pose))
}

/// [`fit`] for the saved shapes of one object. One without areas has none.
pub(in crate::saved_native_reader) fn fits(
    reader: &Reader,
    guid: u64,
    state: &FootprintState,
) -> bool {
    let shapes: Shapes = reader
        .routing
        .iter()
        .flat_map(|routing| routing.saved_shapes())
        .filter(|(_, shape)| shape.owner == guid)
        .collect();
    if shapes.is_empty() {
        return state.shape_levels().is_empty();
    }
    fit(reader, guid, &shapes, state)
}

/// The saved shapes are those that the footprint gets where the object stands.
fn fit(
    reader: &Reader,
    guid: u64,
    shapes: &[(&LotPlacement, &ObjectShape)],
    state: &FootprintState,
) -> bool {
    let (Some(pose), Some(routing)) = (reader.world.transform_pose(guid), reader.routing.as_ref())
    else {
        return false;
    };
    let (Some(lot), Some(level)) = motion::standing_place(reader, guid) else {
        return false;
    };
    // The original registers a footprint without a level on level 0.
    let level = if level == i32::MAX { 0 } else { level };
    let mut floors: Vec<i8> = shapes.iter().map(|(_, s)| s.level_offset).collect();
    floors.sort_unstable();
    if super::on_carrier(reader, guid)
        || shapes.iter().any(|(_, shape)| shape.lot != lot)
        || !routing.saved_at(guid, lot, level)
        || floors != state.shape_levels()
    {
        return false;
    }
    let copies = super::frames(reader, guid);
    shapes.iter().all(|(placement, shape)| {
        let outlines = state.shape_outlines(false, shape.level_offset);
        (0..).zip(&outlines).all(|(at, areas)| {
            // A shape need not list its last groups when they are empty.
            let Some(group) = shape.groups.get(at) else {
                return areas.is_empty();
            };
            let areas: Vec<_> = areas
                .iter()
                .flat_map(|area| with_frames(copies, area))
                .map(|area| {
                    let mut area = super::to_world(pose, &area);
                    for point in &mut area {
                        let [x, _, z] = placement.world_to_local([point[0], 0., point[1]]);
                        *point = [x, z];
                    }
                    area
                })
                .collect();
            // The original saves each contour of a plant twice.
            let saved = &group.contours;
            group.cached
                && areas.iter().all(|a| saved.iter().any(|b| same(a, b)))
                && saved.iter().all(|a| areas.iter().any(|b| same(a, b)))
        })
    })
}

/// Both contours have the same corners; a mirrored object may list them in
/// another order.
fn same(a: &[[f32; 2]], b: &[[f32; 2]]) -> bool {
    let near = |p: &[f32; 2], q: &[f32; 2]| {
        (0..2).all(|axis| (p[axis] - q[axis]).abs() <= OUTLINE_TOLERANCE)
    };
    let within = |a: &[[f32; 2]], b: &[[f32; 2]]| a.iter().all(|p| b.iter().any(|q| near(p, q)));
    a.len() == b.len() && within(a, b) && within(b, a)
}
