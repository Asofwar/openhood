//! Per-lot routing footprints. The low half of a handle is a saved geometry ID;
//! the high half selects that register within the current world.

use oh_formats::lot_routing::{GeometryData, GeometryRecord, LevelGeometryRef, ObjectShape};

use super::{contours, probe, Probe, RoutePoint, SavedSearchWorld, Unsupported};
use crate::route_search::{
    geometry::LotGeometry,
    planner::portal_state::{PlanParams, PortalCheckCache},
    world_portals::LotPortals,
};

mod obstruction;

pub(super) fn query_cache(path_type: u32, router: u64) -> PortalCheckCache {
    PortalCheckCache::new(Some(PlanParams { path_type, router }))
}

fn local_xz(tables: &LotPortals, point: &RoutePoint) -> [f32; 2] {
    let rows = &tables.connectivity.matrices[0];
    let [x, _, z, _] = point.position;
    [0, 2].map(|column| x * rows[0][column] + z * rows[2][column] + rows[3][column])
}

pub(super) struct Footprint<'a> {
    geometry: &'a LotGeometry,
    entry: LevelGeometryRef,
    pub(super) record: &'a GeometryRecord,
}

impl<'a> Footprint<'a> {
    /// A reference's footprint ID is inverted. Its routing owner is not.
    pub(super) fn owner(&self) -> Result<u64, Unsupported> {
        let id = self.record.proxy_target.unwrap_or(self.entry.geometry_id);
        self.geometry.register.owner(id).ok_or(Unsupported)
    }

    pub(super) fn shape(&self) -> Result<&'a ObjectShape, Unsupported> {
        let mut id = self.entry.geometry_id;
        let register = &self.geometry.register;
        // The loader resolves owners per chain and leaves cycles unresolved.
        self.record.owner.ok_or(Unsupported)?;
        while let Some(next) = register.record(id).ok_or(Unsupported)?.proxy_target {
            id = next;
        }
        self.geometry.live_shape(id)
    }

    pub(super) fn kind(&self) -> Result<u32, Unsupported> {
        let shape = self.shape()?;
        let kind = self
            .geometry
            .register
            .record(shape.index)
            .ok_or(Unsupported)?
            .kind;
        Ok(if kind == 7 {
            10
        } else {
            shape.selector() as u32
        })
    }

    pub(super) fn traversable(&self) -> Result<bool, Unsupported> {
        let info = self
            .geometry
            .raw_info(self.entry, &PortalCheckCache::default())?;
        Ok(probe::traversable(info.class))
    }

    pub(super) fn obstructs(&self) -> Result<bool, Unsupported> {
        if self.record.proxy_target.is_some() {
            self.geometry.allows_path(self.entry, 0)
        } else {
            Ok(!self.traversable()?)
        }
    }

    pub(super) fn parts(&self) -> Result<u32, Unsupported> {
        let record = self
            .geometry
            .register
            .record(self.shape()?.index)
            .ok_or(Unsupported)?;
        Ok(if matches!(record.kind, 4 | 5) { 3 } else { 1 })
    }

    fn contours(&self, part: u32) -> Result<&'a [Vec<[f32; 2]>], Unsupported> {
        if matches!(self.record.kind, 1 | 7) {
            return Ok(&[]);
        }
        let group = self.shape()?.groups.get(part as usize).ok_or(Unsupported)?;
        if group.cached {
            Ok(&group.contours)
        } else if matches!(self.record.kind, 4 | 5 | 6 | 10) {
            // A live component supplies the geometry when this cache is invalid.
            Err(Unsupported)
        } else {
            // The base rebuild clears the group and contributes no vertices.
            Ok(&[])
        }
    }

    pub(super) fn contains(&self, part: u32, [x, _, z, _]: [f32; 4]) -> Result<bool, Unsupported> {
        Ok(self
            .contours(part)?
            .iter()
            .any(|polygon| contours::inside(polygon, [x, z])))
    }

    pub(super) fn covers(&self, at: [f32; 2], radius: f32) -> Result<bool, Unsupported> {
        Ok(self.record.kind == 7
            || self
                .contours(0)?
                .iter()
                .any(|p| contours::covers(p, at, radius)))
    }
}

impl SavedSearchWorld<'_> {
    #[cfg(native_stubs)]
    pub(crate) fn social_free(
        &self,
        at: [f32; 3],
        radius: f32,
        ignore: &[u64],
    ) -> Result<bool, Unsupported> {
        let Some(view) = self.lot_containing(at[0], at[2])? else {
            let nav = self.routing.ok_or(Unsupported)?;
            return Ok(nav
                .blockers
                .point_overlaps([at[0], at[2]], radius, true, 0, 0x100, |_| {
                    nav.sea_level.map(|sea| at[1] > sea).ok_or(Unsupported)
                })?
                .iter()
                .all(|(_, id)| ignore.contains(id)));
        };
        let point = RoutePoint::at(at, view.point_level(at)?);
        let cache = query_cache(0x100, 0).excepting(ignore);
        for id in self.lot_footprints_at(view.id, &point, radius, true, &cache)? {
            let hit = self.footprint(id)?;
            match hit.kind()? {
                1 if !ignore.contains(&hit.owner()?) => return Ok(false),
                2 | 4 | 9 | 12 | 13 | 16 | 17 | 21 | 23 | 29 => return Ok(false),
                _ => {}
            }
        }
        Ok(true)
    }

    #[cfg(native_stubs)]
    pub(crate) fn social_link(&self, a: [f32; 3], b: [f32; 3]) -> Result<bool, Unsupported> {
        let mut previous = None;
        for p in [a, b] {
            let Some(lot) = self.lot_containing(p[0], p[2])? else {
                continue;
            };
            if previous == Some(lot.id) {
                continue;
            }
            previous = Some(lot.id);
            let level = lot.point_level(p)?;
            let start = RoutePoint::at(a, level);
            let end = RoutePoint::at(b, level);
            if !self
                .lot_footprints_between(lot.id, &start, &end, 0.01, true, &query_cache(0x100, 0))?
                .is_empty()
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    #[cfg(native_stubs)]
    pub(crate) fn social_near_portal(
        &self,
        centre: [f32; 3],
        radius: f32,
    ) -> Result<bool, Unsupported> {
        let Some(view) = self.lot_containing(centre[0], centre[2])? else {
            return Ok(false);
        };
        let Some(portals) = self.lot_portals(view.id, None) else {
            return Ok(false);
        };
        let p = view.local(centre);
        let room = self.social_room(centre)?;
        let area = if room == 0 {
            let level = view.point_level(centre)?;
            let Ok(id) = u16::try_from(level + 4) else {
                return Ok(false);
            };
            id
        } else {
            room
        };
        for portal in portals.lot.area_portals(area) {
            for (side, end) in portal.ends.iter().enumerate() {
                if portal.sides[side] != area && portal.sides[1 - side] == area {
                    continue;
                }
                let dx = p.x - end.x;
                let dz = p.z - end.z;
                if dx * dx + dz * dz < radius {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Social jigs use a two-metre neighbourhood of the transformed slot
    /// midpoint. Retain the level and the candidate handles until the next probe.
    #[cfg(native_stubs)]
    pub(crate) fn social_neighbours(&self, at: [f32; 3]) -> Result<Vec<u64>, Unsupported> {
        let Some(view) = self.lot_containing(at[0], at[2])? else {
            return Ok(Vec::new());
        };
        let level = view.point_level(at)?;
        self.lot_footprints_at(
            view.id,
            &RoutePoint::at(at, level),
            2.,
            true,
            &query_cache(0x100, 0),
        )
    }

    #[cfg(native_stubs)]
    pub(crate) fn social_room(&self, at: [f32; 3]) -> Result<u16, Unsupported> {
        let Some(view) = self.lot_containing(at[0], at[2])? else {
            return Ok(0);
        };
        let p = view.local(at);
        let level = view.floor_level(p)?;
        let region = self.grids(view.id)?.region(0, [p.x, p.z], level)?;
        Ok(if region == u16::MAX { 0 } else { region })
    }

    #[cfg(native_stubs)]
    pub(crate) fn social_collision(
        &self,
        owner: u64,
        nearby: &[u64],
        outline: &[[f32; 2]],
    ) -> Result<bool, Unsupported> {
        use crate::route_search::planner::world_grid::{bounds, overlap};
        let Some(area) = bounds(outline) else {
            return Ok(false);
        };
        for &id in nearby {
            let hit = self.footprint(id)?;
            if hit.owner()? == owner {
                continue;
            }
            for part in 0..hit.parts()? {
                if hit
                    .contours(part)?
                    .iter()
                    .any(|p| bounds(p).is_some_and(|b| overlap(outline, area, p, b)))
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Placement tests the centre against the lot's routing map only.
    #[cfg(native_stubs)]
    pub(crate) fn placement_centre_clear(
        &self,
        lot: u64,
        position: [f32; 3],
        level: i32,
    ) -> Result<bool, Unsupported> {
        Ok(self
            .lot_footprints_at(
                lot,
                &RoutePoint::at(position, level),
                0.01,
                true,
                &PortalCheckCache::default(),
            )?
            .is_empty())
    }

    /// Test the actual local outline, including selectors skipped by a
    /// passability-only query. The object's own shape is not an obstacle.
    /// `tunnels` admits the two selectors of tunnel portals.
    #[cfg(native_stubs)]
    pub(crate) fn placement_shape_clear(
        &self,
        lot: u64,
        level: i32,
        object: u64,
        polygon: &[[f32; 2]],
        tunnels: bool,
    ) -> Result<bool, Unsupported> {
        let (key, tables) = self.lot_register(lot)?;
        let geometry = tables.geometry.as_ref().ok_or(Unsupported)?;
        let ids = geometry.footprints_in(
            level,
            Probe::Convex(polygon),
            false,
            &PortalCheckCache::default().excepting([&object]),
        )?;
        for id in ids {
            let hit = self.footprint(key | u64::from(id))?;
            if hit.owner()? == object {
                continue;
            }
            match hit.kind()? {
                19 | 24 if tunnels => {}
                // Selector 18 depends on the routing host's lot-edge flag,
                // which stays on. See `host_sub_path_footprints`.
                2 | 4 | 9 | 12 | 13 | 17 | 18 | 19 | 21 | 23 | 24 => return Ok(false),
                _ => {}
            }
        }
        Ok(true)
    }

    /// Whether no routing shape lies under the outline.
    #[cfg(all(native_stubs, test))]
    pub(crate) fn unshaped(
        &self,
        lot: u64,
        level: i32,
        polygon: &[[f32; 2]],
    ) -> Result<bool, Unsupported> {
        let (_, tables) = self.lot_register(lot)?;
        let geometry = tables.geometry.as_ref().ok_or(Unsupported)?;
        let cache = PortalCheckCache::default();
        let hits = geometry.active_footprints_in(level, Probe::Convex(polygon), false, &cache)?;
        Ok(hits.is_empty())
    }

    pub(in crate::route_search) fn footprint_blocks(
        &self,
        handle: u64,
        cache: &PortalCheckCache,
    ) -> Result<bool, Unsupported> {
        let fp = self.footprint(handle)?;
        Ok(!probe::traversable(
            fp.geometry.raw_info(fp.entry, cache)?.class,
        ))
    }
    pub(super) fn footprint(&self, handle: u64) -> Result<Footprint<'_>, Unsupported> {
        let (_, tables) = self
            .portals
            .get((handle >> 32) as usize)
            .ok_or(Unsupported)?;
        let geometry = tables.geometry.as_ref().ok_or(Unsupported)?;
        let entry = LevelGeometryRef {
            geometry_id: handle as u32,
            metadata: 0,
        };
        let record = geometry
            .register
            .record(entry.geometry_id)
            .ok_or(Unsupported)?;
        Ok(Footprint {
            geometry,
            entry,
            record,
        })
    }

    pub(in crate::route_search) fn route_shape(
        &self,
        handle: u64,
    ) -> Result<&ObjectShape, Unsupported> {
        self.footprint(handle)?.shape()
    }

    pub(in crate::route_search) fn route_shape_padding(
        &self,
        handle: u64,
    ) -> Result<f32, Unsupported> {
        let fp = self.footprint(handle)?;
        if let GeometryData::Proxy { padding, .. } = fp.record.data {
            return Ok(padding);
        }
        let shape = fp.shape()?;
        Ok(if shape.flags & 0x200_0000 != 0 {
            shape.clearance
        } else {
            0.0
        })
    }

    pub(in crate::route_search) fn route_shape_intersects(
        &self,
        handle: u64,
        part: u32,
        from: [f32; 2],
        to: [f32; 2],
        radius: f32,
    ) -> Result<bool, Unsupported> {
        let fp = self.footprint(handle)?;
        Ok(fp
            .contours(part)?
            .iter()
            .any(|p| contours::intersects(p, from, to, radius)))
    }

    fn lot_register(&self, lot: u64) -> Result<(u64, &LotPortals), Unsupported> {
        let (index, (_, tables)) = self
            .portals
            .iter()
            .enumerate()
            .find(|(_, (id, _))| *id == lot)
            .ok_or(Unsupported)?;
        let key = u32::try_from(index).map_err(|_| Unsupported)?;
        Ok((u64::from(key) << 32, tables))
    }

    pub(in crate::route_search) fn footprint_handle(
        &self,
        lot: u64,
        geometry_id: u32,
    ) -> Result<u64, Unsupported> {
        let (key, tables) = self.lot_register(lot)?;
        tables
            .geometry
            .as_ref()
            .and_then(|g| g.register.record(geometry_id))
            .ok_or(Unsupported)?;
        Ok(key | u64::from(geometry_id))
    }

    /// An origin check only needs a yes/no answer. Unlike handle lookups,
    /// it can read a moved passage before it has a saved register ID.
    pub(in crate::route_search) fn lot_origin_open(
        &self,
        lot: u64,
        point: &RoutePoint,
        cache: &mut PortalCheckCache,
    ) -> Result<bool, Unsupported> {
        let (_, tables) = self.lot_register(lot)?;
        let geometry = tables.geometry.as_ref().ok_or(Unsupported)?;
        tables.connectivity.seed_geometry(cache);
        let probe = Probe::circle(local_xz(tables, point), 0.01);
        Ok(geometry
            .active_footprints_in(point.level, probe, true, cache)?
            .is_empty())
    }

    pub(in crate::route_search) fn lot_footprints_at(
        &self,
        lot: u64,
        point: &RoutePoint,
        radius: f32,
        filtered: bool,
        cache: &PortalCheckCache,
    ) -> Result<Vec<u64>, Unsupported> {
        let (key, tables) = self.lot_register(lot)?;
        let geometry = tables.geometry.as_ref().ok_or(Unsupported)?;
        let probe = Probe::circle(local_xz(tables, point), radius);
        let ids = geometry.footprints_in(point.level, probe, filtered, cache)?;
        Ok(ids.into_iter().map(|id| key | u64::from(id)).collect())
    }

    pub(in crate::route_search) fn route_footprints_near(
        &self,
        point: &RoutePoint,
        radius: f32,
        filtered: bool,
        path_type: u32,
    ) -> Result<Option<Vec<u64>>, Unsupported> {
        let [x, _, z, _] = point.position;
        let Some(lot) = self.lot_containing(x, z)? else {
            return Ok(None);
        };
        let cache = query_cache(path_type, 0).excepting([&self.filter.follower]);
        self.lot_footprints_at(lot.id, point, radius, filtered, &cache)
            .map(Some)
    }

    pub(in crate::route_search) fn lot_footprints_between(
        &self,
        lot: u64,
        from: &RoutePoint,
        to: &RoutePoint,
        radius: f32,
        filtered: bool,
        cache: &PortalCheckCache,
    ) -> Result<Vec<u64>, Unsupported> {
        let (key, tables) = self.lot_register(lot)?;
        let geometry = tables.geometry.as_ref().ok_or(Unsupported)?;
        let probe = Probe::segment(local_xz(tables, from), local_xz(tables, to), radius);
        let ids = geometry.footprints_in(from.level, probe, filtered, cache)?;
        Ok(ids.into_iter().map(|id| key | u64::from(id)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::{
        candidate::CandidateWorld, geometry::tests::Fixture, world_lot::tests::lot_package,
    };
    use oh_world::native_objects::NativeObjects;

    #[test]
    fn proxies_have_distinct_ids_but_share_the_owner_and_selector() {
        let mut lot = Fixture::default();
        let shape = lot.shape(3, 9, 1, 1.0, 0);
        let proxy = lot.proxy(1, u64::MAX, true);
        lot.leaf(0, &[(shape, 1 << 9), (proxy, 1 << 9)]);
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0.0, [0, 0]);
        let mut world =
            SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
        world.portals = vec![(0x77, lot.lot())].into();
        let point = RoutePoint::at([0.5, 5.0, 0.5], -1);
        let plain = world.footprint_handle(0x77, 1).unwrap();
        let proxy = world.footprint_handle(0x77, 2).unwrap();
        assert_eq!(
            world.footprints_near(&point, 0.1, 0),
            Ok(Some(vec![plain, proxy]))
        );
        assert_eq!(
            world.footprints_between(&point, &point, 0),
            Ok(Some(vec![]))
        );
        assert_eq!(world.footprint_id(plain), Ok(101));
        assert_eq!(world.footprint_id(proxy), Ok(!101));
        assert_eq!(world.footprint_owner_id(proxy), Ok(101));
        assert_eq!(world.footprint_kind(proxy), Ok(9));
        assert_eq!(world.footprint_owner_traversable(plain), Ok(true));
        assert_eq!(world.footprint_flag(plain), Ok(false));
        assert_eq!(world.footprint_flag(proxy), Ok(true));
        assert_eq!(world.footprint_owner_5c(proxy), Ok(true));
        assert_eq!(world.footprint_owner_c0(proxy), Ok(false));
        assert_eq!(world.footprint_owner_unbound(proxy), Ok(true));
        assert_eq!(world.route_shape_padding(proxy), Ok(0.125));
        assert_eq!(world.route_shape(proxy).unwrap().index, 1);
        assert_eq!(world.footprint_kind(u64::MAX), Err(Unsupported));
    }
}
