//! Wall placement mode belongs to Location. Elevation is a stored scalar
//! and does not itself translate the object's Transform.

use super::{record_unimplemented_in, NativeLocation, Reader, READERS};
use oh_formats::{objd, types};

const ON_WALL: u32 = 1 << 14;
const WITH_MODE: u32 = 1 << 24;
const PLACEMENT_MODE: u32 = 1 << 6;

#[derive(Clone, Copy, Default)]
struct Product {
    object: u32,
    wall: u32,
    categories: u64,
}

impl Product {
    fn has_mode(self) -> bool {
        self.wall & ON_WALL != 0 && self.object & WITH_MODE != 0
    }

    fn movable(self, location: Option<NativeLocation>) -> bool {
        if self.wall & ON_WALL == 0 {
            return false;
        }
        match (self.wall >> 17) & 3 {
            1 => !self.has_mode() || !location.is_some_and(|at| at.flags & PLACEMENT_MODE != 0),
            2 => false,
            _ => self.categories & (1 << 30) != 0,
        }
    }
}

/// Whether the object hangs on a wall at a height of its own.
pub(super) fn hangs(product: &objd::Object, location: Option<NativeLocation>) -> bool {
    Product {
        object: product.object_flags,
        wall: product.wall_placement,
        categories: product.first_subcategories,
    }
    .movable(location)
}

fn product(
    reader: &mut Reader,
    guid: u64,
    entry: &'static str,
) -> Option<(Product, Option<NativeLocation>, u64)> {
    let world = &reader.world;
    let object = world.get(world.handle_for_guid(guid)?)?;
    let key = object.catalog.filter(|key| key.type_id == types::OBJD)?;
    let (location, group) = (object.location, object.group);
    let loaded = crate::object_factory::saved_or_catalog(key)
        .and_then(|data| Ok(data.as_deref().map(objd::catalog_entry).transpose()?));
    let catalog = match loaded {
        Ok(catalog) => catalog?,
        Err(_) => {
            record_unimplemented_in(reader, entry);
            return None;
        }
    };
    Some((
        Product {
            object: catalog.object_flags,
            wall: catalog.wall_placement,
            categories: catalog.first_subcategories,
        },
        location,
        group,
    ))
}

pub(crate) fn can_move(guid: u64) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    i8::from(
        product(reader, guid, "World_ObjectCanBeMovedUpAndDownOnWall")
            .is_some_and(|(product, location, _)| product.movable(location)),
    )
}

pub(crate) fn mode(guid: u64) -> u32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    u32::from(
        product(reader, guid, "World_ObjectGetPlacementMode").is_some_and(
            |(product, location, _)| {
                product.has_mode() && location.is_some_and(|at| at.flags & PLACEMENT_MODE != 0)
            },
        ),
    )
}

/// Whether the hand can put the product both on a wall and on the ground.
pub(super) fn has_mode_in(reader: &mut Reader, guid: u64) -> bool {
    product(reader, guid, "World_ObjectSetPlacementMode")
        .is_some_and(|(product, location, _)| product.has_mode() && location.is_some())
}

pub(super) fn has_mode(guid: u64) -> bool {
    READERS.lock().is_ok_and(|mut readers| {
        let reader = readers.active.as_mut();
        reader.is_some_and(|reader| has_mode_in(reader, guid))
    })
}

/// The mode of an object whose product is known to have one.
pub(super) fn stored(reader: &Reader, guid: u64) -> u32 {
    let object = reader.world.handle_for_guid(guid);
    let location = object.and_then(|handle| reader.world.get(handle)?.location);
    u32::from(location.is_some_and(|at| at.flags & PLACEMENT_MODE != 0))
}

pub(super) fn store(reader: &mut Reader, guid: u64, value: u32) {
    let object = reader.world.handle_for_guid(guid);
    let Some(object) = object.and_then(|handle| reader.world.get(handle)) else {
        return;
    };
    let (group, Some(mut at)) = (object.group, object.location) else {
        return;
    };
    change_mode(&mut at, value);
    let _ = reader.world.set_placement(guid, group, at);
}

fn change_mode(location: &mut NativeLocation, value: u32) {
    location.flags =
        (location.flags & !PLACEMENT_MODE) | if value == 0 { 0 } else { PLACEMENT_MODE };
}

pub(crate) fn set_mode(guid: u64, value: u32) {
    const ENTRY: &str = "World_ObjectSetPlacementMode";
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some((product, Some(mut at), group)) = product(reader, guid, ENTRY) else {
        return;
    };
    if product.has_mode() {
        change_mode(&mut at, value);
        if reader.world.set_placement(guid, group, at).is_none() {
            record_unimplemented_in(reader, ENTRY);
        }
    }
}

pub(crate) fn elevation(guid: u64) -> f32 {
    let Ok(readers) = READERS.lock() else {
        return 0.;
    };
    let Some(reader) = readers.active.as_ref() else {
        return 0.;
    };
    let world = &reader.world;
    if world
        .handle_for_guid(guid)
        .and_then(|h| world.get(h)?.location)
        .is_none()
    {
        return 0.;
    }
    reader.components.get(&guid).map_or(0., |c| c.elevation)
}

pub(crate) fn set_elevation(guid: u64, value: f32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h)?.location)
        .is_none()
    {
        return;
    }
    let Some((product, _, _)) = product(reader, guid, "World_ObjectSetElevationOffset") else {
        return;
    };
    // The setter queries the product without an owner. The current
    // placement mode only suppresses the interactive wall movement query.
    if product.movable(None) {
        reader.components.entry(guid).or_default().elevation = value;
    }
}

/// The hand moves an object along its wall by this much (`UpDownIncrement` in
/// the settings of the game).
const STEP: f32 = 0.2;
/// The top of a storey.
const TOP: f32 = 3.;

/// The next height on the wall of a model between `low` and `high`.
fn moved(elevation: f32, up: bool, [low, high]: [f32; 2]) -> Option<f32> {
    let next = if up {
        elevation + STEP
    } else {
        elevation - STEP
    };
    let fits = if up {
        high + next <= TOP
    } else {
        low + next >= 0.
    };
    fits.then_some(next)
}

/// Moves the object in the hand up or down its wall. The answer is the change
/// of its height. An object that the hand lets go gets its height back.
pub(crate) fn raise(guid: u64, up: bool) -> Result<f32, &'static str> {
    const GONE: &str = "the object is gone";
    let mut readers = READERS.lock().map_err(|_| GONE)?;
    let reader = readers.active.as_mut().ok_or(GONE)?;
    let (product, location, _) =
        product(reader, guid, "ObjectMoveUpOrDownOnWall").ok_or("the object has no product")?;
    if !product.movable(location) {
        return Err("the object does not move up and down");
    }
    let object = reader.world.handle_for_guid(guid);
    let object = object.and_then(|handle| reader.world.get(handle));
    let bounds = super::sight::bridge::object_bounds(reader, object.ok_or(GONE)?);
    let [low, high] = bounds
        .ok()
        .flatten()
        .ok_or("the size of the object is unknown")?;
    let before = reader.components.get(&guid).map_or(0., |c| c.elevation);
    let after = moved(before, up, [low[1], high[1]]).ok_or("the wall ends there")?;
    reader.components.entry(guid).or_default().elevation = after;
    reader.hand.raised(guid, before);
    Ok(after - before)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_object_moves_on_its_wall_between_the_floor_and_the_ceiling() {
        let picture = [1.2, 2.5];
        let up = moved(0., true, picture).unwrap();
        assert_eq!(moved(up, true, picture), Some(0.4));
        assert_eq!(moved(0.4, true, picture), None);
        assert_eq!(moved(-1.1, false, picture), None);
        assert_eq!(moved(-0.8, false, picture), Some(-1.));
    }

    #[test]
    fn wall_modes_use_two_independent_product_masks() {
        let mut at = NativeLocation {
            flags: 0x1234_0082,
            x: 12.,
            z: 7.,
            level: -2,
        };
        let mut product = Product {
            wall: ON_WALL | 1 << 17,
            object: WITH_MODE,
            categories: 0,
        };
        assert!(product.has_mode());
        assert!(product.movable(Some(at)));
        change_mode(&mut at, 0x100);
        assert_eq!(at.flags, 0x1234_00c2);
        assert!(!product.movable(Some(at)));
        assert!(product.movable(None));
        product.object = 0;
        assert!(!product.has_mode());
        assert!(product.movable(Some(at)));
        change_mode(&mut at, 0);
        assert_eq!(at.flags, 0x1234_0082);
        assert_eq!((at.x, at.z, at.level), (12., 7., -2));
    }

    #[test]
    fn equal_wall_selectors_consult_the_first_purchase_mask() {
        for (selectors, without, with) in [
            (0, false, true),
            (1, true, true),
            (2, false, false),
            (3, false, true),
        ] {
            for (categories, allowed) in [(0, without), (1 << 30, with)] {
                let mut product = Product {
                    wall: ON_WALL | (selectors << 17),
                    object: 0,
                    categories,
                };
                assert_eq!(product.movable(None), allowed);
                product.wall &= !ON_WALL;
                assert!(!product.movable(None));
            }
        }
    }
}
