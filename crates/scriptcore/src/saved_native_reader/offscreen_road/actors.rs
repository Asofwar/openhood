//! Placement checks shared by visible and hidden road candidates.

use super::super::line_of_sight::IndexItem;
use super::{slope, RoadPlace, Unsupported};

pub(super) struct Actor {
    bounds: Option<slope::Bounds>,
    limit: Option<f32>,
    location: bool,
    #[cfg(native_stubs)]
    pub(super) radius: f32,
    moving: Vec<Result<IndexItem, Unsupported>>,
}

/// The steering list only contributes active followers. The subject never
/// obstructs its own placement.
fn others(
    subject: u64,
    ignored: &[u64],
    active: impl IntoIterator<Item = u64>,
    mut lookup: impl FnMut(u64) -> Result<Option<IndexItem>, Unsupported>,
) -> Vec<Result<IndexItem, Unsupported>> {
    active
        .into_iter()
        .filter(|&owner| owner != subject && !ignored.contains(&owner))
        .filter_map(|owner| lookup(owner).transpose())
        .collect()
}

#[cfg(native_stubs)]
fn body(reader: &super::super::Reader, owner: u64) -> Result<Option<IndexItem>, Unsupported> {
    // A component receives its spatial body on insertion into a group.
    if super::super::manager_of_object(reader, owner) == Some(0) {
        return Ok(None);
    }
    reader.shape_for_ray(owner)
}

#[cfg(native_stubs)]
pub(in crate::saved_native_reader) fn blocking_follower(
    reader: &super::super::Reader,
    subject: u64,
    ignored: &[u64],
    place: RoadPlace,
    bounds: Option<slope::Bounds>,
) -> Result<Option<u64>, Unsupported> {
    let (half, center) = query_box(place, bounds);
    let mut result = Ok(None);
    for &id in reader.routes.followers.keys() {
        if id == subject || ignored.contains(&id) {
            continue;
        }
        match body(reader, id) {
            Ok(Some(body)) if body.overlaps_box(half, center, place.rotation) => {
                return Ok(Some(id))
            }
            Ok(_) => {}
            Err(Unsupported) => result = Err(Unsupported),
        }
    }
    result
}

/// The first other active follower whose body is unknown or does not have
/// a finite reach. The bounding test turns away every box centred off the
/// number line only for a finite reach and a box that is not `open`; an
/// open box leaves every follower with a body undecided.
#[cfg(native_stubs)]
pub(in crate::saved_native_reader) fn unbounded_follower(
    reader: &super::super::Reader,
    subject: u64,
    ignored: &[u64],
    open: bool,
) -> Option<u64> {
    reader.routes.followers.keys().copied().find(|&id| {
        id != subject
            && !ignored.contains(&id)
            && match body(reader, id) {
                Ok(None) => false,
                Ok(Some(body)) => open || !body.bound_squared.is_finite(),
                Err(Unsupported) => true,
            }
    })
}

impl Actor {
    #[cfg(native_stubs)]
    pub(super) fn read(
        reader: &super::super::Reader,
        world: &crate::route_search::world::SavedSearchWorld<'_>,
        object: u64,
    ) -> Result<Option<Self>, Unsupported> {
        use super::super::sight;
        if object == 0 {
            return Ok(None);
        }
        let Some(subject) = reader
            .world
            .handle_for_guid(object)
            .and_then(|h| reader.world.get(h))
        else {
            return Ok(None);
        };
        let bounds = if subject.spatial.model {
            Some(
                sight::bridge::object_bounds(reader, subject)?
                    .unwrap_or(sight::INITIAL_MODEL_BOUNDS),
            )
        } else {
            None
        };
        let radius = body(reader, object)?.map_or(1., |item| item.bound_squared.sqrt());
        Ok(Some(Self {
            bounds,
            limit: slope::limit(reader, world, subject)?,
            location: subject.location.is_some(),
            radius,
            moving: others(object, &[], reader.routes.followers.keys().copied(), |id| {
                body(reader, id)
            }),
        }))
    }

    /// `on_lot` answers for a place inside a lot, `None` elsewhere. An object
    /// with a Location takes that answer instead of the checks of the world.
    pub(super) fn allowed(
        &self,
        place: RoadPlace,
        on_lot: impl FnOnce() -> Result<Option<bool>, Unsupported>,
        ground: impl FnMut([f32; 2]) -> Result<f32, Unsupported>,
    ) -> Result<bool, Unsupported> {
        if self.location {
            if let Some(allowed) = on_lot()? {
                return Ok(allowed);
            }
        }
        if let Some(limit) = self.limit {
            if !slope::flat(place.position, place.rotation, self.bounds, limit, ground)? {
                return Ok(false);
            }
        }

        clear(place, self.bounds, &self.moving)
    }
}

fn query_box(place: RoadPlace, bounds: Option<slope::Bounds>) -> ([f32; 3], [f32; 3]) {
    let mut center = place.position;
    let mut half = [1.; 3];
    if let Some([low, high]) = bounds {
        half = std::array::from_fn(|i| (high[i] - low[i]) * 0.5);
        center[1] += half[1];
    }
    (half, center)
}

fn clear(
    place: RoadPlace,
    bounds: Option<slope::Bounds>,
    moving: &[Result<IndexItem, Unsupported>],
) -> Result<bool, Unsupported> {
    let (half, center) = query_box(place, bounds);
    let mut result = Ok(true);
    for other in moving {
        match other {
            Ok(body) if body.overlaps_box(half, center, place.rotation) => return Ok(false),
            Ok(_) => {}
            Err(Unsupported) => result = Err(Unsupported),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_native_reader::line_of_sight::Shape;

    const PLACE: RoadPlace = RoadPlace {
        position: [5., 2., 3.],
        rotation: [0., 0., 0., 1.],
    };

    fn body(center: [f32; 3]) -> IndexItem {
        IndexItem {
            shape: Shape::Box { half: [0.5; 3] },
            center,
            rotation: PLACE.rotation,
            bound_squared: 0.75,
            flags: 0,
            groups: vec![],
        }
    }

    fn subject() -> Actor {
        Actor {
            bounds: Some([[-3., -2., -1.], [1., 2., 1.]]),
            limit: None,
            location: false,
            #[cfg(native_stubs)]
            radius: 1.,
            moving: Vec::new(),
        }
    }

    fn free(actor: &Actor, place: RoadPlace) -> Result<bool, Unsupported> {
        actor.allowed(place, || Ok(None), |_| Ok(2.))
    }

    #[test]
    fn ignore_the_subject_excluded_guids_and_followers_without_a_body() {
        let mut actor = subject();
        let excluded = (1 << 40) + 5;
        actor.moving = others(3, &[excluded], [3, 4, 5, excluded], |owner| match owner {
            4 => Ok(None),
            5 => Ok(Some(body([0., 0., 0.]))),
            _ => panic!("queried an excluded follower"),
        });
        assert_eq!(actor.moving.len(), 1);
        assert_eq!(free(&actor, PLACE), Ok(true));
    }

    #[test]
    fn the_box_is_raised_by_its_half_height_and_uses_the_lane_orientation() {
        let mut actor = subject();
        actor.moving.push(Ok(body([7.5, 6.5, 3.])));
        assert_eq!(free(&actor, PLACE), Ok(false));
        let turn = std::f32::consts::FRAC_1_SQRT_2;
        let other_side = RoadPlace {
            rotation: [0., turn, 0., turn],
            ..PLACE
        };
        assert_eq!(free(&actor, other_side), Ok(true));
        actor.bounds = None;
        assert_eq!(free(&actor, PLACE), Ok(true));
        actor.moving.push(Ok(body([5., 3.5, 3.])));
        assert_eq!(free(&actor, PLACE), Ok(false));
    }

    #[test]
    fn an_empty_model_box_meets_no_follower() {
        let mut actor = subject();
        actor.bounds = Some([[f32::MAX; 3], [f32::MIN; 3]]);
        actor.moving.push(Ok(body(PLACE.position)));
        for step in 0..8 {
            let (s, c) = (step as f32 * std::f32::consts::FRAC_PI_8).sin_cos();
            let place = RoadPlace {
                rotation: [0., s, 0., c],
                ..PLACE
            };
            assert_eq!(free(&actor, place), Ok(true), "{step}");
        }
    }

    #[test]
    fn a_definite_collision_or_slope_rejection_precedes_an_unresolved_body() {
        let mut actor = subject();
        actor.moving.push(Err(Unsupported));
        assert_eq!(free(&actor, PLACE), Err(Unsupported));
        actor.limit = Some(0.1);
        assert_eq!(actor.allowed(PLACE, || Ok(None), |p| Ok(p[0])), Ok(false));
        actor.moving.push(Ok(body(PLACE.position)));
        assert_eq!(free(&actor, PLACE), Ok(false));
    }

    #[test]
    fn a_location_inside_a_lot_takes_the_answer_of_the_lot_alone() {
        let mut actor = subject();
        actor.limit = Some(0.1);
        actor.moving.push(Err(Unsupported));
        let on_lot = |actor: &Actor, answer| actor.allowed(PLACE, || answer, |p| Ok(p[0]));
        assert_eq!(on_lot(&actor, Ok(Some(true))), Ok(false));
        actor.location = true;
        for answer in [true, false] {
            assert_eq!(on_lot(&actor, Ok(Some(answer))), Ok(answer));
        }
        assert_eq!(on_lot(&actor, Err(Unsupported)), Err(Unsupported));
        assert_eq!(on_lot(&actor, Ok(None)), Ok(false));
    }
}
