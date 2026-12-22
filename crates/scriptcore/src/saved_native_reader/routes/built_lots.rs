//! Lots whose walls, floors or ground no longer match their routing data.

use super::super::Reader;
use crate::{route_search::world::SearchCache, save_resource_scope};

/// Says that a lot was edited, once the package has its new grids. This holds
/// until the world is unmounted, since the routing data in the package stays
/// that of the original.
pub(in crate::saved_native_reader) fn mark(reader: &mut Reader, lot: u64) {
    let package = save_resource_scope::active_package();
    if let (Some(routing), Ok(Some(package))) = (&mut reader.routing, package) {
        routing.built_lots.insert(lot);
        reader.routes.cache.renew_lot(&package, lot, routing);
    } else {
        reader.routes.cache = Default::default();
    }
}

/// The same for a script that moves the ground vertex by vertex. The elevation
/// grids of the cache have to be up to date already.
pub(in crate::saved_native_reader) fn mark_ground(reader: &mut Reader, lot: u64) {
    if let Some(routing) = &mut reader.routing {
        routing.built_lots.insert(lot);
        reader.routes.cache.move_ground(lot);
    }
}

/// Marks the lots of a save that OpenHood wrote after they were edited. It
/// writes the grids of a lot, but not its shapes.
pub(super) fn find(reader: &mut Reader) -> Vec<u64> {
    let Some(routing) = &mut reader.routing else {
        return Vec::new();
    };
    let lots = routing.lots.iter().map(|lot| lot.id());
    let package = save_resource_scope::active_package().ok().flatten();
    let Some(built) = package.and_then(|package| SearchCache::built_lots(&package, lots)) else {
        eprintln!("ROUTE_SHAPES the lots of the save cannot be read");
        return Vec::new();
    };
    if !built.is_empty() {
        routing.built_lots.extend(&built);
        reader.routes.cache = Default::default();
    }
    built
}
