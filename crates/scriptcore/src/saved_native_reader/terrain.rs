//! World-level graph queries and publication of pending routing edits.

use super::{record_unimplemented_in, routes::obstruction::query_world, Reader, READERS};
use crate::{
    route_plan::Unsupported,
    route_search::{
        planner::{
            connectivity::{refresh_area, LotConnectivity},
            streets::{world::nearest_component, Components},
            world_grid::WorldGrid,
        },
        world::{RouteFilter, SavedSearchWorld, SearchCache},
        SearchWorld,
    },
    save_resource_scope,
};
use std::collections::BTreeSet;

/// Both probes select a single land waypoint, even if the origin is in water.
pub(crate) fn connected([x, _, z]: [f32; 3], [u, _, v]: [f32; 3]) -> bool {
    if ![x, z, u, v].into_iter().all(f32::is_finite) {
        return false;
    }
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_mut().filter(|r| r.routing.is_some()) else {
        return false;
    };
    let result = query_world(reader, RouteFilter::default(), |world| {
        world.world_failure()?;
        let Some(first) = nearest_component(world, [x, z], [u, v])? else {
            return Ok(false);
        };
        // The reverse probe ranks candidates against the two X coordinates.
        Ok(nearest_component(world, [u, v], [x, u])? == Some(first))
    });
    result.unwrap_or_else(|_| {
        record_unimplemented_in(reader, "World_ArePointsConnectedByLand");
        false
    })
}

pub(super) fn prepare_lot(
    world: &SavedSearchWorld<'_>,
    id: u64,
    geometry_changed: bool,
) -> Result<LotConnectivity, Unsupported> {
    let view = world.lot_portals(id, None).ok_or(Unsupported)?;
    let mut lot = LotConnectivity::clone(&view.lot.connectivity);
    if geometry_changed {
        disconnect(&mut lot);
    }
    connect(world, id, lot)
}

/// The tables of a lot in new rooms, without the passages of these owners.
pub(super) fn prepare_lot_without(
    world: &SavedSearchWorld<'_>,
    id: u64,
    owners: &BTreeSet<u64>,
) -> Result<LotConnectivity, Unsupported> {
    let mut lot = world.without_owners(id, owners)?;
    disconnect(&mut lot);
    connect(world, id, lot)
}

fn disconnect(lot: &mut LotConnectivity) {
    lot.tunnels_built = false;
    for area in &mut lot.areas {
        area.connected = false;
    }
}

fn connect(
    world: &SavedSearchWorld<'_>,
    id: u64,
    mut lot: LotConnectivity,
) -> Result<LotConnectivity, Unsupported> {
    let view = world.lot_portals(id, None).ok_or(Unsupported)?;
    if !view.rebuild(&mut lot)? {
        return Err(Unsupported);
    }
    for index in 0..lot.areas.len() {
        let area = u16::try_from(index).map_err(|_| Unsupported)?;
        if !refresh_area(&view, &mut lot, area)? {
            return Err(Unsupported);
        }
    }
    Ok(lot)
}

fn rebuild(reader: &mut Reader) -> Result<(), Unsupported> {
    let Some(routing) = reader.routing.as_ref() else {
        return Ok(());
    };
    let refresh_grid = reader.routes.layout_changed
        || routing.grid.cells.is_empty()
        || !routing.dirty_lots.is_empty();
    let pending: BTreeSet<_> = reader
        .portal_edits
        .pending()
        .chain(routing.dirty_lots.iter().copied())
        .collect();
    if !refresh_grid && pending.is_empty() {
        return Ok(());
    }
    let package = save_resource_scope::active_package()
        .map_err(|_| Unsupported)?
        .ok_or(Unsupported)?;
    let cache = SearchCache::default();
    let ground = |x, z| routing.terrain.height(x, z).ok().map(|h| h as f32);
    let world = SavedSearchWorld::from_routing(
        reader,
        &package,
        &cache,
        &ground,
        Default::default(),
        RouteFilter::default(),
        None,
    )
    .ok_or(Unsupported)?;
    world.world_failure()?;
    let mut lots = Vec::with_capacity(pending.len());
    for id in pending {
        let data = prepare_lot(&world, id, routing.dirty_lots.contains(&id))?;
        lots.push((id, data));
    }
    let grid = if refresh_grid {
        let identity = save_resource_scope::world_identity().ok_or(Unsupported)?;
        Some(WorldGrid::build(&world, identity).map_err(|_| Unsupported)?)
    } else {
        None
    };
    world.world_failure()?;
    // A failed rebuild must leave the old cache, links and pending edits intact.
    let routing = reader.routing.as_mut().ok_or(Unsupported)?;
    if let Some(prepared) = grid {
        routing.components = Components::new(&routing.graph);
        prepared.publish(routing);
    }
    for (id, data) in lots {
        reader.portal_edits.publish(id, data);
    }
    reader.routes.cache = cache;
    reader.routes.layout_changed = false;
    routing.dirty_lots.clear();
    reader.touch_none();
    Ok(())
}

/// Flush routing changes without replacing running jobs or exiting the editor.
pub(crate) fn build() {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers.active.as_mut() {
        if rebuild(reader).is_err() {
            record_unimplemented_in(reader, "World_BuildRoutingDataImpl");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        saved_native_reader::{SavedNativeReader, TEST_WORLD},
        saved_world_routing::routing_fixture,
        world_name::WorldIdentity,
    };
    use oh_dbpf::{Package, PackageWriter, Tgi};
    use oh_world::native_objects::NativeObjects;
    use std::sync::Arc;

    #[test]
    fn a_build_publishes_land_components_and_water_together() -> anyhow::Result<()> {
        let _lock = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut writer = PackageWriter::new();
        let layers = Tgi {
            type_id: 0x9062_0000,
            group: 1,
            instance: 1,
        };
        writer.add(layers, &[2, 0, 0, 0, 0, 0, 0, 0], false)?;
        let package = Arc::new(Package::from_bytes(writer.finish()?)?);
        let _resources =
            save_resource_scope::mount_saved_world(package, Some(WorldIdentity::UNDEFINED), None)?;
        let mut routing = routing_fixture(7, false);
        routing.extents = Some([0., 0., 16., 16.]);
        routing.sea_level = Some(2.);
        let mounted = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            1,
            vec![],
            Default::default(),
            Some(routing),
        )?;
        let a = [2., f32::NAN, 1.];
        let b = [12., -100., 1.];
        assert!(connected(a, b));
        assert!(!connected(a, [500.; 3]));
        {
            let mut readers = READERS.lock().unwrap();
            let graph = &mut readers
                .active
                .as_mut()
                .unwrap()
                .routing
                .as_mut()
                .unwrap()
                .graph;
            for (i, node) in graph.nodes.iter_mut().enumerate() {
                node.edges[0].target = i;
            }
        }
        build();
        assert!(!connected(a, b));
        assert!(connected(a, [2., 500., 1.]));
        let revision = {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            assert!(reader.routing.as_ref().unwrap().grid.contains([5., 7.]));
            reader.query_revision
        };
        build();
        assert_eq!(
            READERS
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .query_revision,
            revision
        );
        assert!(mounted.unsupported_calls()?.is_empty());
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.routes.invalidate_lot_layout();
            rebuild(reader).unwrap();
            assert!(!reader.routes.layout_changed);
            assert_eq!(reader.query_revision, revision.wrapping_add(1));
            let revision = reader.query_revision;
            reader.routes.invalidate_lot_layout();
            reader.routing.as_mut().unwrap().dirty_lots.insert(91);
            assert!(rebuild(reader).is_err());
            assert!(reader.routes.layout_changed);
            assert_eq!(reader.query_revision, revision);
            let routing = reader.routing.as_ref().unwrap();
            assert!(routing.dirty_lots.contains(&91));
            assert!(routing.grid.contains([5., 7.]));
        }
        Ok(())
    }
}
