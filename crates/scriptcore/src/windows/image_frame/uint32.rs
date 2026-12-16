//! Integer property access shares the drawable used to build the HUD.

use super::super::frame_border;
use super::*;

impl WindowRegistry {
    pub(in crate::windows) fn drawable_ref(&self, handle: u32) -> Option<&DrawableObject> {
        Some(self.view(handle)?.1)
    }

    pub(in crate::windows) fn invalidate_drawable(&mut self, handle: u32) {
        let mut cursor = handle;
        while let Some(link) = self.drawables.get(&cursor) {
            if link.detached.is_some() {
                return;
            }
            cursor = link.owner;
        }
        self.invalidate(cursor);
    }
}

impl DrawableObject {
    pub(in crate::windows) fn has_no_property(&self, id: u32) -> bool {
        if self.images.contains_key(&id) {
            return false;
        }
        !match self.class {
            STANDARD => {
                matches!(id, 0x0f3a_c75e | 0xef3c_000a..=0xef3c_000c | 0x0f3c_000d..=0x0f3c_0013)
            }
            BUTTON | RADIO => matches!(id, 0x0f3a_c75e | 0xef3c_000a),
            IMAGE => matches!(id, 0x4f3c_4a26..=0x4f3c_4a2c),
            ICON => matches!(id, 0x4f3c_4a26..=0x4f3c_4a2b),
            DIALOG => matches!(id, 0x2f42_e1a1..=0x2f42_e1a3),
            SCROLLBAR => id == 0xaf42_d91c,
            COMBO => id == 0x2f59_1e33,
            SLIDER => id == 0x6f42_d5cd,
            MULTI_DRAWABLE => id == super::super::images::DRAWABLES,
            frame_border::CLASS => matches!(id, 0x030d_0000..=frame_border::OUTLINE),
            _ => return false,
        }
    }

    pub(in crate::windows) fn uint_field(&self, id: u32) -> Option<u32> {
        let style = &self.style;
        Some(match (self.class, id) {
            (STANDARD, 0xef3c_000a) => style.scale_type,
            (STANDARD, 0x0f3c_0010) => style.glow_type,
            (STANDARD, 0x0f3c_0013) => self.glow.unwrap_or(style.glow_color),
            (BUTTON | RADIO, 0xef3c_000a) => style.tiling,
            (IMAGE | ICON, 0x4f3c_4a27) => style.flags,
            (IMAGE | ICON, 0x4f3c_4a28) => style.alignment[1],
            (IMAGE | ICON, 0x4f3c_4a29) => style.alignment[0],
            (IMAGE, 0x4f3c_4a2a) | (DIALOG, 0x2f42_e1a3) => style.tiling,
            (DIALOG, 0x2f42_e1a2) | (ICON, STATE_COLORS) => style.colors[0],
            (frame_border::CLASS, frame_border::OUTLINE) => self.frame.as_ref()?.outline,
            _ => return None,
        })
    }

    pub(in crate::windows) fn write_uint_field(&mut self, id: u32, value: u32) -> bool {
        let style = &mut self.style;
        match (self.class, id) {
            (STANDARD, 0xef3c_000a) => style.scale_type = value,
            (STANDARD, 0x0f3c_0010) => style.glow_type = value,
            (STANDARD, 0x0f3c_0013) => {
                style.glow_color = value;
                self.glow = None;
            }
            (BUTTON | RADIO, 0xef3c_000a) => style.tiling = u32::from(value as u8 != 0),
            (IMAGE | ICON, 0x4f3c_4a27) => style.flags = value,
            (IMAGE | ICON, 0x4f3c_4a28) => style.alignment[1] = value,
            (IMAGE | ICON, 0x4f3c_4a29) => style.alignment[0] = value,
            (IMAGE, 0x4f3c_4a2a) | (DIALOG, 0x2f42_e1a3) => style.tiling = value,
            (DIALOG, 0x2f42_e1a2) => style.colors[0] = value,
            // A scalar does not have the required eight elements.
            (ICON, STATE_COLORS) => {}
            (frame_border::CLASS, frame_border::OUTLINE) => {
                let Some(frame) = self.frame.as_mut() else {
                    return false;
                };
                frame.outline = value;
            }
            _ => return false,
        }
        true
    }
}
