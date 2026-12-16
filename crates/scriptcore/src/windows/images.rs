//! Drawable image fields for `UIManager_GetImagePropertyImpl` and
//! `UIManager_SetImagePropertyImpl`. See `docs/scriptcore/UIManager.md`,
//! «Изображения объектов отрисовки».

use std::collections::BTreeMap;

use oh_dbpf::Tgi;

use super::{
    lock, PropertyValue, WindowRegistry, COMBO_BOX_CLASS, DIALOG_CLASS, TEXT_EDIT_CLASS, WINDOWS,
};

/// Resource types accepted by the UI image factory.
use super::FACTORY_IMAGE_TYPES;

pub(super) const MULTI_DRAWABLE: u32 = 0xb03c_197f;
pub(super) const DRAWABLES: u32 = 0x0f3a_c75f;
pub(super) const MAX_DRAWABLES: usize = 16;
pub(super) const HIT_MASK: u32 = 0x0f3c_000d;

/// Extra drawable fields are separate from the window's own background.
pub(super) fn auxiliary_owners(property: u32) -> &'static [u32] {
    match property {
        0xeec2_a001 => &[DIALOG_CLASS, 0x03aa_4148],
        0xaf58_f7d7 | 0xaf58_f7d9 => &[COMBO_BOX_CLASS],
        0x0ff1_173b | 0x0ff1_173c => &[TEXT_EDIT_CLASS],
        _ => &[],
    }
}

/// A scalar window property or an indexed component of a composite.
#[derive(Clone, Copy)]
pub(super) enum DrawableField {
    Window(u32),
    Child(usize),
}

pub(super) struct DrawableHandle {
    pub(super) owner: u32,
    pub(super) field: DrawableField,
    pub(super) class: u32,
    /// Each getter creates a separate managed wrapper for the same object.
    script_references: usize,
    /// A wrapper can outlive the field that first supplied the drawable.
    pub(super) detached: Option<Box<DrawableObject>>,
}

impl DrawableHandle {
    pub(super) fn new(owner: u32, field: DrawableField, class: u32) -> Self {
        Self {
            owner,
            field,
            class,
            script_references: 1,
            detached: None,
        }
    }
}

/// Ordinary images and hit masks support different field interfaces.
#[derive(Debug, PartialEq)]
pub(super) enum ImageObject {
    Bitmap(Tgi),
    /// A decoded source need not exist in the active world. Retain its
    /// encoded bytes as long as a script or drawable owns the UI handle.
    Encoded(std::sync::Arc<[u8]>),
    CaptureFailed,
    HitMask(Tgi),
    #[cfg(native_stubs)]
    Composited(Tgi, std::sync::Arc<[u8]>),
    Thumbnail(Box<super::thumbnails::Thumbnail>),
}

pub(super) struct RegisteredImage {
    pub(super) source: ImageObject,
    references: usize,
}

impl ImageObject {
    pub(super) fn from_key(key: Tgi, hit_mask: bool) -> Self {
        if hit_mask {
            Self::HitMask(key)
        } else {
            Self::Bitmap(key)
        }
    }
}

/// One element of an image field (type `0x13`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ImageSlot {
    /// No image: an empty key, a resource that was not found, or a cleared
    /// element.
    Null,
    /// The image factory resolves the layout key on the first field access.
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
    pub(super) children: Vec<Option<Box<DrawableObject>>>,
    pub(super) glow: Option<u32>,
    pub(super) style: super::image_frame::DrawStyle,
    pub(super) frame: Option<Box<super::frame_border::Border>>,
}

impl DrawableObject {
    pub(super) fn new(class: u32) -> Self {
        Self {
            class,
            handle: None,
            images: BTreeMap::new(),
            children: Vec::new(),
            glow: None,
            style: super::image_frame::DrawStyle::default(),
            frame: (class == super::frame_border::CLASS).then(Box::default),
        }
    }

    /// Both atlas factories expose the base button property interface.
    /// Rendering still needs the concrete class and its column count.
    pub(super) fn property_class(&self) -> u32 {
        match self.class {
            0xaf3a_9e26 | 0x2f3a_dc5d => 0x4f03_465e,
            class => class,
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
            slots.resize(count, ImageSlot::Null);
        }
        Some(slots)
    }
}

/// Image field capacities come from the class descriptors. In particular,
/// the StdDrawable descriptor is completed during static initialization.
fn fixed_image_field(class: u32, property: u32) -> Option<usize> {
    Some(match (class, property) {
        (0xb03c_196f, 0x0f3a_c75e | 0x0f3c_000f) => 8,
        (0xb03c_196f, HIT_MASK | 0x0f3c_0011) => 1,
        (0xaf3a_9e26 | 0x2f3a_dc5d, 0x0f3a_c75e) => 1,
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
    /// One reference for the new object's first owner (a script or a slot).
    pub(super) fn register_image(&mut self, source: ImageObject) -> Option<u32> {
        let handle = self.allocate()?;
        self.images.insert(
            handle,
            RegisteredImage {
                source,
                references: 1,
            },
        );
        Some(handle)
    }

    pub(super) fn retain_image(&mut self, handle: u32) -> Option<u32> {
        let image = self.images.get_mut(&handle)?;
        image.references = image.references.checked_add(1)?;
        Some(handle)
    }

    pub(super) fn release_image(&mut self, mut handle: u32) {
        // A placeholder is an older image and can itself be a thumbnail.
        while let Some(image) = self.images.get_mut(&handle) {
            image.references -= 1;
            if image.references != 0 {
                break;
            }
            match self.images.remove(&handle).map(|image| image.source) {
                Some(ImageObject::Thumbnail(image)) => handle = image.request.placeholder,
                _ => break,
            }
        }
    }

    pub(super) fn retain_drawable(&mut self, handle: u32) -> Option<u32> {
        let path = self.drawables.get_mut(&handle)?;
        path.script_references = path.script_references.checked_add(1)?;
        Some(handle)
    }

    fn release_drawable(&mut self, handle: u32) {
        let Some(path) = self.drawables.get_mut(&handle) else {
            return;
        };
        let Some(remaining) = path.script_references.checked_sub(1) else {
            return;
        };
        path.script_references = remaining;
        if remaining == 0 {
            if let Some(object) = path.detached.take() {
                self.release_drawable_owners(std::iter::once(object));
            }
        }
    }

    /// Move any retained subtree into its handle entry without moving or
    /// duplicating individual images. Its children still belong to it.
    pub(super) fn release_window_drawables(&mut self, window: &mut super::Window) {
        for cell in window.grid.cells.values_mut() {
            if let Some(image) = cell.image.take() {
                self.release_image(image);
            }
        }
        let roots = std::mem::take(&mut window.properties)
            .into_values()
            .filter_map(|value| match value {
                PropertyValue::Drawable(root) => Some(root),
                _ => None,
            });
        self.release_drawable_owners(roots);
    }

    fn release_drawable_owners(&mut self, roots: impl Iterator<Item = Box<DrawableObject>>) {
        let mut pending: Vec<_> = roots.collect();
        while let Some(object) = pending.pop() {
            if let Some(handle) = object.handle {
                if let Some(path) = self.drawables.get_mut(&handle) {
                    if path.script_references != 0 {
                        path.detached = Some(object);
                        continue;
                    }
                }
                self.drawables.remove(&handle);
            }
            for slot in object.images.into_values().flatten() {
                if let ImageSlot::Object(image) = slot {
                    self.release_image(image);
                }
            }
            pending.extend(object.children.into_iter().flatten());
        }
    }

    /// The drawable object behind a handle that
    /// `UIManager_GetDrawablePropertyImpl` handed out.
    pub(super) fn drawable_object(&mut self, handle: u32) -> Option<&mut DrawableObject> {
        let drawable = self.drawables.get(&handle)?;
        if drawable.detached.is_some() {
            return self.drawables.get_mut(&handle)?.detached.as_deref_mut();
        }
        self.drawable_at(drawable.owner, drawable.field)
    }

    pub(super) fn drawable_at(
        &mut self,
        owner: u32,
        field: DrawableField,
    ) -> Option<&mut DrawableObject> {
        match field {
            DrawableField::Child(index) => self
                .drawable_object(owner)?
                .children
                .get_mut(index)?
                .as_deref_mut(),
            DrawableField::Window(property) => match self
                .windows
                .get_mut(&owner)?
                .properties
                .get_mut(&property)?
            {
                PropertyValue::Drawable(object) => Some(object),
                _ => None,
            },
        }
    }
}

/// An image lookup yields a handle or a key that still needs loading.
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
        ImageSlot::Object(image) => Some(Found::Handle(registry.retain_image(image)?)),
        ImageSlot::Key(key) => Some(Found::Load(key)),
        ImageSlot::Unknown => None,
    }
}

/// `UIManager_GetImagePropertyImpl` looks up the field in the class table.
/// Each in-range image keeps its registered handle (slot `0xC8`, prefix
/// `0x30`). Empty or out-of-range elements return 0, as do missing resources
/// and types the factory cannot read. An unknown object, field or resource
/// lookup returns `None`.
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
    let hit_mask = property == HIT_MASK;
    let supported = if hit_mask {
        super::hit_mask_type(key.type_id)?
    } else {
        FACTORY_IMAGE_TYPES.contains(&key.type_id)
    };
    let readable = supported && exists(&key)?;
    let mut registry = lock(windows);
    // The resource lookup runs without the window lock. Respect another
    // getter or an assignment that completed before this lookup returned.
    match find_image(&mut registry, handle, property, index)? {
        Found::Handle(image) => return Some(image),
        Found::Load(current) if current != key => return None,
        Found::Load(_) => {}
    }
    let image = if readable {
        let image = registry.register_image(ImageObject::from_key(key, hit_mask))?;
        registry.retain_image(image)?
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

/// `UIManager_SetImagePropertyImpl` resolves the image handle (slot `0xCC`, 0
/// clears the image) and stores it for an in-range index. The class hook at
/// `+0x1C` has no effect for drawable classes. An unknown object, field or
/// handle returns `None`.
pub(super) fn set_image_property_with(
    registry: &mut WindowRegistry,
    handle: u32,
    property: u32,
    index: u32,
    image: u32,
) -> Option<()> {
    let value = if image == 0 {
        ImageSlot::Null
    } else {
        let is_mask = matches!(registry.images.get(&image)?.source, ImageObject::HitMask(_));
        if is_mask == (property == HIT_MASK) {
            ImageSlot::Object(image)
        } else {
            ImageSlot::Null
        }
    };
    let slots = registry.drawable_object(handle)?.field_mut(property)?;
    if let Some(slot) = slots.get_mut(index as usize) {
        let previous = std::mem::replace(slot, value);
        if previous != value {
            if let ImageSlot::Object(handle) = value {
                registry.retain_image(handle)?;
            }
            if let ImageSlot::Object(handle) = previous {
                registry.release_image(handle);
            }
        }
    }
    Some(())
}

pub(crate) fn image_property(handle: u32, property: u32, index: u32) -> Option<u32> {
    image_property_with(
        &WINDOWS,
        &crate::resources::image_resource_exists,
        handle,
        property,
        index,
    )
}

pub(crate) fn set_image_property(handle: u32, property: u32, index: u32, image: u32) -> bool {
    set_image_property_with(&mut lock(&WINDOWS), handle, property, index, image).is_some()
}

/// DestroyUIImage and DestroyUIHitMask release the reference acquired by the script.
pub(crate) fn destroy_image(handle: u32) {
    lock(&WINDOWS).release_image(handle);
}

/// The cached entry owns one reference. Drawables or script wrappers may
/// independently retain it after a design session releases the entry.
#[cfg(native_stubs)]
pub(crate) fn composited_image(key: Tgi, png: Vec<u8>) -> u32 {
    lock(&WINDOWS)
        .register_image(ImageObject::Composited(key, png.into()))
        .unwrap_or_default()
}

#[cfg(native_stubs)]
pub(crate) fn retain_image(handle: u32) -> u32 {
    lock(&WINDOWS).retain_image(handle).unwrap_or_default()
}

/// A local export can retain the encoded image after its UI owner is released.
#[cfg(native_stubs)]
pub(crate) fn composited_png(handle: u32) -> Option<std::sync::Arc<[u8]>> {
    let registry = lock(&WINDOWS);
    match &registry.images.get(&handle)?.source {
        ImageObject::Composited(_, data) if !data.is_empty() => Some(data.clone()),
        _ => None,
    }
}

/// Change the image's resource key with its content so a cached HUD
/// texture can never hide a new recipe published under the same handle.
#[cfg(native_stubs)]
pub(crate) fn replace_composited_image(handle: u32, key: Tgi, png: Vec<u8>) -> bool {
    let mut registry = lock(&WINDOWS);
    let Some(image) = registry.images.get_mut(&handle) else {
        return false;
    };
    if !matches!(image.source, ImageObject::Composited(..)) {
        return false;
    }
    image.source = ImageObject::Composited(key, png.into());
    true
}

pub(crate) fn destroy_drawable(handle: u32) {
    lock(&WINDOWS).release_drawable(handle);
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::super::{drawable_property_with, DRAWABLE_PROPERTY, WINDOW_CLASS};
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
    fn both_button_factories_publish_the_same_property_class() {
        for class in [0xaf3a_9e26, 0x2f3a_dc5d] {
            let (windows, handle) = drawable(class, &[]);
            let mut registry = lock(&windows);
            assert_eq!(super::super::class_id_with(&registry, handle), 0x4f03_465e);
            assert_eq!(registry.drawable_object(handle).unwrap().class, class);
        }
    }

    #[test]
    fn secondary_drawables_keep_their_own_properties_and_release_nested_images() {
        for (class, properties) in [
            (0x0f0b_8b73u32, &[0xeec2_a001u32][..]),
            (0x03aa_4148, &[0xeec2_a001][..]),
            (0xaf55_2c4b, &[0xaf58_f7d7, 0xaf58_f7d9][..]),
            (0x6f42_b4f0, &[0x0ff1_173b, 0x0ff1_173c][..]),
        ] {
            let mut xml =
                format!(r#"<graph class="Layout" type="Layout"><object clsid="0x{class:08x}">"#);
            for (index, property) in properties.iter().enumerate() {
                xml.push_str(&format!(
                    r#"<prop propid="0x{property:08x}" type="object">
                        <object clsid="0xb03c197f">
                            <prop propid="0x0f3ac75f" type="object" count="2">
                                <value type="object"/>
                                <object clsid="0xcf3c4eae">
                                  <prop propid="0x4f3c4a26" type="image" key="2f7d0004:0:{index}"/>
                                </object>
                            </prop>
                        </object>
                    </prop>"#,
                ));
            }
            xml.push_str("</object></graph>");
            let graph = super::super::parse_layout(xml.as_bytes()).unwrap();
            let windows = Mutex::new(WindowRegistry::new());
            let layout = super::super::build_layout(&windows, &|_| {}, &graph, None).unwrap();
            let owner = lock(&windows).layouts[&layout].top[0];
            let get = |handle, property, index| {
                drawable_property_with(&mut lock(&windows), handle, property, index)
            };
            assert_eq!(get(owner, DRAWABLE_PROPERTY, 0), Some(0));
            let mut previous = 0;
            for (index, &property) in properties.iter().enumerate() {
                assert_eq!(get(owner, property, 1), Some(0));
                let root = get(owner, property, 0).unwrap();
                assert_ne!(root, previous);
                assert_eq!(get(owner, property, 0), Some(root));
                previous = root;
                let child = get(root, DRAWABLES, 1).unwrap();
                let exists = |tgi: &Tgi| Some(*tgi == key(index as u64));
                let image = image_property_with(&windows, &exists, child, IMAGE, 0).unwrap();
                assert_ne!(image, 0);
                let mut registry = lock(&windows);
                registry.release_image(image);
                registry.release_drawable(child);
                registry.release_drawable(root);
                registry.release_drawable(root);
            }
            let mut registry = lock(&windows);
            assert_eq!(registry.images.len(), properties.len());
            assert!(registry.destroy_layout(layout));
            assert!(registry.images.is_empty());
            assert!(registry.drawables.is_empty());
        }
    }

    #[test]
    fn standard_drawable_has_fixed_image_and_mask_fields_even_when_omitted() {
        let (windows, handle) = drawable(0xb03c_196f, &[]);
        let never = |_: &Tgi| -> Option<bool> { unreachable!() };
        let lookup =
            |property, index| image_property_with(&windows, &never, handle, property, index);
        for (property, count) in [(0x0f3a_c75e, 8), (0x0f3c_000f, 8), (0x0f3c_0011, 1)] {
            assert_eq!(lookup(property, 0), Some(0));
            let mut registry = lock(&windows);
            let image = registry
                .register_image(ImageObject::Bitmap(key(1)))
                .unwrap();
            set_image_property_with(&mut registry, handle, property, count - 1, image).unwrap();
            set_image_property_with(&mut registry, handle, property, count, image).unwrap();
            drop(registry);
            assert_eq!(lookup(property, count - 1), Some(image));
            assert_eq!(lookup(property, count), Some(0));
        }
        assert_eq!(lookup(0x0f3c_000d, 0), Some(0));
        assert_eq!(lookup(0x0f3c_0010, 0), None);
    }

    fn from_layout(bytes: &[u8]) -> (Mutex<WindowRegistry>, u32) {
        let graph = super::super::parse_layout(bytes).unwrap();
        let windows = Mutex::new(WindowRegistry::new());
        let layout = super::super::build_layout(&windows, &|_| {}, &graph, None).unwrap();
        let mut registry = lock(&windows);
        let owner = registry.layouts[&layout].top[0];
        let handle = drawable_property_with(&mut registry, owner, DRAWABLE_PROPERTY, 0).unwrap();
        drop(registry);
        (windows, handle)
    }

    #[test]
    fn a_layout_hit_mask_uses_the_mask_reader_and_keeps_its_handle() {
        let (windows, handle) = from_layout(
            br#"<graph class="Layout" type="Layout">
            <object clsid="0x4ec1b8d8">
              <prop propid="0xeec1b007" type="object">
                <object clsid="0xb03c196f">
                  <prop propid="0x0f3c000d" type="hitmask" key="2f7d0004:0:26"/>
                </object>
              </prop>
            </object>
          </graph>"#,
        );
        let lookup = |exists: &dyn Fn(&Tgi) -> Option<bool>, index| {
            image_property_with(&windows, exists, handle, 0x0f3c_000d, index)
        };
        let never = |_: &Tgi| -> Option<bool> { unreachable!() };
        assert_eq!(lookup(&never, 1), Some(0));
        assert_eq!(lookup(&|_| None, 0), None);
        let mask = lookup(&|tgi| Some(*tgi == key(0x26)), 0).unwrap();
        assert_ne!(mask, 0);
        assert_eq!(lookup(&never, 0), Some(mask));
        set_image_property_with(&mut lock(&windows), handle, 0x0f3c_000d, 0, 0).unwrap();
        assert_eq!(lookup(&never, 0), Some(0));
    }

    #[test]
    fn a_mask_and_a_regular_image_cannot_replace_one_another() {
        let (windows, handle) = drawable(
            0xb03c_196f,
            &[
                (0x0f3a_c75e, vec![ImageSlot::Key(key(1))]),
                (0x0f3c_000d, vec![ImageSlot::Key(key(2))]),
            ],
        );
        let get = |property| image_property_with(&windows, &|_| Some(true), handle, property, 0);
        let bitmap = get(0x0f3a_c75e).unwrap();
        let mask = get(0x0f3c_000d).unwrap();
        let set = |property, image| {
            set_image_property_with(&mut lock(&windows), handle, property, 0, image).unwrap();
        };
        set(0x0f3a_c75e, mask);
        set(0x0f3c_000d, bitmap);
        assert_eq!(get(0x0f3a_c75e), Some(0));
        assert_eq!(get(0x0f3c_000d), Some(0));
        set(0x0f3c_000d, mask);
        assert_eq!(get(0x0f3c_000d), Some(mask));
    }

    #[test]
    fn multi_drawable_keeps_empty_positions_and_registers_its_children() {
        let (windows, handle) = from_layout(
            br#"<graph class="Layout" type="Layout">
            <object clsid="0x4ec1b8d8">
              <prop propid="0xeec1b007" type="object">
                <object clsid="0xb03c197f">
                  <prop propid="0x0f3ac75f" type="object" count="3">
                    <value type="object"/>
                    <object clsid="0xbf7bfe30">
                      <prop propid="0x4f3c4a26" type="image" key="2f7d0004:0:31"/>
                    </object>
                    <object clsid="0xb03c196f"/>
                  </prop>
                </object>
              </prop>
            </object>
          </graph>"#,
        );
        let child = |index| drawable_property_with(&mut lock(&windows), handle, 0x0f3a_c75f, index);
        assert_eq!(child(0), Some(0));
        assert_eq!(child(3), Some(0));
        let icon = child(1).unwrap();
        assert_eq!(child(1), Some(icon));
        let standard = child(2).unwrap();
        assert_ne!(standard, icon);
        assert_eq!(
            super::super::class_id_with(&lock(&windows), icon),
            0xbf7b_fe30
        );
        assert_eq!(
            super::super::class_id_with(&lock(&windows), standard),
            0xb03c_196f
        );
        let image =
            image_property_with(&windows, &|k| Some(*k == key(0x31)), icon, IMAGE, 0).unwrap();
        assert_ne!(image, 0);
        assert_eq!(
            drawable_property_with(&mut lock(&windows), icon, 0x0f3a_c75f, 0),
            None
        );
        let mut registry = lock(&windows);
        let layout = *registry.layouts.keys().next().unwrap();
        assert!(registry.destroy_layout(layout));
        assert_eq!(super::super::class_id_with(&registry, icon), 0xbf7b_fe30);
        assert_eq!(
            registry.drawable_object(icon).unwrap().images[&IMAGE][0],
            ImageSlot::Object(image)
        );
        registry.release_image(image);
        registry.release_drawable(standard);
        registry.release_drawable(handle);
        assert_eq!(super::super::class_id_with(&registry, standard), 0);
        assert_eq!(super::super::class_id_with(&registry, handle), 0);
        assert!(registry.images.contains_key(&image));
        registry.release_drawable(icon);
        assert!(registry.drawable_object(icon).is_some());
        registry.release_drawable(icon);
        assert!(registry.images.is_empty());
        assert!(registry.drawables.is_empty());
        assert_eq!(super::super::class_id_with(&registry, icon), 0);
    }

    #[test]
    fn a_layout_cannot_exceed_multi_drawable_capacity() {
        let layout = format!(
            r#"<graph class="Layout" type="Layout">
            <object clsid="0x4ec1b8d8">
              <prop propid="0xeec1b007" type="object">
                <object clsid="0xb03c197f">
                  <prop propid="0x0f3ac75f" type="object" count="17">{}</prop>
                </object>
              </prop>
            </object>
          </graph>"#,
            r#"<value type="object"/>"#.repeat(17)
        );
        assert!(super::super::parse_layout(layout.as_bytes()).is_err());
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
    fn the_field_and_each_script_lookup_retain_the_image_independently() {
        let (windows, handle) = drawable(0xcf3c_4eae, &[(IMAGE, vec![ImageSlot::Key(key(1))])]);
        let get = || image_property_with(&windows, &|_| Some(true), handle, IMAGE, 0).unwrap();
        let image = get();
        assert_eq!(get(), image);
        let mut registry = lock(&windows);
        registry.release_image(image);
        set_image_property_with(&mut registry, handle, IMAGE, 0, image).unwrap();
        set_image_property_with(&mut registry, handle, IMAGE, 0, 0).unwrap();
        assert!(registry.images.contains_key(&image));
        registry.release_image(image);
        assert!(!registry.images.contains_key(&image));
        assert_eq!(
            set_image_property_with(&mut registry, handle, IMAGE, 0, image),
            None
        );
    }

    #[test]
    fn replacing_an_image_drops_the_previous_field_reference() {
        let (windows, handle) = drawable(0xcf3c_4eae, &[(IMAGE, vec![ImageSlot::Key(key(1))])]);
        let image = image_property_with(&windows, &|_| Some(true), handle, IMAGE, 0).unwrap();
        let mut registry = lock(&windows);
        registry.release_image(image);
        assert!(registry.images.contains_key(&image));
        set_image_property_with(&mut registry, handle, IMAGE, 0, 0).unwrap();
        assert!(registry.images.is_empty());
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
        let image = registry
            .register_image(ImageObject::Bitmap(key(1)))
            .unwrap();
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
