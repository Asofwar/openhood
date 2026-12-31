//! Create and retire live lot managers together with their resource overlays.
//! A houseboat has a stationary simulation lot beyond the main world; its hull
//! only changes the transform shown to the player.
use super::super::{
    inventory::lists_without_owners, lot_roster, Reader, SavedPlacedLocation, READERS,
};
use crate::{
    save_resource_scope as scope, saved_world_objects::edit_lot_manager, script_events::lot_event,
};
use oh_dbpf::Tgi;
use oh_formats::{lot_routing::LotPlacement, types};
use std::collections::BTreeMap;

mod deck;

fn dimensions(width: u32, depth: u32) -> [u32; 2] {
    [width, depth].map(|n| (n as i32).clamp(4, 64) as u32)
}

fn free_frame(
    [min_x, _, max_x, max_z]: [f32; 4],
    sea: Option<f32>,
    expanded: bool,
    lots: &[LotPlacement],
) -> Option<[f32; 3]> {
    let first_x = min_x + 8.;
    let first_z = max_z + 8.;
    let height = sea.unwrap_or(-100.) + 3.;
    let width = (max_x - min_x) as i32;
    if width <= 0 || ![first_x, first_z, height].into_iter().all(f32::is_finite) {
        return None;
    }
    let columns = ((width - 8) / 72).max(1);
    let limit = max_z + if expanded { 2048. } else { 0. };
    for n in 0..256 {
        let row = n / columns;
        let x = first_x + (n % columns * 72) as f32;
        let z = first_z + (row * 72) as f32;
        if row > 0 && (first_x >= max_x || z + 72. >= limit) {
            break;
        }
        if !lots
            .iter()
            .any(|place| place.contains_world_xz([x + 0.5, height, z + 0.5]))
        {
            return Some([x, height, z]);
        }
    }
    None
}

fn free_id(reader: &Reader) -> Option<u64> {
    crate::download_content::object_guid(|id| {
        id == 0
            || id == u64::MAX
            || reader.global_object_group == id
            || reader.lot_ids.contains(&id)
            || reader.world.handle_for_guid(id).is_some()
    })
}

fn reserve(class: u32, subtype: u32, size: [u32; 2]) -> Option<(u32, deck::Deck)> {
    let expanded = crate::resources::installed_product_flags() & 0x40000 != 0;
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    let routing = reader.routing.as_ref()?;
    let origin = free_frame(routing.extents?, routing.sea_level, expanded, &routing.lots)?;
    let id = free_id(reader)?;
    Some((
        reader.handle,
        deck::Deck {
            id,
            origin,
            size,
            class,
            subtype,
        },
    ))
}

fn install(width: u32, depth: u32, class: u32, subtype: u32) -> Option<u64> {
    let package = scope::active_package().ok()??;
    let (owner, deck) = reserve(class, subtype, dimensions(width, depth))?;
    let resources = deck.resources();
    publish(&package, owner, deck, resources)
}

/// The world editor supplies samples from the active height map. Keep the
/// checked package identity and reader handle up to the publication point.
pub(crate) fn create_land(
    package: &std::sync::Arc<oh_dbpf::Package>,
    owner: u32,
    origin: [f32; 3],
    size: [u32; 2],
    [class, subtype]: [u32; 2],
    heading: f32,
    heights: &[f32],
) -> Option<u64> {
    if size != dimensions(size[0], size[1])
        || !heading.is_finite()
        || heights.len() != ((size[0] + 1) * (size[1] + 1)) as usize
        || !heights.iter().chain(origin.iter()).all(|n| n.is_finite())
    {
        return None;
    }
    let id = {
        let readers = READERS.lock().ok()?;
        free_id(readers.active.as_ref().filter(|r| r.handle == owner)?)?
    };
    let plot = deck::Deck {
        id,
        origin,
        size,
        class,
        subtype,
    };
    let resources = plot.ground_resources(heading, heights);
    publish(package, owner, plot, resources)
}

fn publish(
    package: &std::sync::Arc<oh_dbpf::Package>,
    owner: u32,
    deck: deck::Deck,
    mut resources: BTreeMap<Tgi, Vec<u8>>,
) -> Option<u64> {
    let id = deck.id;
    let class = deck.class;
    // No installed deck or base floor product means the lot would be
    // missing a required layer. Leave the previous package untouched.
    resources.get(&oh_formats::lot::floors::floor_pattern_key(id))?;
    let routing = resources.get(&deck.routing_key())?.clone();
    if package
        .entries()
        .iter()
        .any(|e| e.has_stream() && resources.contains_key(&e.tgi))
    {
        return None;
    }
    // The manager list is the one intentional replacement. Publish it in
    // the same snapshot as the new lot and the new object manager.
    let (key, data) = edit_lot_manager(package, id, true).ok()?;
    resources.insert(key, data);
    let changed = resources.keys().copied().collect();
    let next = package
        .with_overlay(resources.into_iter().map(|(key, bytes)| (key, Some(bytes))))
        .ok()?;
    let kind = crate::save_handles::lot_kind(&next, id).ok()?;
    {
        let mut readers = READERS.lock().ok()?;
        let reader = readers
            .active
            .as_mut()
            .filter(|r| r.handle == owner && !r.lot_ids.contains(&id))?;
        scope::install_lot(package, next, &changed, || {
            reader.routing.as_mut()?.add_lot(&routing).ok()?;
            reader.lot_ids.insert(id);
            reader.lot_state.entry(id).or_default().kind = Some(kind);
            reader.refreshed_lots.insert(id, Some(true));
            reader.routes.invalidate_lot_layout();
            reader.terrain_surfaces = Default::default();
            reader.query_revision = reader.query_revision.wrapping_add(1);
            Some(())
        })?;
    }
    lot_event(15, id, 0);
    lot_event(13, id, 1);
    lot_event(16, id, class as i32);
    lot_event(70, id, 0);
    Some(id)
}

pub(crate) fn create(width: u32, depth: u32, class: u32, subtype: u32) -> u64 {
    install(width, depth, class, subtype).unwrap_or(0)
}

fn owned(key: Tgi) -> bool {
    // The library leaves the owners of platforms and pools behind, but a
    // deleted lot takes them along.
    let owners = lists_without_owners(key.instance);
    crate::download_content::lot_bin::lot_layer(key)
        || owners.iter().any(|(list, _)| *list == key)
        || matches!(
            key.type_id,
            types::LDES | types::LOT_LOCATION | types::LOT_OBJECTS | types::LOT_KEYS | 0xd84e_7fc4
                ..=0xd84e_7fc7
        )
}

/// Off every lot a Location names no point, floor or room.
fn leave_lots(reader: &mut Reader, guid: u64) {
    let outside = SavedPlacedLocation::outside(i32::MAX);
    reader.locations.insert(guid, outside);
    let object = reader.world.handle_for_guid(guid);
    let object = object.and_then(|handle| reader.world.get(handle));
    let Some((group, Some(mut own))) = object.map(|o| (o.group, o.location)) else {
        return;
    };
    super::super::clear_lot_place(&mut own);
    // Only a missing object has no placement to set.
    let _ = reader.world.set_placement(guid, group, own);
}

pub(in crate::saved_native_reader) fn retire(reader: &mut Reader, id: u64) {
    // Occupants and possessions in their inventory survive demolition.
    // Move any such survivors to the global manager in native roster order.
    for guid in lot_roster::contents(reader, id) {
        let global = reader.global_object_group;
        if let Some(dynamic) = reader.dynamic.get_mut(&guid) {
            reader.object_tuning.forget(guid);
            reader.manager_adds = reader.manager_adds.wrapping_add(1);
            dynamic.manager = Some(global);
            dynamic.manager_order = reader.manager_adds;
            reader.locations.moved(guid);
        } else {
            lot_roster::transfer_saved(reader, guid, global);
        }
        if reader.locations.get(&guid).is_some_and(|loc| loc.lot == id) {
            leave_lots(reader, guid);
        }
    }
    // A visiting Sim stays with the manager of her home.
    let visitors = reader
        .locations
        .iter()
        .filter(|(_, placed)| placed.lot == id);
    let mut visitors: Vec<_> = visitors.map(|(&guid, _)| guid).collect();
    visitors.sort_unstable();
    for guid in visitors {
        leave_lots(reader, guid);
    }
    reader.lot_ids.remove(&id);
    reader.lot_state.remove(&id);
    reader.refreshed_lots.remove(&id);
    reader.terrain_edits.remove(&id);
    reader.floor_features.get_mut().remove(&id);
    reader.terrain_surfaces = Default::default();
    reader.rug_order.forget_lot(id);
    reader.map_tag_lots.remove(&id);
    reader.lot_focus.forget(id);
    reader.discovery.forget_lot(id);
    reader.room_markers.remove_lot(id);
    reader.portal_edits.forget_lot(id);
    if let Some(routing) = reader.routing.as_mut() {
        routing.forget_lot(id);
        routing.dirty_lots.remove(&id);
    }
    reader.routes.invalidate_lot_layout();
    reader.query_revision = reader.query_revision.wrapping_add(1);
}

fn delete(id: u64, require_boat: bool) -> Option<()> {
    if id == 0 || id == u64::MAX {
        return None;
    }
    if require_boat && !super::kind(id, "World_DeleteHouseboatLotImpl", |kind| kind.houseboat)?? {
        return None;
    }
    let owner = {
        let readers = READERS.lock().ok()?;
        readers
            .active
            .as_ref()
            .filter(|r| r.lot_ids.contains(&id))?
            .handle
    };
    // Resolve the owner before changing the hull or contents. Managed
    // removal callbacks may publish another snapshot in the meantime.
    let before = scope::active_package().ok()??;
    let manager = edit_lot_manager(&before, id, false).ok()?;
    if require_boat {
        let parent = super::houseboat::parent(id);
        if parent != 0 {
            super::houseboat::bind(id, 0);
        }
        if super::super::rooms::demolition::clear_objects(id).is_err() {
            if parent != 0 {
                super::houseboat::bind(id, parent);
            }
            return None;
        }
    }
    let package = scope::active_package().ok()??;
    let (key, data) = if std::sync::Arc::ptr_eq(&before, &package) {
        manager
    } else {
        edit_lot_manager(&package, id, false).ok()?
    };
    let mut edits: BTreeMap<_, _> = package
        .entries()
        .iter()
        .filter(|e| e.has_stream() && e.tgi.instance == id && owned(e.tgi))
        .map(|e| (e.tgi, None))
        .collect();
    if edits.is_empty() {
        return None;
    }
    edits.insert(key, Some(data));
    let changed = edits.keys().copied().collect();
    let next = package.with_overlay(edits).ok()?;
    {
        let mut readers = READERS.lock().ok()?;
        let reader = readers
            .active
            .as_mut()
            .filter(|r| r.handle == owner && r.lot_ids.contains(&id))?;
        super::modes::discard(reader, id);
        scope::install_lot(&package, next, &changed, || {
            retire(reader, id);
            Some(())
        })?;
    }
    crate::display_levels::remove_lot(id);
    lot_event(14, id, 0);
    Some(())
}

/// Ordinary demolition calls this after clearing the lot. The houseboat
/// binding also validates the descriptor and clears contents itself.
pub(crate) fn remove(id: u64, require_boat: bool) -> bool {
    delete(id, require_boat).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deleted_lot_takes_its_lists_of_owners_along() {
        for (list, _) in lists_without_owners(12) {
            assert!(owned(list));
            assert!(!owned(Tgi { group: 1, ..list }));
        }
    }

    #[test]
    fn live_lots_replace_the_cached_search_without_losing_existing_managers() -> anyhow::Result<()>
    {
        use crate::{
            route_search::world::SavedSearchWorld,
            saved_native_reader::{SavedNativeReader, TEST_WORLD},
            saved_world_objects::placement_order,
            saved_world_routing::routing_fixture,
            script_events::take_lot_events,
        };
        use oh_dbpf::{Package, PackageWriter};
        use oh_world::native_objects::NativeObjects;
        use std::sync::Arc;

        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut writer = PackageWriter::new();
        let root = Tgi {
            type_id: 0x9062_0000,
            group: 1,
            instance: 1,
        };
        writer.add(root, &[2u32, 0].map(u32::to_le_bytes).concat(), false)?;
        let original = Arc::new(Package::from_bytes(writer.finish()?)?);
        let _scope = scope::mount_saved_world(original.clone(), None, None)?;
        let mut routing = routing_fixture(7, false);
        routing.extents = Some([0., 0., 16., 16.]);
        let mount = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            Vec::new(),
            2,
            Vec::new(),
            Default::default(),
            Some(routing),
        )?;
        let lookup = |x| {
            let package = scope::active_package().unwrap().unwrap();
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let world = SavedSearchWorld::for_lot_queries(
                reader,
                &package,
                &reader.routes.cache,
                &|_, _| None,
            )
            .unwrap();
            world.lot_containing(x, 2.).unwrap().map(|lot| lot.id)
        };
        assert_eq!(lookup(2.), None);
        let add = |id, x| {
            let plot = deck::Deck {
                id,
                origin: [x, 3., 0.],
                size: [4, 4],
                class: 0,
                subtype: 0,
            };
            let entries = plot.ground_resources(0., &[0.; 25]);
            let package = scope::active_package().unwrap().unwrap();
            publish(&package, mount.handle(), plot, entries)
        };
        take_lot_events();
        assert_eq!(add(71, 0.), Some(71));
        // The bounds come first: the scripts do not know the lot yet.
        assert_eq!(
            take_lot_events(),
            [(15, 71, 0), (13, 71, 1), (16, 71, 0), (70, 71, 0)]
        );
        assert_eq!(lookup(2.), Some(71));
        assert_eq!(add(72, 8.), Some(72));
        assert_eq!(lookup(10.), Some(72));
        let occupied = scope::active_package()?.unwrap();
        assert_eq!(placement_order(&occupied)?, [71, 72]);
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .routing
            .as_mut()
            .unwrap()
            .dirty_lots
            .insert(71);
        #[cfg(native_stubs)]
        let item = {
            use super::super::super as reader;
            use reader::location_events::{self, tests::listen, tests::seen};
            let catalog = Tgi {
                type_id: types::OBJD,
                group: 0,
                instance: 5,
            };
            let appearance =
                oh_world::native_objects::appearance::Appearance::from_catalog(false, false);
            let item = |lot| {
                let item = reader::stage_object(catalog, None, None, None, true, appearance)?;
                let script = reader::CreatedScript {
                    class_name: "Sample".into(),
                    allow_catalog_class_update: false,
                };
                reader::stage_script(item, script)?;
                assert!(reader::publish_object(item));
                reader::move_object_to_manager(item.guid, lot);
                anyhow::Ok(item.guid)
            };
            let bulldozed = item(72)?;
            let item = item(71)?;
            location_events::start(READERS.lock().unwrap().active.as_mut().unwrap());
            listen();
            reader::rooms::demolition::bulldoze(72, false, false);
            assert_eq!(seen(), [(19, bulldozed, 72)]);
            assert_eq!(reader::object_is_valid(bulldozed), 0);
            assert_eq!(reader::object_is_valid(item), 1);
            item
        };
        assert!(remove(71, false));
        #[cfg(native_stubs)]
        {
            // The item survives in the global manager and leaves its lot.
            use super::super::super::location_events::{drain, tests::seen};
            drain();
            assert_eq!(seen(), [(17, item, 0)]);
        }
        assert_eq!(lookup(2.), None);
        assert_eq!(lookup(10.), Some(72));
        assert_eq!(placement_order(&scope::active_package()?.unwrap())?, [72]);
        assert_eq!(placement_order(&occupied)?, [71, 72]);
        assert!(placement_order(&original)?.is_empty());
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        assert!(!reader.routing.as_ref().unwrap().dirty_lots.contains(&71));
        assert!(reader.routes.layout_changed);
        Ok(())
    }

    #[test]
    fn signed_dimensions_and_free_frames() {
        assert_eq!(dimensions(u32::MAX, 65), [4, 64]);
        let bounds = [0., 0., 152., 256.];
        let deck = deck::Deck {
            id: 7,
            origin: [8., 13., 264.],
            size: [6, 10],
            class: 0,
            subtype: 0,
        };
        let resources = deck.resources();
        let place = oh_formats::lot_routing::parse(&resources[&deck.routing_key()])
            .unwrap()
            .placement();
        assert_eq!(free_frame(bounds, Some(10.), true, &[]), Some(deck.origin));
        assert_eq!(
            free_frame(bounds, Some(10.), true, &[place]),
            Some([80., 13., 264.])
        );
        assert_eq!(
            free_frame([0., 0., 80., 256.], Some(10.), false, &[place]),
            None
        );
        assert_eq!(
            free_frame([0., 0., 80., 256.], Some(10.), true, &[place]),
            Some([8., 13., 336.])
        );
    }
}
