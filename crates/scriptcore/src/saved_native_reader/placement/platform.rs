//! World_IsOnPlatformImpl uses the foundation under the point at floor level.

use super::Unsupported;
use crate::route_search::world::SavedSearchWorld;

fn query(world: &SavedSearchWorld<'_>, position: [f32; 3]) -> Result<bool, Unsupported> {
    let Some(lot) = world.lot_containing(position[0], position[2])? else {
        return Ok(false);
    };
    let local = lot.local(position);
    let level = lot.floor_level(local)?;
    lot.deck.fountain([local.x, local.z], level)
}

#[cfg(native_stubs)]
fn mounted(position: [f32; 3]) -> Result<bool, Unsupported> {
    use crate::saved_native_reader::{ground_height, READERS};

    let Some(package) = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?
    else {
        return Ok(false);
    };
    let readers = READERS.lock().map_err(|_| Unsupported)?;
    let Some(reader) = readers.active.as_ref() else {
        return Ok(false);
    };
    let ground = |x, z| ground_height(reader, &package, x, z);
    let world = SavedSearchWorld::for_lot_queries(reader, &package, &reader.routes.cache, &ground)
        .ok_or(Unsupported)?;
    query(&world, position)
}

#[cfg(native_stubs)]
pub(crate) fn is_on_platform(position: [f32; 3]) -> i8 {
    match mounted(position) {
        Ok(answer) => i8::from(answer),
        Err(Unsupported) => {
            crate::saved_native_reader::record_unimplemented("World_IsOnPlatformImpl");
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::world_lot::tests::lot_package;
    use oh_dbpf::{Package, PackageWriter};
    use oh_formats::lot::floors::deck_foundation_key;
    use oh_world::native_objects::NativeObjects;

    const LOT: u64 = 0x77;

    fn with_deck(bytes: &[u8]) -> Package {
        let base = lot_package(0., [3, 3]);
        let mut writer = PackageWriter::new();
        for entry in base.entries() {
            writer
                .add(entry.tgi, &base.read(entry).unwrap(), false)
                .unwrap();
        }
        writer.add(deck_foundation_key(LOT), bytes, false).unwrap();
        Package::from_bytes(writer.finish().unwrap()).unwrap()
    }

    fn sample(package: &Package, position: [f32; 3]) -> Result<bool, Unsupported> {
        let objects = NativeObjects::from_saved([]).unwrap();
        let world = SavedSearchWorld::new(&objects, package, [LOT], None, &|_, _| None).unwrap();
        let deck = &world.lot(LOT).unwrap().deck;
        deck.cache_kind(11, Some(5));
        deck.cache_kind(12, Some(6));
        deck.cache_kind(13, None);
        query(&world, position)
    }

    #[test]
    fn follows_the_floor_below_the_point_without_a_floor_mask_test() {
        let mut grid = [1_i32, 2, 2, 2]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect::<Vec<_>>();
        for cell in [
            [-1_i32; 4],
            [12; 4],
            [13; 4],
            [11; 4],
            [11; 4],
            [-1; 4],
            [-1; 4],
            [-1; 4],
        ] {
            grid.extend(cell.into_iter().flat_map(i32::to_le_bytes));
        }
        let package = with_deck(&grid);
        // The upper floor starts at world Y = 8. The midpoint would pick
        // the upper level too early, and a floor mask test would miss it.
        assert_eq!(sample(&package, [0.5, 7.92, 0.5]), Ok(false));
        assert_eq!(sample(&package, [0.5, 7.93, 0.5]), Ok(true));
        assert_eq!(sample(&package, [1.5, 5., 0.5]), Ok(false));
        assert_eq!(sample(&package, [0.5, 5., 1.5]), Ok(false));
        assert_eq!(sample(&package, [2., 5., 2.]), Ok(true));
        assert_eq!(sample(&package, [2.001, 5., 2.]), Ok(false));
    }

    #[test]
    fn the_sector_and_the_first_occupied_product_at_the_center_can_disagree() {
        let mut grid = [1_i32, 2, 2, 2, 12, 11, -1, -1]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect::<Vec<_>>();
        grid.extend((-1_i32).to_le_bytes().repeat(28));
        let package = with_deck(&grid);
        assert_eq!(sample(&package, [0.8, 5., 0.5]), Ok(true));
        assert_eq!(sample(&package, [0.5, 5., 0.2]), Ok(false));
        assert_eq!(sample(&package, [0.5, 5., 0.5]), Ok(false));
    }

    #[test]
    fn an_absent_layer_is_empty_but_a_malformed_layer_is_unknown() {
        let point = [0.5, 5., 0.5];
        assert_eq!(sample(&lot_package(0., [3, 3]), point), Ok(false));
        let broken = with_deck(&[1, 2, 3]);
        assert_eq!(sample(&broken, point), Err(Unsupported));
        assert_eq!(sample(&broken, [-0.001, 5., 0.5]), Ok(false));
    }
}
