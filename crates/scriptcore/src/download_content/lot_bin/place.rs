//! Restore the content directory first, then stage the native objects.
//! The managed script receives the remapped IDs in original index order.
use super::{
    bins, bins::Entries, fit::Fit, header, key, objects, snapshot, store, Block, Directory, HEADER,
    KEYS, OBJECTS, SCRIPT,
};
use crate::{
    download_content::{source::Reader, streams::Transfer},
    route_search::height::foundation::deck_bytes,
    save_resource_scope as scope,
    saved_native_reader::{inventory as native, rug_order},
};
use oh_dbpf::{Package, Tgi};
use oh_formats::lot::{
    floors::{deck_foundation_key, height_grid_key},
    managers::{place_chimneys, place_rugs, CHIMNEYS_TYPE, RUGS_TYPE},
    move_modular_stairs, parse_description, Description, MODULAR_STAIRS_TYPE,
};
use std::{borrow::Cow, collections::BTreeMap, ffi::c_void};

/// New layers of a lot; `None` takes a layer away.
type Layers = BTreeMap<Tgi, Option<Vec<u8>>>;

fn read(package: &Package, key: Tgi) -> Option<Vec<u8>> {
    let entry = package
        .entries()
        .iter()
        .find(|e| e.tgi == key && e.has_stream())?;
    Some(package.read(entry).ok()?.into_owned())
}

/// The decks of the building with one layer for each of its levels. The lot
/// takes a header of the newest version, and its readers expect this order.
/// A damaged layer stays as it is for them to refuse by name.
fn decks<'a>(from: &Description<'_>, bytes: &'a [u8]) -> Cow<'a, [u8]> {
    deck_bytes(
        bytes.into(),
        from.dimensions,
        from.level_range,
        from.version,
    )
    .unwrap_or(Cow::Borrowed(bytes))
}

/// The layers of the content `id` in the frame of the target `lot`. Those of
/// the old building go away.
fn layers(
    package: &Package,
    saved: &Entries,
    id: u64,
    lot: u64,
    [src, dst]: [&[u8]; 2],
    [turn, position]: [u16; 2],
) -> Option<(Fit, Layers)> {
    let from = parse_description(src).ok()?;
    let to = parse_description(dst).ok()?;
    let fit = Fit::choose(
        &from,
        &to,
        saved.get(&height_grid_key(id))?,
        &read(package, height_grid_key(lot))?,
        turn,
        position,
    )?;
    let mut edits = BTreeMap::new();
    for e in package
        .entries()
        .iter()
        .filter(|e| e.tgi.instance == lot && store::layer(e.tgi))
    {
        edits.insert(e.tgi, None);
    }
    edits.insert(key(HEADER, lot), Some(header::placed(src, dst)?));
    for (&k, bytes) in saved {
        if k.instance != id || !store::layer(k) {
            continue;
        }
        let target = Tgi { instance: lot, ..k };
        let old = if k == height_grid_key(id) || k == oh_formats::lot::floors::terrain_grid_key(id)
        {
            read(package, target)
        } else {
            None
        };
        let bytes = match k == deck_foundation_key(id) {
            true => decks(&from, bytes),
            false => Cow::Borrowed(&bytes[..]),
        };
        let out = fit.layer(
            k,
            &bytes,
            old.as_deref(),
            [from.level_range[0], to.level_range[0]],
        )?;
        edits.insert(target, Some(out));
    }
    let owners = native::lists_without_owners(lot);
    edits.extend(owners.map(|(list, bytes)| (list, Some(bytes))));
    Some((fit, edits))
}

/// The stairs of the building name their objects, which have new numbers here.
/// A layer that cannot be rewritten stays as the library holds it, and a trace
/// line names the reason: the rest of the lot does not depend on it.
fn name_stairs(edits: &mut Layers, lot: u64, fit: &Fit, saved: &[u64], created: &[u64]) -> bool {
    let Some(Some(stairs)) = edits.get_mut(&key(MODULAR_STAIRS_TYPE, lot)) else {
        return true;
    };
    let owner = |id| saved.iter().position(|&old| old == id).map(|i| created[i]);
    match move_modular_stairs(stairs, owner, |point| fit.point(point)) {
        Ok(moved) => {
            *stairs = moved;
            true
        }
        Err(error) => {
            eprintln!("LOT_FAIL check=stairs lot={lot:016X}: {error}");
            false
        }
    }
}

/// The chimneys name their objects by the place in the list of the library lot,
/// whose order `created` has.
fn name_chimneys(edits: &mut Layers, lot: u64, created: &[u64]) -> bool {
    let Some(Some(chimneys)) = edits.get_mut(&key(CHIMNEYS_TYPE, lot)) else {
        return true;
    };
    match place_chimneys(chimneys, created) {
        Ok(placed) => {
            *chimneys = placed;
            true
        }
        Err(error) => {
            eprintln!("LOT_FAIL check=chimneys lot={lot:016X}: {error}");
            false
        }
    }
}

/// The rugs name their objects as the chimneys do. Without a readable list the
/// rugs are laid in the order in which they come.
fn name_rugs(edits: &mut Layers, lot: u64, fit: &Fit, created: &[u64]) {
    let Some(rugs) = edits.get_mut(&key(RUGS_TYPE, lot)) else {
        return;
    };
    let turn = |[x, z, end_x, end_z]: [u8; 4]| {
        let [a, b] = [[x, z], [end_x, end_z]].map(|point| fit.point(point.map(f32::from)));
        let [low, high] = [f32::min, f32::max].map(|pick| [pick(a[0], b[0]), pick(a[1], b[1])]);
        [low[0], low[1], high[0], high[1]].map(|v| v as u8)
    };
    let placed = |bytes: &mut Vec<u8>| place_rugs(bytes, created, turn);
    *rugs = match rugs.as_mut().map(placed).transpose() {
        Ok(rugs) => rugs,
        Err(error) => {
            eprintln!("LOT_FAIL check=rugs lot={lot:016X}: {error}");
            None
        }
    };
}

pub(in crate::download_content) fn restore(
    id: u64,
    lot: u64,
    turn: u16,
    position: u16,
    publish: impl FnOnce(&Transfer) -> Option<()>,
) -> Option<u16> {
    let package = scope::active_package().ok()??;
    let saved = snapshot(id, id)?;
    let lookup = |ty| saved.get(&key(ty, id)).map(|bytes| bytes.as_ref());
    let src = lookup(HEADER)?;
    let dst = read(&package, key(HEADER, lot))?;
    let (fit, mut edits) = layers(&package, &saved, id, lot, [src, &dst], [turn, position])?;
    let (from, to) = (parse_description(src).ok()?, parse_description(&dst).ok()?);
    let changed = edits.keys().copied().collect();
    let script = Block::read(lookup(SCRIPT)?, false)?;
    let native_block = Block::read(lookup(OBJECTS)?, true)?;
    let mut list = Reader(lookup(store::IDS)?);
    let count = list.u32()? as usize;
    let mut transfer = Transfer {
        keys: native_block.global,
        ids: list.ids(count)?,
        script: script.bytes.to_vec(),
    };
    let directory = Directory::read(lookup(KEYS)?)?;
    let refs = directory
        .owned()
        .chain(native_block.local.iter().copied())
        .chain(script.global.iter().copied().filter(objects::local_key))
        .collect::<Vec<_>>();
    bins::acquire(&package, &refs)?;
    let saved_ids = transfer.ids.clone();
    let created = objects::restore_at(
        &package,
        native_block.bytes,
        &mut transfer,
        &native_block.local,
        |item| fit.transform(&from, &to, item),
    )?;
    transfer.keys = script.global;
    name_stairs(&mut edits, lot, &fit, &saved_ids, &transfer.ids);
    name_chimneys(&mut edits, lot, &transfer.ids);
    name_rugs(&mut edits, lot, &fit, &transfer.ids);
    let Ok(next) = package.with_overlay(edits) else {
        objects::cancel(created);
        return None;
    };
    if native::register_lot(lot, &created).is_none()
        || scope::install_lot(&package, next, &changed, || publish(&transfer)).is_none()
    {
        objects::cancel(created);
        return None;
    }
    rug_order::reload(lot);
    native::finish_lot(lot, &created);
    Some(fit.turn)
}

/// # Safety
/// Rotation and alignment are two borrowed ushort references. The three
/// outputs are supplied by the managed content-array adapter.
pub(crate) unsafe fn place(
    id: u64,
    lot: u64,
    turn: *mut c_void,
    position: *mut c_void,
    keys: *mut c_void,
    ids: *mut c_void,
    script: *mut c_void,
) -> i8 {
    if turn.is_null() || position.is_null() || keys.is_null() || ids.is_null() || script.is_null() {
        return 0;
    }
    // SAFETY: The managed locals remain pinned until this call returns.
    let (angle, align) = unsafe {
        (
            turn.cast::<u16>().read_unaligned(),
            position.cast::<u16>().read_unaligned(),
        )
    };
    let Some(chosen) = restore(id, lot, angle, align, |data| {
        // SAFETY: The three out locals are distinct and live for this call.
        unsafe { data.publish(keys, ids, script) }
    }) else {
        return 0;
    };
    // SAFETY: Writable ref parameter as described above.
    unsafe { turn.cast::<u16>().write_unaligned(chosen) };
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::world_lot::{tests::lot_package, LotView};
    use anyhow::{ensure, Context, Result};
    use std::path::{Path, PathBuf};

    /// The rows name objects of the world that the lot came from.
    #[test]
    fn the_lists_of_owners_come_without_their_rows() -> Result<()> {
        use oh_formats::lot::managers::{PLATFORMS_TYPE, POOLS_TYPE};
        let lists = [(PLATFORMS_TYPE, 1_u32), (POOLS_TYPE, 7)];
        let rows = lists.map(|(list, version)| {
            let mut bytes = [version, 1].map(u32::to_le_bytes).concat();
            bytes.extend([1; 14]);
            (key(list, 0x77), Some(bytes))
        });
        let package = lot_package(0., [0, 0]).with_overlay(rows)?;
        let saved: Entries = package
            .entries()
            .iter()
            .map(|entry| Ok((entry.tgi, package.read(entry)?.into_owned().into())))
            .collect::<Result<_>>()?;
        // The fixture ends before the fields that only the header needs.
        let header = &[&saved[&key(HEADER, 0x77)][..], &[0; 16]].concat();
        let placed = layers(&package, &saved, 0x77, 0x77, [header, header], [0, 0]);
        let (_, edits) = placed.context("no fit")?;
        for (list, version) in lists {
            let bytes = edits[&key(list, 0x77)].as_deref();
            assert_eq!(bytes, Some(&version.to_le_bytes()[..]));
        }
        Ok(())
    }

    #[test]
    fn stairs_that_cannot_be_rewritten_stay_as_the_library_holds_them() {
        let fit = Fit::new([20, 30], [20, 30], 2, 4).unwrap();
        let stairs = |orientation: u32| {
            let mut bytes: Vec<_> = [4u32, 1, 21].map(u32::to_le_bytes).concat();
            bytes.extend([7; 2]);
            bytes.extend(123u64.to_le_bytes());
            bytes.extend(orientation.to_le_bytes());
            // Two ends, no railing and no state.
            bytes.extend([0; 32]);
            bytes
        };
        let layer = key(MODULAR_STAIRS_TYPE, 5);
        let named = |bytes: Vec<u8>, saved| {
            let mut edits = BTreeMap::from([(layer, Some(bytes))]);
            let named = name_stairs(&mut edits, 5, &fit, &[saved], &[900]);
            (named, edits.remove(&layer).flatten().unwrap())
        };
        let (moved, bytes) = named(stairs(0), 123);
        assert!(moved);
        assert_eq!(bytes[14..22], 900u64.to_le_bytes());
        // An object the lot does not list, and a diagonal flight.
        assert_eq!(named(stairs(0), 124), (false, stairs(0)));
        assert_eq!(named(stairs(1), 123), (false, stairs(1)));
        let unknown = vec![99, 0, 0, 0];
        assert_eq!(named(unknown.clone(), 123), (false, unknown));
    }

    #[test]
    fn the_decks_of_an_old_house_get_a_layer_for_each_level() -> Result<()> {
        let package = lot_package(0., [0, 0]);
        let header = read(&package, key(HEADER, 0x77)).context("header")?;
        let mut from = parse_description(&header)?;
        assert_eq!(from.level_range, [0, 1]);
        let layers = |count: u32| {
            let mut bytes = [1, 2, 2, count].map(u32::to_le_bytes).concat();
            bytes.resize(16 + count as usize * 64, 0xff);
            bytes
        };
        // An old lot can keep more layers than it has levels.
        from.version = 32;
        assert_eq!(decks(&from, &layers(3))[..], layers(2)[..]);
        assert_eq!(decks(&from, &layers(1))[..], layers(1)[..], "damaged");
        from.version = 69;
        assert_eq!(decks(&from, &layers(2))[..], layers(2)[..]);
        Ok(())
    }

    /// Every lot of the installed library on the first lots of a town that are
    /// large enough: the floors of the new building must be readable there and
    /// its objects must stand on that lot.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR"]
    fn a_library_lot_stands_whole_on_a_lot_of_an_installed_world() -> Result<()> {
        let root = PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("game")?);
        // The lots of the second town have the platform rooms that an old house lacks.
        for town in [
            "GameData/Shared/NonPackaged/Worlds/Sunset Valley.world",
            "EP3/GameData/Shared/NonPackaged/Worlds/Bridgeport.world",
        ] {
            whole_library_lots(&root, &root.join(town))?;
        }
        Ok(())
    }

    fn whole_library_lots(root: &Path, world: &Path) -> Result<()> {
        let package = Package::open(world)?;
        let lots: Vec<_> = package
            .entries()
            .iter()
            .filter(|e| e.tgi.type_id == HEADER && e.has_stream())
            .map(|e| e.tgi.instance)
            .collect();
        ensure!(!lots.is_empty(), "no lots");
        let (mut placed, mut chimneys, mut broken) = (0, 0, Vec::new());
        for pack in ["", "EP2", "EP3", "EP5", "EP6"] {
            let folder = root.join(pack).join("GameData/Shared/NonPackaged/Library");
            for file in std::fs::read_dir(folder)? {
                let path = file?.path();
                let Ok(library) = Package::open(&path) else {
                    continue;
                };
                let Some(id) = library.entries().iter().find(|e| e.tgi.type_id == HEADER) else {
                    continue;
                };
                let id = id.tgi.instance;
                let mut saved = Entries::new();
                for entry in library.entries().iter().filter(|e| e.tgi.instance == id) {
                    saved.insert(entry.tgi, library.read(entry)?.into_owned().into());
                }
                let src = saved[&key(HEADER, id)].clone();
                let from = parse_description(&src)?;
                // The fullest lot loses the most layers to the new building.
                let fitting = lots.iter().filter_map(|&lot| {
                    let dst = read(&package, key(HEADER, lot))?;
                    let fits = parse_description(&dst).ok()?.dimensions == from.dimensions;
                    fits.then_some((lot, dst))
                });
                let target = fitting.max_by_key(|(lot, _)| {
                    let entries = package.entries().iter();
                    entries.filter(|e| e.tgi.instance == *lot).count()
                });
                let Some((lot, dst)) = target else { continue };
                let name = format!("{} v{} on {lot:016X}", path.display(), from.version);
                let Some((fit, edits)) = layers(&package, &saved, id, lot, [&src, &dst], [4, 4])
                else {
                    broken.push(format!("{name}: no fit"));
                    continue;
                };
                placed += 1;
                let native = Block::read(&saved[&key(OBJECTS, id)], true).context("objects")?;
                let mut list = Reader(&saved[&key(store::IDS, id)]);
                let count = list.u32().context("count")? as usize;
                let transfer = Transfer {
                    keys: native.global,
                    ids: list.ids(count).context("ids")?,
                    ..Default::default()
                };
                let next_chimneys = edits.get(&key(CHIMNEYS_TYPE, lot)).cloned().flatten();
                let next_stairs = edits.get(&key(MODULAR_STAIRS_TYPE, lot)).cloned().flatten();
                let next = package.with_overlay(edits)?;
                let view = LotView::read(&next, lot).context("lot view")?;
                let to = parse_description(&dst)?;
                let ids: Vec<_> = (1..=transfer.ids.len() as u64).collect();
                let mut edits =
                    BTreeMap::from([(key(MODULAR_STAIRS_TYPE, lot), next_stairs.clone())]);
                edits.insert(key(CHIMNEYS_TYPE, lot), next_chimneys);
                if !name_stairs(&mut edits, lot, &fit, &transfer.ids, &ids) {
                    broken.push(format!("{name}: stairs without an object"));
                }
                if !name_chimneys(&mut edits, lot, &ids) {
                    broken.push(format!("{name}: chimneys that cannot be read"));
                }
                if let Some(Some(list)) = edits.get(&key(CHIMNEYS_TYPE, lot)) {
                    let stacks = oh_formats::lot::managers::chimney_stacks(list)?;
                    chimneys += stacks.iter().filter(|stack| !stack.is_empty()).count();
                }
                let mut outside = 0;
                for mut state in objects::states(native.bytes, &transfer, &native.local) {
                    let root = (state.pose)
                        .filter(|pose| pose.parent.is_none() && pose.position != [-20_000.; 3]);
                    fit.transform(&from, &to, &mut state);
                    // An object that stands nowhere waits far off the world.
                    let root = root.and(state.pose);
                    let plants = state.extra.plants.iter().map(|(matrix, _)| {
                        let [x, y, z, _] = matrix[3];
                        [x, y, z]
                    });
                    for position in plants.chain(root.map(|pose| pose.position)) {
                        let point = view.local(position);
                        let inside =
                            |value: f32, size: u32| (-0.1..=size as f32 + 0.1).contains(&value);
                        outside += usize::from(
                            !inside(point.x, to.dimensions[0])
                                || !inside(point.z, to.dimensions[1]),
                        );
                    }
                }
                if outside > 0 {
                    broken.push(format!("{name}: {outside} objects outside the lot"));
                }
                let mut point = view.local(parse_description(&dst)?.origin);
                (point.x, point.z) = (2.5, 2.5);
                point.y = 1000.;
                if view.floor_level_checked(point, true).is_err() {
                    let size = view.floor_grid().map(|g| g.dimensions());
                    broken.push(format!(
                        "{name}: {:?} {:?} grid {size:?} water {:?}",
                        from.dimensions,
                        view.level_range(),
                        view.water_at(point),
                    ));
                }
                // What the sight, the rain and the map ask of a building.
                let next = std::sync::Arc::new(next);
                let building = || -> Result<()> {
                    let read = crate::save_handles::puddle_lot(next.clone(), lot, None)?;
                    let floors = read.context("a houseboat")?;
                    floors.building_surfaces(&mut Default::default(), true)?;
                    floors.wall_graph_edges()?;
                    crate::save_handles::room_at_lot_tile(&next, lot, [1, 1], 0, 3)?;
                    let [x, _, z] = parse_description(&dst)?.origin;
                    crate::save_handles::lot_surface(&*next, lot, [x, z], &mut |_| Ok(None))?;
                    Ok(())
                };
                if let Err(error) = building() {
                    broken.push(format!("{name}: {error:#}"));
                }
            }
        }
        assert!(placed > 0 && chimneys > 0);
        assert!(broken.is_empty(), "{placed} placed\n{}", broken.join("\n"));
        Ok(())
    }
}
