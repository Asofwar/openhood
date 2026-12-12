//! Placement-area queries in the lot's local frame.

use super::{LotGrids, SavedSearchWorld, Unsupported};
use crate::route_search::candidate::OCCUPYING_OBJECT;
use crate::route_search::planner::world_grid::{bounds, overlap};
use oh_formats::objd::Routing;
use std::{cell::RefCell, collections::HashMap};

type Point = [f32; 2];

#[derive(Clone)]
struct Area {
    points: Vec<Point>,
    bounds: [f32; 4],
}

#[derive(Clone)]
pub(in crate::route_search) struct Placement {
    owner: u64,
    flags: u32,
    areas: Vec<Area>,
}

type Floor = Result<Vec<Placement>, Unsupported>;
pub(in crate::route_search) type PlacementCache = RefCell<HashMap<(u64, i32, bool), Floor>>;

impl LotGrids {
    fn touches_grid(&self, [x, z, end_x, end_z]: [f32; 4], level: i32) -> bool {
        if !(self.lowest..=self.highest).contains(&level) {
            return false;
        }
        let touches = |min: f32, max: f32, size: u32| {
            min.floor().clamp(0., size as f32) < max.ceil().clamp(0., size as f32)
        };
        touches(x, end_x, self.width) && touches(z, end_z, self.depth)
    }
}

/// The component keeps whole thousandths of a turn. The scale and its
/// inverse are stored independently, both as single-precision values.
fn lot_angle([_, axis, _, w]: [f32; 4], heading: f32) -> f32 {
    let angle = if w.abs() <= 1. {
        let angle = 2. * w.acos();
        if 1. - w * w >= 1. / 65536. && axis < 0. {
            -angle
        } else {
            angle
        }
    } else {
        0.
    };
    ((angle - heading) * f32::from_bits(0x431f_27aa)).round_ties_even()
        * f32::from_bits(0x3bcd_e32f)
}

/// Diagonal equipment is detected by comparing the nearest eighth and
/// quarter turns, each rounded separately.
fn diagonal_angle(angle: f32) -> bool {
    let eighths = (angle / f32::from_bits(0x3f49_0fda)).round_ties_even() as i32;
    let positive = if angle < 0. {
        angle + (angle * f32::from_bits(0xbe22_f984)).ceil() * f32::from_bits(0x40c9_0fda)
    } else {
        angle
    };
    let quarters = (positive / f32::from_bits(0x3fc9_0fda)).round_ties_even() as i32;
    eighths & 7 != quarters.wrapping_mul(2) & 7
}

fn pivot(catalog: Routing, location_flags: u32, cutouts: usize, model_width: f32) -> Point {
    if catalog.object_flags & 0x100 != 0
        || (cutouts == 0 && catalog.wall_placement & 0x400f == 0 && location_flags & 4 == 0)
    {
        return [0.; 2];
    }
    let reversed = catalog.build_categories & 0x10000 != 0;
    let extra = if cutouts != 0 {
        cutouts & !1 == 4
    } else {
        catalog.wall_placement & 0x10000 != 0 && (reversed || (model_width - 0.0002).ceil() == 2.)
    };
    [
        if extra { 0.20710678 } else { 0. },
        if reversed { -0.5 } else { 0.5 },
    ]
}

fn project(points: &[Point], [x, z]: Point, angle: f32, [u, v]: Point) -> Vec<Point> {
    let (sin, cos) = f64::from(angle).sin_cos();
    let (s, c) = (sin as f32, cos as f32);
    let origin = [s * v + c * u + x, z - s * u + c * v];
    points
        .iter()
        .map(|&[x, z]| [x * c + z * s + origin[0], z * c - x * s + origin[1]])
        .collect()
}

impl SavedSearchWorld<'_> {
    #[cfg(native_stubs)]
    fn diagonal_pivot(&self, object: u64, flags: u32) -> Result<Point, Unsupported> {
        let Some(catalog) = self.catalog(object)? else {
            return Ok([0.; 2]);
        };
        if catalog.object_flags & 0x100 != 0 {
            return Ok([0.; 2]);
        }
        let state = self
            .objects
            .handle_for_guid(object)
            .and_then(|h| self.objects.get(h))
            .ok_or(Unsupported)?;
        let key = state.catalog.ok_or(Unsupported)?;
        let data = crate::object_factory::catalog_resource(key)
            .map_err(|_| Unsupported)?
            .ok_or(Unsupported)?;
        let cuts = oh_formats::objd::wall_cutouts(&data)
            .map_err(|_| Unsupported)?
            .len();
        let width = if cuts == 0
            && catalog.wall_placement & 0x10000 != 0
            && catalog.build_categories & 0x10000 == 0
            && (catalog.wall_placement & 0x400f != 0 || flags & 4 != 0)
        {
            self.reader.ok_or(Unsupported)?.route_model_width(object)?
        } else {
            0.
        };
        Ok(pivot(catalog, flags, cuts, width))
    }

    #[cfg(native_stubs)]
    fn placed_areas(
        &self,
        object: u64,
        level: i32,
        mask: u32,
        registered_only: bool,
    ) -> Result<Vec<Vec<Point>>, Unsupported> {
        use crate::{footprints, saved_native_reader::footprints::ObjectFootprint};
        let reader = self.reader.ok_or(Unsupported)?;
        let Some(state) = self
            .objects
            .handle_for_guid(object)
            .and_then(|h| self.objects.get(h))
        else {
            return Ok(vec![]);
        };
        let Some(location) = state.location.filter(|loc| loc.level != i32::MAX) else {
            return Ok(vec![]);
        };
        let delta = level.wrapping_sub(location.level);
        if i8::try_from(delta).is_err() {
            return Ok(vec![]);
        }
        let pending;
        let footprint = match reader.footprints.get(&object) {
            Some(ObjectFootprint::Saved(saved)) => {
                if registered_only && !saved.registered
                    || !saved.states.iter().flatten().any(|f| f & mask == mask)
                {
                    return Ok(vec![]);
                }
                pending = footprints::load(saved.clone())
                    .map_err(|_| Unsupported)?
                    .ok_or(Unsupported)?;
                &pending
            }
            Some(ObjectFootprint::Created(keys)) => {
                pending = footprints::load_created(*keys)
                    .map_err(|_| Unsupported)?
                    .ok_or(Unsupported)?;
                &pending
            }
            Some(ObjectFootprint::Loaded(data)) => data,
            None if !state.spatial.footprint => return Ok(vec![]),
            None | Some(ObjectFootprint::Unavailable) => return Err(Unsupported),
        };
        if registered_only && !footprint.registered {
            return Ok(vec![]);
        }
        let mut areas = footprint.placement_outlines(delta, mask).peekable();
        if areas.peek().is_none() {
            return Ok(vec![]);
        }
        let angle = if location.flags & 0x80 != 0 {
            footprint.angle.unwrap_or(0.)
        } else {
            let transform = self
                .objects
                .saved_world_transform(object)
                .or_else(|| state.world_transform())
                .ok_or(Unsupported)?;
            lot_angle(
                transform.rotation,
                state.destination_frame.ok_or(Unsupported)?.heading,
            )
        };
        if ![angle, location.x, location.z]
            .into_iter()
            .all(f32::is_finite)
        {
            return Err(Unsupported);
        }
        let offset = if diagonal_angle(angle) {
            self.diagonal_pivot(object, location.flags)?
        } else {
            [0.; 2]
        };
        Ok(areas
            .map(|points| project(points, [location.x, location.z], angle, offset))
            .collect())
    }

    pub(in crate::route_search) fn placement_outlines(
        &self,
        object: u64,
        level: i32,
        mask: u32,
    ) -> Result<Vec<Vec<Point>>, Unsupported> {
        #[cfg(native_stubs)]
        if self.reader.is_some() {
            return self.placed_areas(object, level, mask, false);
        }
        let _ = (level, mask);
        if self
            .objects
            .handle_for_guid(object)
            .and_then(|h| self.objects.get(h))
            .is_some_and(|state| state.spatial.footprint && state.location.is_some())
        {
            Err(Unsupported)
        } else {
            Ok(vec![])
        }
    }

    fn collect_placements(&self, lot: u64, level: i32, categories_only: bool) -> Floor {
        let mut result = Vec::new();
        for state in self.objects.iter() {
            let Some(location) = state.location.filter(|loc| loc.level != i32::MAX) else {
                continue;
            };
            let group = state.group;
            #[cfg(native_stubs)]
            let group = self
                .reader
                .and_then(|r| r.locations.get(&state.guid))
                .map_or(group, |entry| entry.lot);
            if group != lot || i8::try_from(level.wrapping_sub(location.level)).is_err() {
                continue;
            }
            let has_footprint = state.spatial.footprint;
            #[cfg(native_stubs)]
            let has_footprint = has_footprint
                || self
                    .reader
                    .is_some_and(|r| r.footprints.contains_key(&state.guid));
            if !has_footprint {
                continue;
            }
            // Only these categories can affect the candidate. Rejecting the
            // others here avoids loading their FTPT resources on every floor.
            let flags = if categories_only {
                let Some(entry) = self
                    .catalog(state.guid)?
                    .filter(|c| c.build_categories & OCCUPYING_OBJECT != 0)
                else {
                    continue;
                };
                entry.build_categories
            } else {
                0
            };
            #[cfg(native_stubs)]
            let outlines = self.placed_areas(state.guid, level, 5, true)?;
            #[cfg(not(native_stubs))]
            let outlines = self.placement_outlines(state.guid, level, 5)?;
            let areas: Vec<_> = outlines
                .into_iter()
                .filter_map(|points| {
                    Some(Area {
                        bounds: bounds(&points)?,
                        points,
                    })
                })
                .collect();
            if !areas.is_empty() {
                result.push(Placement {
                    owner: state.guid,
                    flags,
                    areas,
                });
            }
        }
        Ok(result)
    }

    pub(super) fn occupying_categories(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
    ) -> Result<Vec<u32>, Unsupported> {
        self.intersections(lot, polygon, level, true, |p| p.flags)
    }

    /// Portal checks observe every registered placement, irrespective of OBJD.
    pub(in crate::route_search) fn lot_placement_ids(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
    ) -> Result<Vec<u64>, Unsupported> {
        self.intersections(lot, polygon, level, false, |p| p.owner)
    }

    fn intersections<T>(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
        categories_only: bool,
        select: impl Fn(&Placement) -> T,
    ) -> Result<Vec<T>, Unsupported> {
        let limits = bounds(polygon).ok_or(Unsupported)?;
        if !self.grids(lot)?.touches_grid(limits, level) {
            return Ok(vec![]);
        }
        let mut cache = self.candidate.placements.borrow_mut();
        let objects = cache
            .entry((lot, level, categories_only))
            .or_insert_with(|| self.collect_placements(lot, level, categories_only))
            .as_ref()
            .map_err(|_| Unsupported)?;
        Ok(objects
            .iter()
            .filter(|object| {
                object
                    .areas
                    .iter()
                    .any(|a| overlap(polygon, limits, &a.points, a.bounds))
            })
            .map(select)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::{candidate::CandidateWorld, world_lot::tests::lot_package};
    use oh_world::native_objects::NativeObjects;

    #[test]
    fn occupied_square_reports_one_word_per_object_even_for_multiple_contacts() {
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0.0, [0, 0]);
        let ground = |_: f32, _: f32| Some(0.);
        let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &ground).unwrap();
        let body = vec![[0.1, 0.1], [0.1, 0.9], [0.9, 0.9], [0.9, 0.1]];
        let area = Area {
            bounds: bounds(&body).unwrap(),
            points: body,
        };
        let mut placed = vec![
            Placement {
                owner: 5,
                flags: 0x10000,
                areas: vec![area.clone(), area.clone()],
            },
            Placement {
                owner: 6,
                flags: 0x40000,
                areas: vec![area.clone()],
            },
        ];
        world
            .candidate
            .placements
            .borrow_mut()
            .insert((0x77, 0, true), Ok(placed.clone()));
        placed.push(Placement {
            owner: 7,
            flags: 0,
            areas: vec![area],
        });
        world
            .candidate
            .placements
            .borrow_mut()
            .insert((0x77, 0, false), Ok(placed));
        let square = [[0.49, 0.49], [0.51, 0.49], [0.51, 0.51], [0.49, 0.51]];
        assert_eq!(
            world.lot_object_flags(0x77, &square, 0),
            Ok(vec![0x10000, 0x40000])
        );
        assert_eq!(world.lot_placement_ids(0x77, &square, 0), Ok(vec![5, 6, 7]));
        let elsewhere = square.map(|[x, z]| [1. + x, z]);
        assert_eq!(world.lot_object_flags(0x77, &elsewhere, 0), Ok(vec![]));
        assert_eq!(world.lot_object_flags(0x77, &square, -1), Ok(vec![]));
    }

    #[test]
    fn lot_clips_the_square_before_fetching_placements() {
        let lot = LotGrids {
            lowest: -1,
            highest: 1,
            width: 2,
            depth: 3,
            ..Default::default()
        };
        assert!(lot.touches_grid([1.99, 2.99, 2.01, 3.01], -1));
        assert!(lot.touches_grid([-0.01, -0.01, 0.01, 0.01], 1));
        assert!(!lot.touches_grid([2., 0., 2.02, 1.], 0));
        assert!(!lot.touches_grid([1., -0.01, 2., 0.], 0));
        assert!(!lot.touches_grid([0., 0., 1., 1.], 2));
    }

    #[test]
    fn location_yaw_is_signed_relative_to_the_group_and_quantized() {
        let half = std::f32::consts::FRAC_PI_4;
        let (s, c) = half.sin_cos();
        let angle = lot_angle([0., -s, 0., c], 0.);
        assert_eq!(angle, -250.0 * f32::from_bits(0x3bcd_e32f));
        assert_eq!(lot_angle([0., s, 0., c], 2. * half), 0.);
        assert_eq!(lot_angle([0., 0., 0., 1.1], 0.), 0.);
        let local = project(&[[1., 0.], [0., 1.]], [3., 4.], angle, [0., 0.]);
        assert!((local[0][1] - 5.).abs() < 1.0e-5);
        assert!((local[1][0] - 2.).abs() < 1.0e-5);
    }

    #[test]
    fn enabled_wall_offsets_distinguish_even_and_diagonal_placements() {
        let diagonal = std::f32::consts::FRAC_PI_4;
        assert!(!diagonal_angle(diagonal * 2.));
        assert!(!diagonal_angle(-diagonal * 2.));
        assert!(diagonal_angle(diagonal));
        assert!(diagonal_angle(-diagonal));
        let catalog = oh_formats::objd::Routing {
            wall_placement: 1,
            ..Default::default()
        };
        assert_eq!(pivot(catalog, 0, 0, 0.), [0., 0.5]);
        assert_eq!(pivot(catalog, 0, 4, 0.), [0.20710678, 0.5]);
        let opposite = oh_formats::objd::Routing {
            build_categories: 0x10000,
            ..catalog
        };
        assert_eq!(pivot(opposite, 0, 2, 0.), [0., -0.5]);
        let fixed = oh_formats::objd::Routing {
            object_flags: 0x100,
            ..catalog
        };
        assert_eq!(pivot(fixed, 4, 4, 0.), [0., 0.]);
        assert_eq!(
            project(&[[0., 0.]], [3., 4.], 0., [0.25, -0.5]),
            [[3.25, 3.5]]
        );
    }
}
