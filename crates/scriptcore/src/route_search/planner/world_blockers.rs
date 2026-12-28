//! World-space route obstacles. See `docs/scriptcore/RouteWorldBlockers.md`.

use std::{collections::HashMap, panic::Location};

use super::{job::PlanParams, portal_cost::path_type_mask};
use crate::{
    route_plan::Unsupported,
    routing_obstacles::{outline_contains, outline_within_radius},
};

mod contour;
mod registration;
#[cfg(native_stubs)]
pub(crate) use registration::{largest_padding, widest_contour, WaterLinks};

#[cfg(test)]
pub(crate) mod tests;

type Point = [f32; 2];
type Bounds = [f32; 4];

const BUCKET: f32 = 256.0;

/// The world grid marks whole 4 m cells an outline crosses, so an outline
/// changes answers up to one cell diagonal (rounded up) away from itself.
const CELL_REACH: f32 = 6.0;

fn water_only(mask: u64) -> bool {
    mask != 0 && mask & 0xffff_f020_3fff_f87f == 0
}

/// The cause of a refused segment query, for diagnostics.
#[cfg_attr(not(native_stubs), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SegmentRefusal {
    /// An end point is not finite.
    NonFinite,
    /// The shapes of this owner were invalidated at `site` and not
    /// registered again.
    UnknownOwner {
        owner: u64,
        site: &'static Location<'static>,
    },
    /// The ground height for the sea test failed at this point.
    Height(Point),
    /// No cause was identified.
    Other,
}

impl std::fmt::Display for SegmentRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NonFinite => f.write_str("non_finite"),
            Self::UnknownOwner { owner, site } => {
                write!(f, "stale_owner:{owner:016X}@{}", place(site))
            }
            Self::Height([x, z]) => write!(f, "height:{x},{z}"),
            Self::Other => f.write_str("other"),
        }
    }
}

/// A source line without the path of the build.
fn place(site: &Location<'_>) -> String {
    let file = site.file().replace('\\', "/");
    let file = file
        .rsplit_once("/src/")
        .map_or(file.as_str(), |(_, path)| path);
    format!("{file}:{}", site.line())
}

/// Owner of a direct shape, also used by its references.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShapeOwner {
    Object,
    Sim,
    Other,
}

struct Blocker {
    lot: u64,
    source: u64,
    key: u64,
    mask: u64,
    subject: u64,
    owner_kind: ShapeOwner,
    selector: i8,
    bounds: Bounds,
    contours: Vec<Vec<Point>>,
}

impl Blocker {
    fn owner(&self) -> u64 {
        if self.mask == u64::MAX {
            self.key
        } else {
            !self.key
        }
    }

    fn applies(&self, follower: u64, path_type: u32, required: u64) -> bool {
        self.owner() != follower
            && (self.subject == 0 || self.subject == follower)
            && (self.mask == u64::MAX || path_type != 0)
            && self.mask & required == required
    }

    fn overlaps(&self, [x, z, far_x, far_z]: Bounds) -> bool {
        let [left, top, right, bottom] = self.bounds;
        far_x >= left && x < right && far_z >= top && z < bottom
    }

    /// The segment meets one of the contours. The caller has checked that it
    /// reaches the bounds.
    fn intersects(&self, from: Point, to: Point) -> bool {
        let inside = |p| {
            self.contours
                .iter()
                .any(|outline| outline_contains(outline, p))
        };
        inside(from)
            || (from != to
                && (inside(to)
                    || self
                        .contours
                        .iter()
                        .any(|outline| contour::crosses(outline, from, to))))
    }
}

/// The point is at most `distance` away from the segment. A distance that
/// cannot be computed counts as near.
pub(crate) fn within(point: Point, from: Point, to: Point, distance: f32) -> bool {
    let [dx, dz] = [to[0] - from[0], to[1] - from[1]];
    let [x, z] = [point[0] - from[0], point[1] - from[1]];
    let length = dx * dx + dz * dz;
    let at = if length > 0.0 {
        ((x * dx + z * dz) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let found = (x - dx * at).hypot(z - dz * at);
    found.is_nan() || found <= distance
}

/// An owner whose shapes were invalidated and not registered again.
struct Unknown {
    /// Where they were invalidated.
    site: &'static Location<'static>,
    /// Centre and radius of a circle that holds every shape it may have.
    reach: Option<(Point, f32)>,
}

impl Unknown {
    /// A shape of this owner may change the answer within `padding` of the
    /// segment. Without a known reach it always may.
    fn touches(&self, from: Point, to: Point, padding: f32) -> bool {
        let Some((center, radius)) = self.reach else {
            return true;
        };
        within(center, from, to, radius + padding + CELL_REACH)
    }
}

/// Footprints extending beyond a lot, indexed independently of the routing tiles.
pub(crate) struct WorldBlockers {
    extents: Bounds,
    width: usize,
    buckets: Vec<Vec<usize>>,
    entries: Vec<Blocker>,
    stale: HashMap<u64, Unknown>,
    exterior: HashMap<u64, (bool, i8)>,
}

struct Query<'a> {
    from: Point,
    to: Point,
    follower: u64,
    path_type: u32,
    ignored: &'a [u64],
    /// None for a single point, otherwise whether this is a water segment.
    water: Option<bool>,
}

impl WorldBlockers {
    /// The caller validates the world size against the loaded terrain.
    pub(crate) fn new(extents: Bounds) -> Result<Self, Unsupported> {
        let [x, z, far_x, far_z] = extents;
        let count = |size: f32| ((size + BUCKET - 1.0) / BUCKET) as usize;
        let width = count(far_x - x);
        let height = count(far_z - z);
        let len = width.checked_mul(height).ok_or(Unsupported)?;
        if len == 0 || len > i32::MAX as usize || !extents.into_iter().all(f32::is_finite) {
            return Err(Unsupported);
        }
        Ok(Self {
            extents,
            width,
            buckets: vec![Vec::new(); len],
            entries: Vec::new(),
            stale: HashMap::new(),
            exterior: Default::default(),
        })
    }

    /// A full-mask object blocks every cell of its expanded bounds once.
    pub(crate) fn shore_bounds(&self, source: Option<u64>) -> impl Iterator<Item = Bounds> + '_ {
        self.entries
            .iter()
            .filter(move |entry| {
                entry.owner_kind == ShapeOwner::Object
                    && entry.mask == u64::MAX
                    && (source.is_none() || source == Some(entry.source))
            })
            .map(|entry| entry.bounds)
    }

    /// Removal visits every stored bucket copy without querying shape type.
    pub(crate) fn released_bounds(&self, source: u64) -> impl Iterator<Item = Bounds> + '_ {
        self.entries
            .iter()
            .filter(move |entry| {
                entry.source == source
                    && entry.owner_kind != ShapeOwner::Sim
                    && entry.subject == 0
                    && entry.mask == u64::MAX
            })
            .flat_map(|entry| self.covered(entry.bounds).map(|_| entry.bounds))
    }

    /// Each occupied bucket registers the outline with the world grid. The
    /// grid cannot tell who asks, so contours for one follower stay out.
    pub(crate) fn outlines(&self) -> impl Iterator<Item = (u64, u64, u64, &[Point])> {
        self.outlines_for(None)
    }

    pub(crate) fn outlines_for(
        &self,
        source: Option<u64>,
    ) -> impl Iterator<Item = (u64, u64, u64, &[Point])> {
        self.entries
            .iter()
            .filter(move |entry| {
                entry.subject == 0 && (source.is_none() || source == Some(entry.source))
            })
            .flat_map(|entry| {
                self.covered(entry.bounds).flat_map(move |_| {
                    entry
                        .contours
                        .iter()
                        .map(move |outline| (entry.lot, entry.key, entry.mask, outline.as_slice()))
                })
            })
    }

    /// All entries from one direct shape have to leave both spatial indices,
    /// even references whose query key is the complement of the owner.
    #[track_caller]
    pub(crate) fn invalidate(&mut self, source: u64, mut clear: impl FnMut(u64, u64, u64)) {
        self.stale.insert(
            source,
            Unknown {
                site: Location::caller(),
                reach: None,
            },
        );
        let previous = self.entries.len();
        self.entries.retain(|entry| {
            if entry.source == source {
                clear(entry.lot, entry.key, entry.mask);
                false
            } else {
                true
            }
        });
        if self.entries.len() != previous {
            self.buckets.iter_mut().for_each(Vec::clear);
            for (id, entry) in self.entries.iter().enumerate() {
                for bucket in self.covered(entry.bounds) {
                    self.buckets[bucket].push(id);
                }
            }
        }
    }

    pub(crate) fn exterior_info(&self, owner: u64) -> Option<(bool, i8)> {
        self.exterior.get(&owner).copied()
    }

    /// Limits the refusals of an invalidated owner to a circle that holds
    /// every shape it may have.
    #[track_caller]
    pub(crate) fn limit(&mut self, source: u64, center: Point, radius: f32) {
        let unknown = self.stale.entry(source).or_insert(Unknown {
            site: Location::caller(),
            reach: None,
        });
        unknown.reach = Some((center, radius));
    }

    /// The owner has no footprint in the world any more.
    pub(crate) fn withdraw(&mut self, source: u64) {
        self.stale.remove(&source);
        self.exterior.remove(&source);
    }

    pub(crate) fn resolved(&mut self, source: u64) {
        self.stale.remove(&source);
    }

    /// Where the shapes of an owner that has none now were invalidated.
    pub(crate) fn lost_at(&self, owner: u64) -> Option<String> {
        self.stale.get(&owner).map(|unknown| place(unknown.site))
    }

    /// The lowest owner whose shapes are invalidated, not yet registered
    /// again and possibly within `padding` of the segment, other than the
    /// follower and the ignored objects.
    fn unknown_owner(
        &self,
        [from, to]: [Point; 2],
        padding: f32,
        follower: u64,
        ignored: &[u64],
    ) -> Option<(u64, &'static Location<'static>)> {
        self.stale
            .iter()
            .filter(|&(id, unknown)| {
                *id != follower && !ignored.contains(id) && unknown.touches(from, to, padding)
            })
            .map(|(&id, unknown)| (id, unknown.site))
            .min_by_key(|&(id, _)| id)
    }

    /// Why [`Self::segment_blocked`] refused, given the first point whose
    /// sea test failed, if any.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    pub(crate) fn segment_refusal(
        &self,
        from: Point,
        to: Point,
        params: &PlanParams,
        ignored: &[u64],
        failed_height: Option<Point>,
    ) -> SegmentRefusal {
        if !from.into_iter().chain(to).all(f32::is_finite) {
            SegmentRefusal::NonFinite
        } else if let Some((owner, site)) =
            self.unknown_owner([from, to], 0.0, params.follower, ignored)
        {
            SegmentRefusal::UnknownOwner { owner, site }
        } else if let Some(point) = failed_height {
            SegmentRefusal::Height(point)
        } else {
            SegmentRefusal::Other
        }
    }

    /// Sorted, unique owners within the query radius and their source lots.
    pub(crate) fn point_overlaps(
        &self,
        point: Point,
        radius: f32,
        check_contour: bool,
        follower: u64,
        path_type: u32,
        above_sea: impl Fn(Point) -> Result<bool, Unsupported>,
    ) -> Result<Vec<(u64, u64)>, Unsupported> {
        if let Some((owner, _)) = self.unknown_owner([point, point], radius, follower, &[]) {
            return Err(crate::route_search::unreadable::refuse(owner));
        }
        let [x, z] = point;
        let bounds = [x - radius, z - radius, x + radius, z + radius];
        if radius < 0.0 || !bounds.into_iter().all(f32::is_finite) {
            return Err(Unsupported);
        }
        let height = self.buckets.len() / self.width;
        let cell = |value: f32, width: usize| ((value / BUCKET) as usize).min(width - 1);
        let columns = cell(bounds[0], self.width)..=cell(bounds[2], self.width);
        let rows = cell(bounds[1], height)..=cell(bounds[3], height);
        let mut hits = Vec::new();
        let required = path_type_mask(path_type);
        for row in rows {
            for col in columns.clone() {
                for &id in &self.buckets[row * self.width + col] {
                    let entry = &self.entries[id];
                    if (follower != 0 && !entry.applies(follower, path_type, required))
                        || (water_only(entry.mask) && above_sea(point)?)
                        || !entry.overlaps(bounds)
                    {
                        continue;
                    }
                    if !check_contour
                        || entry
                            .contours
                            .iter()
                            .any(|outline| outline_within_radius(outline, point, radius))
                    {
                        hits.push((entry.lot, entry.owner()));
                    }
                }
            }
        }
        hits.sort_unstable_by_key(|&(lot, owner)| (owner, lot));
        hits.dedup_by_key(|entry| entry.1);
        Ok(hits)
    }

    /// The spatial index also contains outlines extending past lot
    /// boundaries. Only a matching external registration supplies a result.
    pub(crate) fn outside_obstruction(
        &self,
        point: Point,
        radius: f32,
        follower: u64,
        path_type: u32,
        ignored: &[u64],
        above_sea: impl Fn(Point) -> Result<bool, Unsupported>,
    ) -> Result<u64, Unsupported> {
        let overlaps = self.point_overlaps(point, radius, true, follower, path_type, above_sea)?;
        for (_, owner) in overlaps {
            if owner != follower
                && !ignored.contains(&owner)
                && self.entries.iter().any(|shape| {
                    shape.lot == 0 && shape.owner() == owner && matches!(shape.selector, 1 | 20)
                })
            {
                return Ok(owner);
            }
        }
        Ok(0)
    }

    pub(crate) fn point_blocked(
        &self,
        point: Point,
        ignored: &[u64],
        follower: u64,
        path_type: u32,
        above_sea: impl Fn(Point) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        self.blocked(
            Query {
                from: point,
                to: point,
                ignored,
                follower,
                path_type,
                water: None,
            },
            above_sea,
        )
    }

    pub(crate) fn segment_blocked(
        &self,
        from: Point,
        to: Point,
        params: &PlanParams,
        water: bool,
        ignored: &[u64],
        above_sea: impl Fn(Point) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        self.blocked(
            Query {
                from,
                to,
                ignored,
                follower: params.follower,
                path_type: params.path_type,
                water: Some(water),
            },
            above_sea,
        )
    }

    fn blocked(
        &self,
        query: Query<'_>,
        above_sea: impl Fn(Point) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        let Query {
            from,
            to,
            follower,
            path_type,
            ignored,
            water,
        } = query;
        if !from.into_iter().chain(to).all(f32::is_finite) {
            return Err(Unsupported);
        }
        if let Some((owner, _)) = self.unknown_owner([from, to], 0.0, follower, ignored) {
            return Err(crate::route_search::unreadable::refuse(owner));
        }
        let required = path_type_mask(path_type);
        let bounds = [
            from[0].min(to[0]),
            from[1].min(to[1]),
            from[0].max(to[0]),
            from[1].max(to[1]),
        ];
        // Whether an end lies above the sea, asked at most once.
        let mut dry = None;
        for index in self.covered([from[0], from[1], to[0], to[1]]) {
            for &id in &self.buckets[index] {
                let entry = &self.entries[id];
                // A bucket is large and most of its shapes are far away. The
                // first water shape still asks for the sea, which can fail.
                let near = entry.overlaps(bounds);
                if !near && (dry.is_some() || !water_only(entry.mask)) {
                    continue;
                }
                let owner = entry.owner();
                if !entry.applies(follower, path_type, required) {
                    continue;
                }
                if water.is_none() && ignored.contains(&owner) {
                    continue;
                }
                if water_only(entry.mask) {
                    let dry = match dry {
                        Some(dry) => dry,
                        None => {
                            *dry.insert(above_sea(from)? || (water.is_some() && above_sea(to)?))
                        }
                    };
                    if dry {
                        continue;
                    }
                }
                if let Some(on_water) = water {
                    if (on_water && entry.owner_kind == ShapeOwner::Sim) || ignored.contains(&owner)
                    {
                        continue;
                    }
                }
                if near && entry.intersects(from, to) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn covered(&self, [x, z, end_x, end_z]: Bounds) -> impl Iterator<Item = usize> {
        let width = self.width;
        let len = self.buckets.len();
        let span = |a: f32, b: f32, last: usize| {
            let [a, b] = [a, b].map(|value| (value / BUCKET) as i32 as u32 as usize);
            a.min(b)..=a.max(b).min(last)
        };
        let columns = span(x, end_x, len - 1);
        span(z, end_z, (len - 1) / width).flat_map(move |row| {
            columns
                .clone()
                .map(move |col| col + row * width)
                .take_while(move |&i| i < len)
        })
    }

    fn insert(&mut self, entry: Blocker) {
        let [x, z, far_x, far_z] = self.extents;
        let [left, top, right, bottom] = entry.bounds;
        if left < x || top < z || right >= far_x || bottom >= far_z {
            return;
        }
        for index in self.covered(entry.bounds) {
            self.buckets[index].push(self.entries.len());
        }
        self.entries.push(entry);
    }
}
