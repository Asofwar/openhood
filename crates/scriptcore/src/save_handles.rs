//! Retains the explicitly selected slot until the compatibility probe releases it.

use std::{
    collections::HashMap,
    io::{self, Write},
    path::Path,
    sync::Mutex,
};

use anyhow::{anyhow, ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{lot, save_objects, types};
use oh_world::native_objects::{
    NativeGroupFrame, NativeObjectState, NativeObjects, NativeParent, NativeTransform,
};

use crate::{
    resources, save_resource_scope,
    save_slot::IndexedSaveSlot,
    save_stream::SaveStream,
    save_stream_bridge,
    saved_lot_groups::{self, SavedLotBinding},
    saved_native_payloads,
    saved_native_reader::SavedNativeReader,
    saved_world_objects::{self, SavedWorldObjects},
    saved_world_routing::SavedWorldRouting,
    world_load::index_lots,
};

pub(crate) fn configured_slot_matches(name: &std::ffi::OsStr) -> bool {
    std::env::var_os("OPENHOOD_BOOT_SAVE").is_some_and(|path| !path.is_empty() && path == name)
}

struct SaveHandles {
    last_id: u32,
    selected: Option<(u32, IndexedSaveSlot)>,
}

static SAVES: Mutex<SaveHandles> = Mutex::new(SaveHandles {
    last_id: 0,
    selected: None,
});

pub(crate) fn create(id: Option<&std::ffi::OsStr>) -> u32 {
    if !id.is_some_and(configured_slot_matches) {
        return 0;
    }
    let Some(path) = std::env::var_os("OPENHOOD_BOOT_SAVE") else {
        return 0;
    };
    let Ok(mut saves) = SAVES.lock() else {
        return 0;
    };
    if saves.selected.is_some() {
        return 0;
    }
    let Some(next_id) = saves.last_id.checked_add(1) else {
        return 0;
    };
    let slot = match IndexedSaveSlot::open(Path::new(&path)) {
        Ok(slot) => slot,
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot index the selected save slot: {error:#}"
            );
            return 0;
        }
    };
    let Ok(lots) = index_lots(slot.active_world()) else {
        let _ = writeln!(
            io::stderr().lock(),
            "Cannot parse lot descriptions in the selected save world."
        );
        return 0;
    };
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tIndexed local save ({} world containers, {} DBPF containers, {} entries; selected world: {} lot locations, {} lot descriptions)",
        slot.world_count(),
        slot.package_count(),
        slot.entry_count(),
        lots.lot_locations,
        lots.lot_descriptions
    );
    saves.last_id = next_id;
    saves.selected = Some((next_id, slot));
    next_id
}

pub(crate) fn release(id: u32) -> i8 {
    let Ok(mut saves) = SAVES.lock() else {
        return 0;
    };
    if !matches!(&saves.selected, Some((active, _)) if *active == id) {
        return 0;
    }
    saves.selected = None;
    1
}

pub(crate) fn load(id: u32) -> i8 {
    if let Err(error) = read_saved_objects(id) {
        let _ = writeln!(
            io::stderr().lock(),
            "Could not restore the selected save: {error:#}"
        );
    }
    // A scoped managed load still needs an active-world owner and simulation loop.
    0
}

fn read_saved_objects(id: u32) -> Result<()> {
    let saves = SAVES
        .lock()
        .map_err(|_| anyhow!("save lock was poisoned"))?;
    let (_, slot) = saves
        .selected
        .as_ref()
        .filter(|(active, _)| *active == id)
        .context("invalid selected save handle")?;
    let household = slot
        .active_household()
        .context("read active household metadata")?;
    let lot_key = slot
        .active_lot_key(household.lot_id)
        .filter(|_| household.household_id != 0 && household.lot_id != 0)
        .context("no active household or matching active lot")?;
    let package = slot.active_world_package();
    let objects = slot.active_world_objects()?;
    let graph = save_objects::parse(&objects).context("index saved script objects")?;
    let saved_household = save_objects::household::read_active_household(&graph, household)
        .context("match active household in saved script objects")?;
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tMatched active household in saved script object graph ({} records, {} classes, {} resource keys, {} members)",
        graph.record_count(),
        graph.class_count(),
        graph.resource_key_count(),
        saved_household.member_ids.len(),
    );
    let native_reader = match saved_world_objects::parse(&package, &graph)
        .and_then(|saved| stage_native_world(saved, slot, &graph))
    {
        Ok(reader) => Some(reader),
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Could not stage saved native objects: {error:#}"
            );
            None
        }
    };
    let stream = SaveStream::open(objects.into_owned())
        .map_err(|status| anyhow!("could not open the saved object stream ({status})"))?;
    save_resource_scope::with_saved_world(package, || {
        resources::read_saved_lot(lot_key).context("read active lot from the mounted save")?;
        // The stream and mount retain their data throughout managed reentry.
        drop(saves);
        let status = save_stream_bridge::read_objects(
            &stream,
            native_reader.as_ref(),
            household,
            &saved_household,
        )?;
        let reader = native_reader.context("selected save has no staged native reader")?;
        let resolved = reader.resolved_counts()?;
        if !resolved.is_empty() {
            let rendered = resolved
                .iter()
                .map(|(type_id, count)| format!("{type_id:08X}={count}"))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(
                io::stdout().lock(),
                "BOOT_STAGE\tRestored scoped native handles ({rendered})"
            );
        }
        let unresolved = reader.unresolved()?;
        ensure!(
            unresolved.is_empty(),
            "unresolved native payload references during managed load ({} missing, unrestored by type: {})",
            unresolved.missing,
            unresolved
                .unrestored
                .iter()
                .map(|(type_id, count)| format!("{type_id:08X}={count}"))
                .collect::<Vec<_>>()
                .join(", "),
        );
        let unsupported = reader.unsupported_calls()?;
        ensure!(
            unsupported.is_empty(),
            "managed save load requested unsupported native operations ({})",
            unsupported
                .iter()
                .map(|(entry_point, count)| format!("{entry_point}={count}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        ensure!(status == 2, "managed object post-load did not finish");
        let _ = writeln!(
            io::stdout().lock(),
            "BOOT_STAGE\tCompleted saved object post-load with {} staged entities and {} script proxies",
            reader.object_count(), reader.bindings().len()
        );
        anyhow::bail!("saved world requires task restoration and scene activation")
    })
}

type StaticSlotMatrix = ((u64, u32), [[f32; 4]; 3]);

fn saved_static_slots(saved: &SavedWorldObjects) -> Vec<StaticSlotMatrix> {
    let slot_resources: HashMap<u64, Tgi> = saved
        .objects
        .iter()
        .filter_map(|object| {
            let key = object.slots?;
            (key.type_id == lot::RSLT_TYPE).then_some((object.guid, key))
        })
        .collect();
    let attached: std::collections::BTreeSet<_> = saved
        .objects
        .iter()
        .filter_map(|object| object.transform.as_ref()?.parent.as_ref())
        .filter(|parent| parent.flags == [1, 0])
        .map(|parent| (parent.object_id, parent.slot_hash))
        .collect();
    let mut by_resource = HashMap::<Tgi, Option<Vec<lot::RoutingSlot>>>::new();
    attached
        .into_iter()
        .filter_map(|pair @ (parent, name)| {
            let key = *slot_resources.get(&parent)?;
            let rows =
                by_resource
                    .entry(key)
                    .or_insert_with(|| {
                        match save_resource_scope::with_resource(&key, |bytes| {
                            Ok(lot::parse_routing_slots(bytes)?)
                        }) {
                            Ok(Some(rows)) => Some(rows),
                            Ok(None) => resources::read_installed_resource(key)
                                .ok()
                                .and_then(|bytes| lot::parse_routing_slots(&bytes).ok()),
                            Err(_) => None,
                        }
                    });
            let mut matches = rows.as_ref()?.iter().filter(|row| row.name_hash == name);
            let row = matches.next()?;
            // Floor-adjusted routing slots require the live level geometry.
            (matches.next().is_none() && row.flags & 0x0080_0000 == 0).then_some((pair, row.matrix))
        })
        .collect()
}

fn stage_native_world(
    saved: SavedWorldObjects,
    slot: &IndexedSaveSlot,
    graph: &save_objects::SavedObjects<'_>,
) -> Result<SavedNativeReader> {
    let mut lot_ids = std::collections::BTreeSet::new();
    let mut saved_lots = Vec::new();
    let mut lot_frames = HashMap::new();
    for entry in slot
        .active_world()
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LDES)
    {
        let id = entry.tgi.instance;
        ensure!(
            id != 0 && id != u64::MAX && lot_ids.insert(id),
            "invalid or duplicate saved lot ID"
        );
        let frame = slot.active_world().read(entry).ok().and_then(|bytes| {
            let description = lot::parse_description(&bytes).ok()?;
            let frame = NativeGroupFrame {
                origin: description.origin,
                heading: description.heading,
            };
            frame
                .origin
                .into_iter()
                .chain([frame.heading])
                .all(f32::is_finite)
                .then_some(frame)
        });
        lot_frames.insert(id, frame);
        // The explicit save path uses the stock normal startup mode, in which lots are editable.
        saved_lots.push(SavedLotBinding {
            id,
            editable: 1,
            reserved: 0,
        });
    }
    let global_object_group = saved_lot_groups::global_group(
        graph,
        saved
            .groups
            .iter()
            .map(|group| (group.key.instance, group.data_record)),
        &lot_ids,
    )?;
    let groups: HashMap<_, _> = saved
        .groups
        .iter()
        .map(|group| (group.key.instance, (group.origin, group.heading)))
        .collect();
    let objects = saved
        .objects
        .iter()
        .map(|object| {
            let &(group_origin, group_heading) = groups
                .get(&object.group_id)
                .context("saved object group frame is unavailable")?;
            let destination_frame = match lot_frames.get(&object.group_id) {
                Some(frame) => *frame,
                None if group_origin == [0.0; 3] && group_heading == 0.0 => {
                    Some(NativeGroupFrame::default())
                }
                None => None,
            };
            Ok(NativeObjectState {
                guid: object.guid,
                group: object.group_id,
                group_origin,
                group_heading,
                destination_frame,
                spatial: object.spatial,
                sacs: object.sacs,
                catalog: object.catalog,
                preset: object.preset,
                visual: object.visual,
                managed_record: object.script.map(|script| script.managed_record),
                location: object.location,
                transform: object.transform.as_ref().map(|transform| NativeTransform {
                    position: transform.position,
                    rotation: transform.rotation,
                    parent: transform.parent.as_ref().map(|parent| NativeParent {
                        guid: parent.object_id,
                        slot_hash: parent.slot_hash,
                        flags: parent.flags,
                    }),
                }),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let slots = saved_static_slots(&saved);
    let world = NativeObjects::from_saved_with_slots(objects, slots)?;
    let restored_attachments = world
        .iter()
        .filter(|object| {
            object
                .transform
                .is_some_and(|transform| transform.parent.is_some())
        })
        .filter(|object| world.world_pose(object.guid).is_some())
        .count();
    if restored_attachments != 0 {
        let _ = writeln!(
            io::stdout().lock(),
            "BOOT_STAGE\tRestored saved static attachments ({restored_attachments})"
        );
    }
    let native_payloads = slot.active_world_native_payloads()?;
    let routing = native_payloads
        .as_ref()
        .and_then(|_| match SavedWorldRouting::open(slot) {
            Ok(routing) => Some(routing),
            Err(error) => {
                let _ = writeln!(
                    io::stderr().lock(),
                    "Saved world routing unavailable: {error:#}"
                );
                None
            }
        });
    if let Some(routing) = &routing {
        let _ = writeln!(
            io::stdout().lock(),
            "BOOT_STAGE\tDecoded saved world routing resources ({} vertices, {:?} mask, {:?} heights, {} lots)",
            routing.graph.nodes.len(),
            routing.bounds.dimensions(),
            routing.heightmap.dimensions(),
            routing.lots.len(),
        );
    }
    let payloads = native_payloads
        .as_deref()
        .map(|bytes| saved_native_payloads::stage(bytes, &world))
        .transpose()?
        .unwrap_or_default();
    let handles = SavedNativeReader::mount(
        world,
        saved.script_bindings(),
        payloads,
        global_object_group,
        saved_lots,
        routing,
    )?;
    let _ = writeln!(
        io::stdout().lock(),
        "BOOT_STAGE\tStaged saved native world ({} groups, {} objects, {} script bindings)",
        groups.len(),
        saved.objects.len(),
        handles.bindings().len()
    );
    Ok(handles)
}
