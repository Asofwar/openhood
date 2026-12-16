//! Per-state colours and styles on live and retained frame drawables.
use super::*;

pub(super) const CLASS: u32 = 0x030d_54b9;
pub(super) const WIDTH: u32 = 0x030d_0000;
pub(super) const STATES: u32 = 0x030d_0001;
pub(super) const OUTLINE: u32 = 0x030d_0002;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct State {
    pub(super) style: u32,
    pub(super) color: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Border {
    pub(super) states: [State; 8],
    pub(super) width: [f32; 4],
    pub(super) outline: u32,
}

impl Default for Border {
    fn default() -> Self {
        let mut states = [State::default(); 8];
        states[0] = State {
            style: 2,
            color: u32::MAX,
        };
        Self {
            states,
            width: [1.; 4],
            outline: 0xff00_0000,
        }
    }
}

pub(crate) fn access(handle: u32, operation: u32, index: u32, value: u32) -> u32 {
    access_with(&mut lock(&WINDOWS), handle, operation, index, value)
}

fn access_with(r: &mut WindowRegistry, handle: u32, operation: u32, index: u32, value: u32) -> u32 {
    let Some(state) = r
        .drawable_object(handle)
        .and_then(|d| d.frame.as_mut())
        .and_then(|frame| frame.states.get_mut(index as usize))
    else {
        return 0;
    };
    match operation {
        0 => return state.style,
        1 => state.style = value,
        2 => return state.color,
        3 => state.color = value,
        _ => {}
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_retains_its_style_when_the_layout_is_dropped() {
        let graph = parse_layout(
            br#"<graph class="Layout" type="Layout">
            <object clsid="0x4ec1b8d8" id="1">
                <prop propid="0xeec1b007" type="object">
                    <object clsid="0x030d54b9">
                        <prop propid="0x030d0000" type="struct"><struct cls="Borders">
                            <prop propid="1" value="3"/>
                        </struct></prop>
                        <prop propid="0x030d0001" type="struct"><struct>
                            <prop propid="1" value="4"/>
                            <prop propid="2" value="0xffabcd00"/>
                        </struct><struct/><struct>
                            <prop propid="1" value="3"/>
                        </struct></prop>
                        <prop propid="0x030d0002" type="uint32" value="0xff010203"/>
                    </object>
                </prop>
            </object>
        </graph>"#,
        )
        .unwrap();
        let windows = Mutex::new(WindowRegistry::new());
        let layout = build_layout(&windows, &|_| {}, &graph, None).unwrap();
        let mut r = lock(&windows);
        let window = r.exported_window(layout, 1).unwrap();
        let draw = drawable_property_with(&mut r, window, DRAWABLE_PROPERTY, 0).unwrap();
        assert_eq!(r.rect_field(draw, WIDTH), Some([3., 1., 1., 1.]));
        assert_eq!(uint32_field(&r, draw, OUTLINE), Some(0xff01_0203));
        assert_eq!(access_with(&mut r, draw, 0, 0, 0), 4);
        assert_eq!(access_with(&mut r, draw, 2, 0, 0), 0xffab_cd00);
        assert_eq!(access_with(&mut r, draw, 0, 1, 0), 0);
        assert_eq!(access_with(&mut r, draw, 0, 2, 0), 3);
        access_with(&mut r, draw, 1, 6, 8);
        access_with(&mut r, draw, 3, 6, 0xff11_2233);
        r.destroy_layout(layout);
        assert_eq!(access_with(&mut r, draw, 0, 6, 0), 8);
        assert_eq!(access_with(&mut r, draw, 2, 6, 0), 0xff11_2233);
        assert_eq!(access_with(&mut r, draw, 0, 8, 0), 0);
        assert_eq!(access_with(&mut r, draw, 0, 0, 0), 4);
        assert_eq!(access_with(&mut r, window, 0, 0, 0), 0);
    }
}
