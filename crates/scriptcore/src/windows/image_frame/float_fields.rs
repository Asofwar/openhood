//! Properties backed directly by the draw style used in each UI snapshot.

use super::{DrawStyle, DrawableObject, PropertyValue, ICON, IMAGE, SCALE_AREA, STANDARD};

const SCALE_AMOUNT: u32 = 0xef3c_000b;
const GLOW_SCALE: u32 = 0x0f3c_0012;
const BEVEL_WIDTH: u32 = 0x0f3c_000e;
const IMAGE_SCALE: u32 = 0x4f3c_4a2b;
const ICON_SCALE: u32 = 0x4f3c_4a2a;

impl DrawStyle {
    pub(in crate::windows) fn for_class(class: u32) -> Self {
        let mut style = Self::default();
        if class == STANDARD {
            style.area = [1. / 3.; 4];
        }
        style
    }
}

impl DrawableObject {
    pub(in crate::windows) fn float_field(&self, property: u32) -> Option<PropertyValue> {
        use PropertyValue::{Float, Point, Rect};
        let style = &self.style;
        Some(match (self.class, property) {
            (STANDARD, SCALE_AMOUNT) => Point(style.scale),
            (STANDARD, GLOW_SCALE) => Point(style.glow_scale),
            (STANDARD, SCALE_AREA) => Rect(style.area),
            (STANDARD, BEVEL_WIDTH) => Float(style.bevel_width),
            (ICON, super::STATE_COLORS) => PropertyValue::ControlColors(style.colors),
            (IMAGE, IMAGE_SCALE) | (ICON, ICON_SCALE) => Float(style.scale[0]),
            _ => return None,
        })
    }

    pub(in crate::windows) fn write_float_field(
        &mut self,
        property: u32,
        value: PropertyValue,
    ) -> bool {
        use PropertyValue::{Float, Point};
        match (self.class, property, value) {
            (STANDARD, SCALE_AMOUNT, Point(scale)) => self.style.scale = scale,
            (STANDARD, GLOW_SCALE, Point(scale)) => self.style.glow_scale = scale,
            (STANDARD, BEVEL_WIDTH, Float(width)) => self.style.bevel_width = width,
            (IMAGE, IMAGE_SCALE, Float(scale)) | (ICON, ICON_SCALE, Float(scale)) => {
                self.style.scale = [scale; 2];
            }
            _ => return false,
        }
        true
    }
}
