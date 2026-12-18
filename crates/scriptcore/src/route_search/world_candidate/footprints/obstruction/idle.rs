//! Point checks for agents without an active route. See docs/scriptcore/RouteObstruction.md.
use super::{SavedSearchWorld, Unsupported};
use crate::route_search::goal_slot::object_matrix;
use crate::route_search::planner::world_grid::point_inside;
use crate::saved_native_reader::{mark_unsized_agent, steering_sides};

impl SavedSearchWorld<'_> {
    /// `bodies` lists the sides of every species body an agent can have;
    /// `None` when they are not all known.
    pub(crate) fn idle_agent(
        &self,
        point: [f32; 3],
        excluded: &[u64],
        source: Option<(u64, [f32; 3])>,
        moving: impl Fn(u64) -> bool,
        bodies: impl Fn() -> Option<Vec<[f32; 4]>>,
    ) -> Result<u64, Unsupported> {
        // Steering prepends each component on registration. Object handles grow
        // in insertion order, including dynamic objects created after the save.
        let agents = self
            .objects
            .iter()
            .filter(|object| {
                object.spatial.steering && matches!(object.spatial.steering_kind, 1 | 4)
            })
            .collect::<Vec<_>>();
        for object in agents.into_iter().rev() {
            let guid = object.guid;
            if excluded.contains(&guid) || self.filter.ignored.contains(&guid) || moving(guid) {
                continue;
            }
            if let Some((actor, _)) = source {
                let parent = object
                    .transform
                    .and_then(|t| t.parent)
                    .map_or(0, |p| p.guid);
                if actor == parent
                    || self.filter.ignored.contains(&parent)
                    || self.filter.end_turn_ignored.contains(&parent)
                {
                    continue;
                }
            }
            // An agent outside the world, without a pose, cannot occupy the point.
            let Some(pose) = self
                .objects
                .saved_world_transform(guid)
                .or_else(|| object.world_transform())
            else {
                trace_failure(guid, "transform");
                continue;
            };
            let sides = match steering_sides(guid) {
                Ok(sides) => sides,
                // No body of any kind reaches a point beyond the widest one,
                // so the agent's own body does not change the answer.
                Err(_) if widest(&bodies).is_some_and(|w| squared(pose.position, point) > w) => {
                    continue;
                }
                Err(error) => {
                    trace_failure(guid, "sides");
                    mark_unsized_agent(guid);
                    return Err(error);
                }
            };
            if covers(
                point,
                source.map(|(_, position)| position),
                pose.position,
                pose.rotation,
                sides,
            ) {
                return Ok(guid);
            }
        }
        Ok(0)
    }
}

/// Name an idle agent that has no pose (skipped) or no size (fails the query).
fn trace_failure(guid: u64, what: &str) {
    if std::env::var_os("OPENHOOD_ROUTE_TRACE").is_some() {
        eprintln!("ROUTE_IDLE agent={guid:016X} missing={what}");
    }
}

/// The squared reach a body with these sides can cover; a human has none.
fn reach(sides: Option<[f32; 4]>) -> f32 {
    sides.map_or(0.09, |[r, f, l, b]| {
        let width = l + r;
        let depth = b + f;
        (width * width + depth * depth) * 0.5
    })
}

/// The largest reach of a human and every listed body, if all are finite.
fn widest(bodies: impl Fn() -> Option<Vec<[f32; 4]>>) -> Option<f32> {
    let mut reaches = bodies()?
        .into_iter()
        .map(|sides| reach(Some(sides)))
        .chain([reach(None)]);
    reaches.try_fold(0_f32, |widest, r| r.is_finite().then_some(widest.max(r)))
}

fn squared(center: [f32; 3], [x, y, z]: [f32; 3]) -> f32 {
    let (x, y, z) = (center[0] - x, center[1] - y, center[2] - z);
    z * z + y * y + x * x
}

fn covers(
    point: [f32; 3],
    origin: Option<[f32; 3]>,
    center: [f32; 3],
    rotation: [f32; 4],
    sides: Option<[f32; 4]>,
) -> bool {
    let limit = reach(sides);
    let squared = |at| squared(center, at);
    if origin.is_some_and(|at| squared(at) <= limit) || squared(point) > limit {
        return false;
    }
    // Scaling the quaternion before taking products preserves the native
    // rounding on the boundary of the expanded quadrilateral.
    let [right, _, forward, _] = object_matrix(rotation, [0.; 4]);
    let [r, f, l, b] = sides.unwrap_or([0.25; 4]);
    let corner = |dx: f32, dz: f32| {
        [0, 2].map(|axis| {
            let across = right[axis] * 1.2 * dx + center[axis];
            forward[axis] * 1.2 * dz + across
        })
    };
    let corners = [corner(-l, -b), corner(r, -b), corner(r, f), corner(-l, f)];
    point_inside(&corners, [point[0], point[2]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_human_checks_3d_distance_and_asymmetric_z_edges() {
        let at = |point, origin| covers(point, origin, [0.; 3], [0., 0., 0., 1.], None);
        assert!(at([0., 0.3, 0.], None));
        assert!(!at([0.01, 0.3, 0.], None));
        assert!(at([0., 0., 0.3], None));
        assert!(!at([0., 0., -0.3], None));
        assert!(!at([0.22, 0., 0.22], None));
        assert!(!at([0.; 3], Some([0.3, 0., 0.])));
        assert!(at([0.; 3], Some([0.301, 0., 0.])));
    }

    #[test]
    fn a_nonhuman_uses_each_extent_and_the_world_basis() {
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let at = |point| {
            covers(
                point,
                None,
                [2., 0., 2.],
                [0., half, 0., half],
                Some([0.2, 0.8, 0.4, 0.6]),
            )
        };
        assert!(at([2.9, 0., 2.]));
        assert!(!at([1.1, 0., 2.]));
        assert!(at([2., 0., 2.45]));
        assert!(!at([2., 0., 1.55]));
        assert!(!at([2.9, 0.8, 2.]));
    }
}
