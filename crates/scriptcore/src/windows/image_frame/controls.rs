//! The component in a UI draw request selects both a drawable and a local
//! rectangle. Compute geometry after releasing the window registry lock.
use std::collections::BTreeMap;
use std::sync::Mutex;

use oh_dbpf::Tgi;

use crate::ui_image_frame::{UiImageKeyV1, UiImageV1};
use crate::windows::{
    input::SliderParts, PropertyValue, Window, COMBO_BOX_CLASS, DIALOG_CLASS, SCROLLBAR_CLASS,
    SCROLLBAR_MIN, SCROLLBAR_ORIENTATION, SCROLLBAR_TOP, SCROLLBAR_VALUE, SCROLLBAR_VISIBLE,
};

type Size = [f32; 2];
type Rect = [f32; 4];

#[derive(Default)]
enum Kind {
    #[default]
    Plain,
    IconButton,
    Dialog,
    Scrollbar {
        visible: i32,
        minimum_thumb: i32,
    },
    Slider(SliderParts),
    Spinner,
    Combo {
        right: bool,
        hot: Option<usize>,
        pressed: Option<usize>,
    },
}

#[derive(Default)]
pub(super) struct Control {
    kind: Kind,
    size: Size,
    vertical: bool,
    range: [i32; 3],
    pub(super) flags: u32,
    pub(super) state: u32,
}

impl Control {
    pub(super) fn read(window: &Window) -> Self {
        let word = |id| window.properties.get(&id).and_then(PropertyValue::word);
        let num = |id| word(id).unwrap_or_default() as i32;
        let [x, y, r, b] = window.actual.unwrap_or_default();
        let mut result = Self {
            size: [r - x, b - y],
            state: u32::from(window.flags & 2 == 0),
            ..Self::default()
        };
        result.kind = match window.class {
            SCROLLBAR_CLASS => {
                result.vertical = word(SCROLLBAR_ORIENTATION) == Some(2);
                result.range = [num(SCROLLBAR_MIN), num(SCROLLBAR_VALUE), num(SCROLLBAR_TOP)];
                Kind::Scrollbar {
                    visible: num(SCROLLBAR_VISIBLE),
                    minimum_thumb: num(0xeec1_c008),
                }
            }
            0x2f00_bdb3 => {
                // A slider is vertical with a maximum of 256 until a layout or
                // a script says otherwise.
                result.vertical = word(0xeec1_e004) != Some(1);
                let max = word(0xeec1_e003).unwrap_or(256) as i32;
                result.range = [num(0xeec1_e002), num(0xeec1_e001), max];
                Kind::Slider(window.slider)
            }
            0x4f06_3bb3 => {
                result.vertical = word(0xeec1_f006) == Some(2);
                Kind::Spinner
            }
            COMBO_BOX_CLASS => {
                result.flags = word(0xaf58_f7d6).unwrap_or(1);
                Kind::Combo {
                    right: word(0xaf58_f7d3).unwrap_or(1) == 1,
                    hot: window.combo.as_ref().and_then(|s| s.hot),
                    pressed: window.combo.as_ref().and_then(|s| s.pressed),
                }
            }
            DIALOG_CLASS | 0x03aa_4148 => {
                result.flags = word(0xeec2_a002).unwrap_or(0x3f);
                result.state = 0;
                Kind::Dialog
            }
            _ => {
                result.state = window.raw_draw_state();
                if window.icon_button {
                    Kind::IconButton
                } else {
                    Kind::Plain
                }
            }
        };
        if result.vertical {
            result.state |= 0x80;
        }
        result
    }

    pub(super) fn part_state(&self, part: usize) -> u32 {
        if let Kind::Slider(parts) = self.kind {
            // The high bit marks a vertical control, the low bit a disabled one.
            return self.state
                | if self.state & 1 == 0 {
                    parts.state(part)
                } else {
                    0
                };
        }
        if let Kind::Combo { hot, pressed, .. } = self.kind {
            if self.state == 0 {
                if pressed == Some(part) {
                    return 3;
                }
                if hot == Some(part) {
                    return 2;
                }
            }
        }
        self.state
    }

    pub(super) fn order(&self) -> &'static [usize] {
        match self.kind {
            Kind::Scrollbar { .. } => &[0, 4, 3, 1, 6, 2, 5],
            Kind::Slider(_) => &[0, 2, 1],
            Kind::Combo { .. } if self.flags & 2 != 0 => &[0, 1],
            Kind::Combo { .. } | Kind::Spinner | Kind::IconButton => &[0, 1, 2],
            Kind::Dialog if self.flags & 8 != 0 => &[0, 1],
            _ => &[0],
        }
    }

    /// Components are centered across the control axis. A missing arrow gets
    /// at most a third of the track, a missing slider thumb at most a half.
    pub(super) fn regions(&self, mut sizes: [Size; 7]) -> [Rect; 7] {
        let [width, height] = self.size;
        let mut regions = [[0., 0., width, height]; 7];
        let main = usize::from(self.vertical);
        let cross = 1 - main;
        let span = self.size[main];
        let breadth = self.size[cross];
        let along = |start: f32, end: f32, thickness: f32| {
            let offset = (breadth - thickness) * 0.5;
            let far = offset + thickness;
            if self.vertical {
                [offset, start, far, end]
            } else {
                [start, offset, end, far]
            }
        };
        let [min, value, max] = self.range;
        let full = max.saturating_sub(min);
        match self.kind {
            Kind::Scrollbar {
                visible,
                minimum_thumb,
            } => {
                for (index, size) in sizes.iter_mut().enumerate() {
                    if *size == [0.; 2] {
                        *size = self.size;
                        if matches!(index, 1 | 6) {
                            size[main] = breadth.min(span / 3.);
                        }
                    }
                }
                let start = sizes[1][main];
                let end = span - sizes[6][main];
                let track = end - start;
                let (pos, length) = if full > visible && full > 0 {
                    let length = (track * visible as f32 / full as f32).max(minimum_thumb as f32);
                    let range = full.saturating_sub(visible);
                    let value = value.saturating_sub(min).clamp(0, range);
                    let delta =
                        ((track - length) * value as f32 + (range / 2) as f32) / range as f32;
                    (start + delta, length)
                } else {
                    (start, track)
                };
                regions[1] = along(0., start, sizes[1][cross]);
                regions[2] = along(start, pos, sizes[2][cross]);
                regions[3] = along(pos, pos + length, sizes[3][cross]);
                regions[4] = along(start, end, sizes[4][cross]);
                regions[5] = along(pos + length, end, sizes[5][cross]);
                regions[6] = along(end, span, sizes[6][cross]);
            }
            Kind::Slider(_) => {
                let mut thumb = sizes[1];
                if thumb == [0.; 2] {
                    thumb[main] = breadth.min(span * 0.5);
                    thumb[cross] = breadth;
                }
                let travel = span - thumb[main];
                let fraction = if full > 0 {
                    value.saturating_sub(min).clamp(0, full) as f32 / full as f32
                } else {
                    0.
                };
                let mut pos = travel * fraction;
                if self.vertical {
                    pos = travel - pos;
                }
                regions[1] = along(pos, pos + thumb[main], thumb[cross]);
                // A slider without a track image still takes clicks on all of
                // its breadth.
                let track = if sizes[2] == [0.; 2] {
                    breadth
                } else {
                    sizes[2][cross]
                };
                regions[2] = along(0., span, track);
            }
            Kind::Spinner => {
                let (first, last) = if self.vertical { (1, 2) } else { (2, 1) };
                regions[first] = along(0., sizes[first][main], sizes[first][cross]);
                regions[last] = along(span - sizes[last][main], span, sizes[last][cross]);
            }
            Kind::Combo { right, .. } => {
                let pad = (self.flags & 1) as f32;
                let [w, h] = if self.flags & 2 != 0 {
                    [0., height]
                } else if sizes[2] == [0.; 2] {
                    [height.min(width / 3.), height]
                } else {
                    sizes[2]
                };
                let x = if right { width - w - pad } else { pad };
                let y = (height - h) * 0.5;
                regions[2] = [x, y, x + w, y + h];
                regions[1] = if right {
                    [0., 0., x, height]
                } else {
                    [x + w, 0., width, height]
                };
            }
            Kind::Dialog => {
                let pad = if self.flags & 0x20 != 0 { 3. } else { 0. };
                let caption = if self.flags & 8 == 0 {
                    0.
                } else if sizes[1][1] > 0. {
                    sizes[1][1]
                } else {
                    20.
                };
                regions[1] = [pad, pad, width - pad, pad + caption];
                regions[0] = [pad, pad + caption, width - pad, height - pad];
            }
            Kind::Plain | Kind::IconButton => {}
        }
        regions
    }

    pub(super) fn image_regions(&self, layers: &[(usize, UiImageV1)]) -> Option<[Rect; 7]> {
        if matches!(self.kind, Kind::Plain | Kind::IconButton)
            || !self.size.iter().all(|n| n.is_finite() && *n > 0.)
        {
            return None;
        }
        let mut sizes = [[0.; 2]; 7];
        for (index, layer) in layers {
            let mut size = dimensions(layer.key).unwrap_or_default();
            // The active column determines the intrinsic atlas width.
            size[0] *= layer.uv[2] - layer.uv[0];
            sizes[*index] = size;
        }
        Some(self.regions(sizes))
    }

    pub(super) fn position(self, layers: Vec<(usize, UiImageV1)>) -> Vec<UiImageV1> {
        let regions = self.image_regions(&layers);
        layers
            .into_iter()
            .filter_map(|(part, mut image)| {
                if let Some(regions) = &regions {
                    let [l, t, r, b] = regions[part];
                    if !(l < r && t < b) {
                        return None;
                    }
                    image.region = regions[part];
                }
                Some(image)
            })
            .collect()
    }
}

pub(super) fn dimensions(key: UiImageKeyV1) -> Option<Size> {
    // The archive view is immutable after startup. Only installed resource
    // dimensions belong here; a saved portrait has its own request extent.
    static SIZES: Mutex<BTreeMap<Tgi, Size>> = Mutex::new(BTreeMap::new());
    let key = Tgi {
        type_id: key.type_id,
        group: key.group,
        instance: key.instance,
    };
    if key.type_id == 0 {
        return None;
    }
    if let Some(cached) = SIZES.lock().ok()?.get(&key) {
        return Some(*cached);
    }
    let bytes = crate::resources::installed_bytes(key).ok()??;
    let size = image_size(&bytes)?;
    SIZES.lock().ok()?.insert(key, size);
    Some(size)
}

fn image_size(bytes: &[u8]) -> Option<Size> {
    let (width, height) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR") {
        (
            u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?),
            u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?),
        )
    } else {
        oh_formats::texture::parse(bytes)
            .ok()?
            .mips()
            .first()?
            .dimensions()
    };
    (width != 0 && height != 0).then_some([width as f32, height as f32])
}

#[cfg(test)]
#[test]
fn png_dimensions_require_a_complete_nonzero_size() {
    let mut header = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR".to_vec();
    header.extend(1024u32.to_be_bytes());
    header.extend(27u32.to_be_bytes());
    assert_eq!(image_size(&header), Some([1024., 27.]));
    assert_eq!(image_size(&header[..23]), None);
    header[23] = 0;
    assert_eq!(image_size(&header), None);
}
