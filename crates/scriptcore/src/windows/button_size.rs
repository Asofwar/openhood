//! Intrinsic button size in parent coordinates.
use super::*;

const FLAGS: u32 = 0xeec1_d002;
const TYPE: u32 = 0xeec1_d003;
const BORDER: u32 = 0xeec1_d006;
const FONT: u32 = 0xeec1_b00e;

pub(crate) fn auto_size(handle: u32) {
    resize_with(
        &WINDOWS,
        &send_to_script,
        handle,
        image_frame::button_size,
        |font, caption| {
            let metrics = text::style_metrics(font)?;
            Some([
                metrics.measure(caption, None)?,
                metrics.measure(caption, Some(f32::INFINITY))?,
            ])
        },
    );
}

fn resize_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    image: impl FnOnce(u32) -> Option<[f32; 2]>,
    measure: impl FnOnce(u32, &str) -> Option<[f32; 2]>,
) -> Option<()> {
    let dirty = {
        let mut r = lock(windows);
        let w = r
            .windows
            .get_mut(&handle)
            .filter(|w| family(w) == Family::Button)?;
        std::mem::take(&mut w.loaded_state)
    };
    if dirty {
        grid::change_flag(windows, events, handle, BUTTON_STATE_FLAG, false);
    }
    let (mut area, old, font, caption, border, flags, kind) = {
        let r = lock(windows);
        let w = r.windows.get(&handle)?;
        let area = r.requested(handle)?;
        (
            area,
            w.actual.unwrap_or(area),
            w.word_or(FONT, 1),
            w.string_field(CAPTION_PROPERTY)?.to_owned(),
            r.rect_field(handle, BORDER).unwrap_or_default(),
            w.word_or(FLAGS, 0),
            w.word_or(TYPE, 1),
        )
    };
    let [iw, ih] = image(handle).unwrap_or_default();
    let (width, height) = if caption.is_empty() && iw == 0. && ih == 0. {
        (old[2] - old[0], old[3] - old[1])
    } else {
        let [tw, th] = if caption.is_empty() {
            [0.; 2]
        } else {
            // A missing style or glyph leaves the last usable area intact.
            let [w, h] = measure(font, &caption)?;
            [w + border[0] + border[2], h + border[1] + border[3]]
        };
        let width = if flags & 2 == 0 {
            iw.max(tw)
        } else {
            match kind {
                1 | 2 => iw + tw,
                3 => iw,
                _ => old[2] - old[0],
            }
        };
        (width, ih.max(th))
    };
    area[2] = area[0] + width;
    area[3] = area[1] + height;
    store_area(windows, events, handle, area).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_icon_caption_and_padding_in_the_requested_origin() {
        let mut r = WindowRegistry::new();
        let (handle, _) = r.create(BUTTON_CLASS).unwrap();
        let w = r.windows.get_mut(&handle).unwrap();
        w.set_requested_area([9., 2., 16., 12.]);
        w.properties.extend([
            (FONT, PropertyValue::Unsigned(5)),
            (CAPTION_PROPERTY, PropertyValue::Text("label".to_owned())),
            (BORDER, PropertyValue::Rect([2., 1., 3., 1.])),
        ]);
        let windows = Mutex::new(r);
        add_child(&windows, &|_| {}, MAIN_WINDOW, handle);
        assert_eq!(
            resize_with(&windows, &|_| {}, handle, |_| None, |_, _| None),
            None
        );
        assert_eq!(lock(&windows).requested(handle), Some([9., 2., 16., 12.]));
        for (flags, kind, width) in [(0, 1, 25.), (2, 2, 37.), (2, 3, 12.)] {
            lock(&windows)
                .windows
                .get_mut(&handle)
                .unwrap()
                .properties
                .extend([
                    (FLAGS, PropertyValue::Unsigned(flags)),
                    (TYPE, PropertyValue::Unsigned(kind)),
                ]);
            resize_with(
                &windows,
                &|_| {},
                handle,
                |_| Some([12., 14.]),
                |font, text| {
                    assert_eq!((font, text), (5, "label"));
                    Some([20., 8.])
                },
            )
            .unwrap();
            assert_eq!(
                lock(&windows).requested(handle),
                Some([9., 2., 9. + width, 16.])
            );
        }
    }
}
