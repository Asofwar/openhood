//! Drawable sampling and image resources exported to the HUD.
mod controls;
mod uint32;

use anyhow::Result;
use controls::Control;

pub(super) fn combo_regions(window: &Window) -> [[f32; 4]; 7] {
    Control::read(window).regions([[0.; 2]; 7])
}
use oh_dbpf::Tgi;
use std::sync::Arc;

use super::images::{DrawableField, HIT_MASK, MULTI_DRAWABLE};
use super::thumbnails::{self, State};
use super::{
    family, lock, number, DrawableObject, Family, ImageObject, ImageSlot, PropertyValue, Window,
    WindowRegistry, BUTTON_STATE_PROPERTY, DRAWABLE_PROPERTY, FACTORY_IMAGE_TYPES, WINDOWS,
};
use crate::ui_image_frame::{UiImageKeyV1, UiImageV1, PRIVATE_THUMBNAIL};

pub(super) const STANDARD: u32 = 0xb03c_196f;
const BUTTON: u32 = 0xaf3a_9e26;
const RADIO: u32 = 0x2f3a_dc5d;
const IMAGE: u32 = 0xcf3c_4eae;
pub(super) const ICON: u32 = 0xbf7b_fe30;
const DIALOG: u32 = 0x6f0c_7aea;
const SCROLLBAR: u32 = 0x0f03_4637;
const COMBO: u32 = 0x2f55_2cce;
const SLIDER: u32 = 0xef03_4604;
pub(super) const STATE_COLORS: u32 = 0x4f3c_4a2b;
pub(super) const SCALE_AREA: u32 = 0xef3c_000c;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct DrawStyle {
    flags: u32,
    alignment: [u32; 2],
    scale: [f32; 2],
    scale_type: u32,
    pub(super) area: [f32; 4],
    bevel_width: f32,
    tiling: u32,
    pub(super) colors: [u32; 8],
    glow_type: u32,
    glow_color: u32,
    glow_scale: [f32; 2],
}

impl Default for DrawStyle {
    fn default() -> Self {
        Self {
            flags: 0,
            alignment: [3; 2],
            scale: [1.; 2],
            scale_type: 1,
            area: [0.; 4],
            bevel_width: 6.,
            tiling: 0,
            colors: [u32::MAX; 8],
            glow_type: 0,
            glow_color: u32::MAX,
            glow_scale: [1.; 2],
        }
    }
}

impl DrawStyle {
    pub(super) fn set(&mut self, class: u32, property: u32, value: &[u8]) -> Option<()> {
        let text = std::str::from_utf8(value).ok()?.trim();
        let scalar = |s: &str| s.trim().parse::<f32>().ok().filter(|n| n.is_finite());
        let point = || {
            let (x, y) = text.split_once(',')?;
            Some([scalar(x)?, scalar(y)?])
        };
        match (class, property) {
            (STANDARD, 0xef3c_000a) => self.scale_type = number(value)?,
            (STANDARD, 0xef3c_000b) => self.scale = point()?,
            (STANDARD, 0x0f3c_000e) => self.bevel_width = scalar(text)?,
            (STANDARD, 0x0f3c_0010) => self.glow_type = number(value)?,
            (STANDARD, 0x0f3c_0012) => self.glow_scale = point()?,
            (STANDARD, 0x0f3c_0013) => self.glow_color = number(value)?,
            (BUTTON | RADIO, 0xef3c_000a) => {
                self.tiling = u32::from(text.eq_ignore_ascii_case("true"))
            }
            (IMAGE | ICON, 0x4f3c_4a27) => self.flags = number(value)?,
            (IMAGE | ICON, 0x4f3c_4a28) => self.alignment[1] = number(value)?,
            (IMAGE | ICON, 0x4f3c_4a29) => self.alignment[0] = number(value)?,
            (IMAGE, 0x4f3c_4a2a) | (DIALOG, 0x2f42_e1a3) => self.tiling = number(value)?,
            (IMAGE, 0x4f3c_4a2b) | (ICON, 0x4f3c_4a2a) => self.scale = [scalar(text)?; 2],
            (DIALOG, 0x2f42_e1a2) => self.colors[0] = number(value)?,
            _ => return None,
        }
        Some(())
    }
}

impl Window {
    /// The headless pointer never captures a button.
    pub(super) fn raw_draw_state(&self) -> u32 {
        let word = |property| self.properties.get(&property).and_then(PropertyValue::word);
        let state = word(0xeec1_b003).unwrap_or(self.draw_state);
        if family(self) != Family::Button {
            return state;
        }
        let toggle = matches!(word(0xeec1_d003), Some(2 | 3));
        let buttons = word(BUTTON_STATE_PROPERTY).unwrap_or(state);
        let base = if self.flags & 2 == 0 {
            1
        } else if !toggle && buttons & 2 != 0 {
            3
        } else if buttons & 8 != 0 {
            2
        } else {
            0
        };
        if toggle && buttons & 4 != 0 {
            base | 8
        } else {
            base
        }
    }
}

impl From<Tgi> for UiImageKeyV1 {
    fn from(key: Tgi) -> Self {
        Self {
            type_id: key.type_id,
            group: key.group,
            instance: key.instance,
        }
    }
}

fn button_uv(class: u32, state: u32) -> [f32; 4] {
    let selected = state & 8 != 0;
    let (column, count) = match class {
        BUTTON => (
            match state & 7 {
                0 if selected => 3,
                0 => 1,
                2 => 2,
                3 => 3,
                _ => 0,
            },
            4,
        ),
        RADIO => {
            let column = match state & 7 {
                0 | 1 => 0,
                2 => 1,
                3 => 2,
                _ => return [0., 0., 1. / 6., 1.],
            };
            (column + if selected { 3 } else { 0 }, 6)
        }
        _ => return [0., 0., 1., 1.],
    };
    [
        column as f32 / count as f32,
        0.,
        (column + 1) as f32 / count as f32,
        1.,
    ]
}

/// Each bank of standard images selects the first non-null slot separately.
fn candidates(state: u32) -> &'static [usize] {
    match state & 15 {
        1 => &[1, 0],
        2 => &[2, 0],
        3 => &[3, 0],
        8 => &[4, 0],
        9 => &[5, 1, 0],
        10 => &[6, 4, 2, 0],
        11 => &[7, 4, 3, 0],
        _ => &[0],
    }
}

fn glow_enabled(kind: u32, state: u32) -> bool {
    match kind {
        1 => true,
        2 => state & 2 != 0,
        3 => state & 8 != 0,
        4 => state & 10 != 0,
        5 => state & 1 == 0,
        6 => state & 10 == 2,
        _ => false,
    }
}

#[derive(Clone, Copy)]
struct Field {
    handle: u32,
    key: UiImageKeyV1,
    index: usize,
}

#[derive(Default)]
struct Snapshot {
    control: Control,
    parts: Vec<(usize, UiImageV1)>,
}

impl Snapshot {
    fn position(self) -> Vec<UiImageV1> {
        self.control.position(self.parts)
    }
}

impl WindowRegistry {
    fn registered_key(&self, handle: u32) -> Option<UiImageKeyV1> {
        let key = match &self.images.get(&handle)?.source {
            ImageObject::Bitmap(key) | ImageObject::HitMask(key) => *key,
            ImageObject::Encoded(_) | ImageObject::CaptureFailed => {
                super::image_services::owned_key(handle)
            }
            #[cfg(native_stubs)]
            ImageObject::Composited(key, _) => *key,
            ImageObject::Thumbnail(image) => image.variants.first()?.key,
        };
        Some(key.into())
    }

    /// The picture that an image shows as a placeholder. An image that is not
    /// drawn yet shows its own placeholder, so the last good one stays.
    pub(super) fn shown_key(&self, mut handle: u32) -> Option<UiImageKeyV1> {
        while let ImageObject::Thumbnail(image) = &self.images.get(&handle)?.source {
            let drawn = matches!(image.variants.first()?.state, State::Packed(_));
            if drawn || image.request.placeholder == 0 {
                break;
            }
            handle = image.request.placeholder;
        }
        self.registered_key(handle)
    }

    fn layer(&self, field: Field) -> UiImageV1 {
        let mut layer = UiImageV1 {
            image: field.handle,
            index: field.index as u32,
            key: field.key,
            scale: [1.; 2],
            scale_type: 1,
            color: u32::MAX,
            uv: [0., 0., 1., 1.],
            ..UiImageV1::default()
        };
        match self.images.get(&field.handle).map(|v| &v.source) {
            Some(ImageObject::Encoded(bytes)) if bytes.is_empty() => layer.thumbnail_state = 1,
            Some(ImageObject::CaptureFailed) => layer.thumbnail_state = 4,
            _ => {}
        }
        if let Some(ImageObject::Thumbnail(image)) =
            self.images.get(&field.handle).map(|v| &v.source)
        {
            image.describe(&mut layer);
            layer.placeholder = self
                .shown_key(image.request.placeholder)
                .unwrap_or_default();
        }
        layer
    }

    fn field(
        &self,
        object: &DrawableObject,
        property: u32,
        indices: &[usize],
        exists: &dyn Fn(&Tgi) -> bool,
    ) -> Option<Field> {
        let slots = object.images.get(&property)?;
        indices.iter().find_map(|&index| {
            let (handle, key) = match *slots.get(index)? {
                ImageSlot::Object(handle) => (handle, self.registered_key(handle)?),
                ImageSlot::Key(key) => {
                    let supported = if property == HIT_MASK {
                        super::hit_mask_type(key.type_id)?
                    } else {
                        FACTORY_IMAGE_TYPES.contains(&key.type_id)
                    };
                    if !supported || !exists(&key) {
                        return None;
                    }
                    (0, key.into())
                }
                ImageSlot::Null | ImageSlot::Unknown => return None,
            };
            Some(Field { handle, key, index })
        })
    }

    fn drawable_layers(
        &self,
        control: Control,
        root: &DrawableObject,
        requested: Option<usize>,
        exists: &dyn Fn(&Tgi) -> bool,
    ) -> Snapshot {
        let mut parts = Vec::new();
        'component: for &component in control.order() {
            let state = control.part_state(component);
            if requested.is_some_and(|index| index != component) {
                continue;
            }
            let mut object = root;
            while object.class == MULTI_DRAWABLE {
                let Some(child) = object.children.get(component).and_then(Option::as_deref) else {
                    continue 'component;
                };
                object = child;
            }
            let class = object.class;
            if let Some(frame) = object.frame.as_ref() {
                let style = candidates(state)
                    .iter()
                    .map(|&i| frame.states[i])
                    .find(|s| s.style != 0)
                    .unwrap_or(frame.states[0]);
                parts.push((
                    component,
                    UiImageV1 {
                        drawable: object.handle.unwrap_or_default(),
                        class_id: class,
                        property: super::frame_border::STATES,
                        index: style.style,
                        state,
                        color: style.color,
                        background_color: frame.outline,
                        scale_area: frame.width,
                        ..UiImageV1::default()
                    },
                ));
                continue;
            }
            let style = &object.style;
            let field = |property, indices: &[usize]| self.field(object, property, indices, exists);
            let key = |property, indices: &[usize]| {
                field(property, indices)
                    .map(|slot| slot.key)
                    .unwrap_or_default()
            };
            let (property, index) = match class {
                STANDARD | BUTTON | RADIO => (0x0f3a_c75e, 0),
                ICON | IMAGE => (0x4f3c_4a26, 0),
                DIALOG => (0x2f42_e1a1, component),
                SCROLLBAR => (0xaf42_d91c, component),
                COMBO if matches!(component, 1 | 2) => (0x2f59_1e33, component),
                SLIDER if matches!(component, 1 | 2) => (0x6f42_d5cd, component),
                _ => continue,
            };
            let indices = [index];
            let indices = if class == STANDARD {
                candidates(state)
            } else {
                &indices
            };
            let mut layer = if let Some(slot) = field(property, indices) {
                self.layer(slot)
            } else if class == DIALOG {
                UiImageV1 {
                    index: index as u32,
                    color: u32::MAX,
                    ..UiImageV1::default()
                }
            } else {
                continue;
            };
            layer.drawable = object.handle.unwrap_or_default();
            layer.class_id = class;
            layer.property = property;
            layer.state = state;
            layer.control_flags = control.flags;
            layer.uv = button_uv(class, state);
            layer.flags |= style.flags;
            layer.alignment = style.alignment;
            layer.tiling = style.tiling;
            layer.scale = style.scale;
            layer.scale_type = style.scale_type;
            layer.scale_area = style.area;
            match class {
                STANDARD => {
                    layer.mask = key(0x0f3c_000f, indices);
                    layer.hit_mask = key(HIT_MASK, &[0]);
                    let color = object.glow.unwrap_or(style.glow_color);
                    if color != 0 && glow_enabled(style.glow_type, state) {
                        layer.glow_mask = key(0x0f3c_0011, &[0]);
                        layer.glow_scale = style.glow_scale;
                        layer.glow_color = color;
                    }
                }
                IMAGE => layer.mask = key(0x4f3c_4a2c, &[0]),
                SLIDER if index == 2 => {
                    // Keep the two end caps and stretch the middle half.
                    layer.scale_type = 2;
                    layer.scale_area = if state & 0x80 == 0 {
                        [0.25, 0., 0.25, 0.]
                    } else {
                        [0., 0.25, 0., 0.25]
                    };
                }
                COMBO if index == 1 => {
                    layer.flags = (layer.flags & PRIVATE_THUMBNAIL) | 3;
                    layer.alignment = [1, 1];
                }
                SLIDER | COMBO => layer.uv = button_uv(BUTTON, state),
                ICON => {
                    let color = (if state & 8 != 0 { 4 } else { 0 }) + (state as usize & 3);
                    layer.color = style.colors[color];
                }
                DIALOG if index == 0 => {
                    layer.background_color = style.colors[0];
                    layer.scale_type = match layer.tiling {
                        1 => 3,
                        2 => 2,
                        3 => 4,
                        _ => 1,
                    };
                    layer.scale_area = [1. / 3.; 4];
                }
                _ => {}
            }
            parts.push((component, layer));
        }
        Snapshot { control, parts }
    }

    /// Locate the owning window and a possibly nested object without taking
    /// a reference on behalf of a script or copying the layout.
    fn view(&self, handle: u32) -> Option<(Control, &DrawableObject)> {
        let path = self.drawables.get(&handle)?;
        if let Some(object) = path.detached.as_deref() {
            return Some((Control::default(), object));
        }
        match path.field {
            DrawableField::Child(index) => {
                let (control, parent) = self.view(path.owner)?;
                Some((control, parent.children.get(index)?.as_deref()?))
            }
            DrawableField::Window(property) => {
                let window = self.windows.get(&path.owner)?;
                let PropertyValue::Drawable(object) = window.properties.get(&property)? else {
                    return None;
                };
                // Auxiliary drawables do not paint the owning window's background.
                let control = if property == DRAWABLE_PROPERTY {
                    Control::read(window)
                } else {
                    Control::default()
                };
                Some((control, object))
            }
        }
    }

    pub(super) fn frame_border(&self, handle: u32) -> Option<&super::frame_border::Border> {
        self.view(handle)?.1.frame.as_deref()
    }

    fn snapshot(&self, handle: u32, exists: &dyn Fn(&Tgi) -> bool) -> Option<Snapshot> {
        if let Some(window) = self.windows.get(&handle) {
            if window.scene_manager {
                return Some(Snapshot::default());
            }
            if let Some(PropertyValue::Drawable(object)) = window.properties.get(&DRAWABLE_PROPERTY)
            {
                return Some(self.drawable_layers(Control::read(window), object, None, exists));
            }
            if let Some(object) = self.popup_drawable(handle) {
                return Some(self.drawable_layers(Control::read(window), object, None, exists));
            }
            Some(Snapshot::default())
        } else if let Some(key) = self.registered_key(handle) {
            Some(Snapshot {
                control: Control::default(),
                parts: vec![(
                    0,
                    self.layer(Field {
                        handle,
                        key,
                        index: 0,
                    }),
                )],
            })
        } else {
            let (control, object) = self.view(handle)?;
            let (control, requested) = match self.drawables.get(&handle)?.field {
                DrawableField::Child(index) if control.order().contains(&index) => {
                    (control, Some(index))
                }
                DrawableField::Child(_) => (Control::default(), None),
                DrawableField::Window(_) => (control, None),
            };
            Some(self.drawable_layers(control, object, requested, exists))
        }
    }

    fn packed_thumbnail(&self, key: Tgi, owner: u32) -> Option<Arc<[u8]>> {
        self.images.values().find_map(|image| match &image.source {
            ImageObject::Thumbnail(image) if image.owner == owner => image
                .variants
                .iter()
                .find_map(|variant| match &variant.state {
                    State::Packed(bytes) if variant.key == key => Some(Arc::clone(bytes)),
                    _ => None,
                }),
            _ => None,
        })
    }
}

pub(crate) fn image_layers(handle: u32) -> Option<Vec<UiImageV1>> {
    let snapshot = lock(&WINDOWS).snapshot(handle, &|key| {
        crate::resources::image_resource_exists(key) == Some(true)
    })?;
    Some(snapshot.position())
}

/// Measure the first component in its normal state, before stretching or
/// tiling. An atlas contributes one frame, not the width of the entire strip.
pub(super) fn button_size(handle: u32) -> Option<[f32; 2]> {
    let image = {
        let registry = lock(&WINDOWS);
        let window = registry.windows.get(&handle)?;
        let PropertyValue::Drawable(root) = window.properties.get(&DRAWABLE_PROPERTY)? else {
            return None;
        };
        let mut control = Control::read(window);
        control.state = 0;
        let snapshot = registry.drawable_layers(control, root, Some(0), &|key| {
            crate::resources::image_resource_exists(key) == Some(true)
        });
        snapshot.parts.into_iter().next()?.1
    };
    let [w, h] = controls::dimensions(image.key)?;
    let [l, t, r, b] = image.uv;
    Some([w * (r - l), h * (b - t)])
}

/// Hit testing must use the same atlas dimensions as the painter. Read
/// resource dimensions only after releasing the window registry.
pub(super) fn control_regions(
    windows: &std::sync::Mutex<WindowRegistry>,
    handle: u32,
) -> Option<[[f32; 4]; 7]> {
    let (control, parts) = {
        let r = lock(windows);
        let control = Control::read(r.windows.get(&handle)?);
        let parts = r
            .snapshot(handle, &|key| {
                crate::resources::image_resource_exists(key) == Some(true)
            })?
            .parts;
        (control, parts)
    };
    control.image_regions(&parts)
}

/// The width of the widest part of an upright scroll bar's artwork.
pub(super) fn bar_breadth(windows: &std::sync::Mutex<WindowRegistry>, handle: u32) -> Option<f32> {
    let parts = lock(windows)
        .snapshot(handle, &|key| {
            crate::resources::image_resource_exists(key) == Some(true)
        })?
        .parts;
    parts
        .iter()
        .filter_map(|(_, image)| {
            Some(controls::dimensions(image.key)?[0] * (image.uv[2] - image.uv[0]))
        })
        .reduce(f32::max)
}

pub(crate) fn visit_image_bytes(key: Tgi, send: impl Fn(&[u8])) -> Result<Option<()>> {
    if let Some(bytes) = super::image_services::owned_bytes(key) {
        send(&bytes);
        return Ok(Some(()));
    }
    #[cfg(native_stubs)]
    if key.type_id == oh_formats::types::IMAG_PNG {
        let data = lock(&WINDOWS)
            .images
            .values()
            .find_map(|image| match &image.source {
                ImageObject::Composited(id, bytes) if *id == key => Some(Arc::clone(bytes)),
                _ => None,
            });
        if let Some(bytes) = data.or_else(|| crate::design::image_bytes(key).map(Arc::from)) {
            if bytes.is_empty() {
                return Ok(None);
            }
            send(&bytes);
            return Ok(Some(()));
        }
    }
    if !FACTORY_IMAGE_TYPES.contains(&key.type_id)
        && !crate::save_resource_scope::household_image_evicted(key)
    {
        if let Some((owner, _)) =
            crate::saved_native_reader::component_queries::thumbnail_template(0)
        {
            let packed = lock(&WINDOWS).packed_thumbnail(key, owner);
            if let Some(bytes) = packed {
                send(&bytes);
                return Ok(Some(()));
            }
        }
    }
    if !FACTORY_IMAGE_TYPES.contains(&key.type_id)
        && !super::READER_IMAGE_TYPES.contains(&(key.type_id & !3))
        && key.type_id != super::BUILT_IMAGE_TYPE
        && super::hit_mask_type(key.type_id) != Some(true)
    {
        return Ok(None);
    }
    thumbnails::with_bytes(key, |bytes| {
        send(bytes);
        Ok(())
    })
}

mod float_fields;

#[cfg(test)]
mod tests;
