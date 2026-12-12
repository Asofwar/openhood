//! Image fields of drawable objects (`UIManager_GetImagePropertyImpl`
//! `0x77BD90`, `UIManager_SetImagePropertyImpl` `0x77BC40`). See
//! `docs/scriptcore/UIManager.md`, «Изображения объектов отрисовки».

use std::collections::BTreeMap;

use oh_dbpf::Tgi;

use super::{lock, PropertyValue, WindowRegistry, DRAWABLE_PROPERTY, WINDOWS};

/// The types the UI image factory (`0x7E88D0`, `0x7E73D0`) reads.
use super::FACTORY_IMAGE_TYPES;

/// One element of an image field (type `0x13`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ImageSlot {
    /// No image: an empty key, a resource that was not found, or a cleared
    /// element.
    Null,
    /// The layout's key, read by the image factory (`0x7E8C00` ->
    /// `0x7E88D0`) when the field is first asked for.
    Key(Tgi),
    /// A layout value OpenHood cannot read.
    Unknown,
    /// An image object with its handle.
    Object(u32),
}

/// A drawable object from a layout: its class id, its handle once a script
/// asked for it (`UIManager_GetDrawablePropertyImpl`) and its image fields.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct DrawableObject {
    pub(super) class: u32,
    pub(super) handle: Option<u32>,
    pub(super) images: BTreeMap<u32, Vec<ImageSlot>>,
}

impl DrawableObject {
    pub(super) fn new(class: u32) -> Self {
        Self {
            class,
            handle: None,
            images: BTreeMap::new(),
        }
    }

    /// The elements of an image field. A fixed field of the class
    /// descriptor table that the layout leaves out holds null images; for
    /// other classes OpenHood does not know the field.
    fn field_mut(&mut self, property: u32) -> Option<&mut Vec<ImageSlot>> {
        let count = fixed_image_field(self.class, property);
        let slots = match self.images.entry(property) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(vec![ImageSlot::Null; count?])
            }
        };
        if let Some(count) = count {
            if slots.len() < count {
                slots.resize(count, ImageSlot::Null);
            }
        }
        Some(slots)
    }
}

/// The fixed image fields (type `0x13`) of the drawable classes, from
/// their descriptor tables: `ImageDrawable` (`0x114E9E0`), `IconDrawable`,
/// `ScrollbarDrawable`, `DialogDrawable`, `ComboBoxDrawable` and
/// `SliderDrawable`. `StdDrawable` and `ButtonDrawableStandard` keep
/// their images in arrays whose length the layout gives.
fn fixed_image_field(class: u32, property: u32) -> Option<usize> {
    Some(match (class, property) {
        (0xcf3c_4eae, 0x4f3c_4a26 | 0x4f3c_4a2c) => 1,
        (0xbf7b_fe30, 0x4f3c_4a26) => 1,
        (0x0f03_4637, 0xaf42_d91c) => 7,
        (0x6f0c_7aea, 0x2f42_e1a1) => 10,
        (0x2f55_2cce, 0x2f59_1e33) => 3,
        (0xef03_4604, 0x6f42_d5cd) => 3,
        _ => return None,
    })
}

/// A layout key `type:group:instance` in hexadecimal; an empty key is a
/// null image.
pub(super) fn parse_image_key(text: &str) -> ImageSlot {
    if text.is_empty() {
        return ImageSlot::Null;
    }
    let mut parts = text.split(':');
    let (Some(type_id), Some(group), Some(instance), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return ImageSlot::Unknown;
    };
    match (
        u32::from_str_radix(type_id, 16),
        u32::from_str_radix(group, 16),
        u64::from_str_radix(instance, 16),
    ) {
        (Ok(type_id), Ok(group), Ok(instance)) => ImageSlot::Key(Tgi {
            type_id,
            group,
            instance,
        }),
        _ => ImageSlot::Unknown,
    }
}

impl WindowRegistry {
    /// The drawable object behind a handle that
    /// `UIManager_GetDrawablePropertyImpl` handed out.
    pub(super) fn drawable_object(&mut self, handle: u32) -> Option<&mut DrawableObject> {
        let owner = *self.drawables.get(&handle)?;
        match self
            .windows
            .get_mut(&owner)?
            .properties
            .get_mut(&DRAWABLE_PROPERTY)?
        {
            PropertyValue::Drawable(object) => Some(object),
            _ => None,
        }
    }
}

/// What `0x77BD90` finds in one element.
#[derive(Debug, PartialEq)]
enum Found {
    Handle(u32),
    Load(Tgi),
}

fn find_image(
    registry: &mut WindowRegistry,
    handle: u32,
    property: u32,
    index: u32,
) -> Option<Found> {
    let object = registry.drawable_object(handle)?;
    let slots = object.field_mut(property)?;
    let Some(slot) = slots.get(index as usize) else {
        return Some(Found::Handle(0));
    };
    match *slot {
        ImageSlot::Null => Some(Found::Handle(0)),
        ImageSlot::Object(image) => Some(Found::Handle(image)),
        ImageSlot::Key(key) => Some(Found::Load(key)),
        ImageSlot::Unknown => None,
    }
}

/// `UIManager_GetImagePropertyImpl` (`0x77BD90`): the object's field is
/// found through its class table (`0x5118B0`, `0x5116B0`). An element below
/// the field's count that holds an image is registered in the handle table
/// (slot `0xC8`, prefix `0x30`) and keeps its handle; otherwise the answer
/// is 0. The layout's image is read by the factory, which answers nothing
/// for a type it does not read or a resource that is not installed.
/// `None` when the object, field or resource lookup is not known.
pub(super) fn image_property_with(
    windows: &std::sync::Mutex<WindowRegistry>,
    exists: &dyn Fn(&Tgi) -> Option<bool>,
    handle: u32,
    property: u32,
    index: u32,
) -> Option<u32> {
    let found = find_image(&mut lock(windows), handle, property, index)?;
    let key = match found {
        Found::Handle(image) => return Some(image),
        Found::Load(key) => key,
    };
    let readable = FACTORY_IMAGE_TYPES.contains(&key.type_id) && exists(&key)?;
    let mut registry = lock(windows);
    let image = if readable {
        let image = registry.allocate()?;
        registry.images.insert(image);
        image
    } else {
        0
    };
    let slot = registry
        .drawable_object(handle)?
        .field_mut(property)?
        .get_mut(index as usize)?;
    *slot = if image == 0 {
        ImageSlot::Null
    } else {
        ImageSlot::Object(image)
    };
    Some(image)
}

/// `UIManager_SetImagePropertyImpl` (`0x77BC40`): the image handle is
/// looked up (slot `0xCC`; 0 is no image), stored in the element when the
/// index is below the field's count, and the field's class hook runs
/// (`0x50E5D0`, class table `+0x1C`). For every drawable class that hook
/// is `0x51FAE0` -> `0x7EAEA0`, which does nothing. `None` when the object,
/// field or image handle is not known.
pub(super) fn set_image_property_with(
    registry: &mut WindowRegistry,
    handle: u32,
    property: u32,
    index: u32,
    image: u32,
) -> Option<()> {
    let value = if image == 0 {
        ImageSlot::Null
    } else if registry.images.contains(&image) {
        ImageSlot::Object(image)
    } else {
        return None;
    };
    let slots = registry.drawable_object(handle)?.field_mut(property)?;
    if let Some(slot) = slots.get_mut(index as usize) {
        *slot = value;
    }
    Some(())
}

pub(crate) fn image_property(handle: u32, property: u32, index: u32) -> Option<u32> {
    image_property_with(
        &WINDOWS,
        &crate::resources::installed_resource_exists,
        handle,
        property,
        index,
    )
}

pub(crate) fn set_image_property(handle: u32, property: u32, index: u32, image: u32) -> bool {
    set_image_property_with(&mut lock(&WINDOWS), handle, property, index, image).is_some()
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::super::{drawable_property_with, WINDOW_CLASS};
    use super::*;

    const IMAGE: u32 = 0x4f3c_4a26;
    const MASK: u32 = 0x4f3c_4a2c;

    fn key(instance: u64) -> Tgi {
        Tgi {
            type_id: 0x2f7d_0004,
            group: 0,
            instance,
        }
    }

    /// A plain window whose layout drawable has the given class and fields.
    fn drawable(class: u32, images: &[(u32, Vec<ImageSlot>)]) -> (Mutex<WindowRegistry>, u32) {
        let mut registry = WindowRegistry::new();
        let (window, _) = registry.create(WINDOW_CLASS).unwrap();
        let mut object = DrawableObject::new(class);
        object.images = images.iter().cloned().collect();
        registry
            .windows
            .get_mut(&window)
            .unwrap()
            .properties
            .insert(DRAWABLE_PROPERTY, PropertyValue::Drawable(Box::new(object)));
        let handle = drawable_property_with(&mut registry, window, DRAWABLE_PROPERTY, 0).unwrap();
        (Mutex::new(registry), handle)
    }

    #[test]
    fn layout_keys_parse_as_type_group_instance() {
        assert_eq!(
            parse_image_key("2f7d0004:00000000:0e8f5e5e4ff7db9f"),
            ImageSlot::Key(key(0x0e8f_5e5e_4ff7_db9f))
        );
        assert_eq!(parse_image_key(""), ImageSlot::Null);
        assert_eq!(parse_image_key("x:0:0"), ImageSlot::Unknown);
        assert_eq!(parse_image_key("1:2"), ImageSlot::Unknown);
    }

    #[test]
    fn an_installed_layout_image_gets_one_handle() {
        let (windows, handle) = drawable(0xcf3c_4eae, &[(IMAGE, vec![ImageSlot::Key(key(1))])]);
        let installed = |_: &Tgi| Some(true);
        let first = image_property_with(&windows, &installed, handle, IMAGE, 0).unwrap();
        assert_eq!(first, handle + 1);
        assert_eq!(
            image_property_with(&windows, &installed, handle, IMAGE, 0),
            Some(first)
        );
        // Past the count, and a fixed field the layout left out.
        assert_eq!(
            image_property_with(&windows, &installed, handle, IMAGE, 1),
            Some(0)
        );
        assert_eq!(
            image_property_with(&windows, &installed, handle, MASK, 0),
            Some(0)
        );
        // An unknown field and an unknown handle.
        assert_eq!(
            image_property_with(&windows, &installed, handle, 0x0f3a_c75e, 0),
            None
        );
        assert_eq!(
            image_property_with(&windows, &installed, 0xdead, IMAGE, 0),
            None
        );
    }

    #[test]
    fn a_missing_or_unread_image_is_null() {
        let (windows, handle) = drawable(
            0xb03c_196f,
            &[(
                0x0f3a_c75e,
                vec![
                    ImageSlot::Key(key(1)),
                    ImageSlot::Key(Tgi {
                        type_id: 0x2f7d_0005,
                        group: 0,
                        instance: 2,
                    }),
                    ImageSlot::Null,
                    ImageSlot::Unknown,
                ],
            )],
        );
        let missing = |_: &Tgi| Some(false);
        let call = |index| image_property_with(&windows, &missing, handle, 0x0f3a_c75e, index);
        assert_eq!(call(0), Some(0));
        assert_eq!(call(1), Some(0));
        assert_eq!(call(2), Some(0));
        assert_eq!(call(3), None);
        assert_eq!(call(4), Some(0));
        let unready = |_: &Tgi| None;
        let (windows, handle) = drawable(0xcf3c_4eae, &[(IMAGE, vec![ImageSlot::Key(key(1))])]);
        assert_eq!(
            image_property_with(&windows, &unready, handle, IMAGE, 0),
            None
        );
    }

    #[test]
    fn set_stores_a_known_image_or_clears_the_element() {
        let (windows, handle) = drawable(0xcf3c_4eae, &[]);
        let mut registry = lock(&windows);
        let image = registry.allocate().unwrap();
        registry.images.insert(image);
        assert_eq!(
            set_image_property_with(&mut registry, handle, IMAGE, 0, image),
            Some(())
        );
        // Past the count nothing changes; an unknown image is not modelled.
        assert_eq!(
            set_image_property_with(&mut registry, handle, IMAGE, 1, image),
            Some(())
        );
        assert_eq!(
            set_image_property_with(&mut registry, handle, IMAGE, 0, 0xdead),
            None
        );
        drop(registry);
        let never = |_: &Tgi| -> Option<bool> { unreachable!() };
        assert_eq!(
            image_property_with(&windows, &never, handle, IMAGE, 0),
            Some(image)
        );
        set_image_property_with(&mut lock(&windows), handle, IMAGE, 0, 0).unwrap();
        assert_eq!(
            image_property_with(&windows, &never, handle, IMAGE, 0),
            Some(0)
        );
    }
}
