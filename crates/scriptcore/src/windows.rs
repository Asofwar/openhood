//! Window identity for the headless managed bootstrap.

pub(crate) mod button_size;
pub(crate) mod combo;
#[cfg(test)]
mod create_a_sim;
mod cursor;
mod custom;
pub(crate) mod custom_music;
pub(crate) mod cycling;
pub(crate) mod debug_layout;
mod effects;
mod float_fields;
pub(crate) mod frame_border;
pub(crate) mod grid;
mod hud;
mod image_frame;
pub(crate) mod image_services;
mod images;
pub(crate) mod input;
mod layout_strings;
pub(crate) mod management;
pub(crate) mod map_tags;
pub(crate) mod pick;
mod resolution;
pub(crate) mod scene;
mod scroll_window;
pub(crate) mod services;
mod text;
mod text_edit;
mod thumbnails;
mod tick;
mod triggers;
mod uint32;
pub(crate) mod world_metadata;

pub(crate) use cursor::{
    invalidate_cursor, register_window_cursor, set_override_cursor, window_cursor,
};
use custom::CustomProperty;
pub(crate) use effects::{
    destroy_effect, effect_list, invalidate, new_effect, reset_effect, set_float_property,
    set_vector2_float_from, trigger_effect, vector2_float_into,
};
use effects::{EffectFields, EffectId, Effects};
pub(crate) use image_frame::{image_layers, visit_image_bytes};
pub(crate) use image_services::Late;
#[cfg(native_stubs)]
pub(crate) use images::{composited_image, composited_png, replace_composited_image, retain_image};
pub(crate) use images::{destroy_drawable, destroy_image, image_property, set_image_property};
use images::{
    parse_image_key, DrawableHandle, DrawableObject, ImageObject, ImageSlot, RegisteredImage,
};
pub(crate) use resolution::{physical_area_into, update_resolution};
pub(crate) use text::{effect_headline, text_auto_size};
pub(crate) use thumbnails::{
    cancel_household_invalidations, invalidate_household_images, process_thumbnails,
    thumbnail_image,
};
#[cfg(native_stubs)]
pub(crate) use thumbnails::{
    database_key, effect_thumbnail, image_exists, invalidate_images, packed_image, portrait_target,
    pregeneration_target,
};
pub(crate) use triggers::{activate_trigger_hook, add_trigger_hook, remove_trigger_hook};

use grid::{
    grid_generic_events, GridState, GRID_CELL_GUTTER_PROPERTY, GRID_CLIP_GUTTER_PROPERTY,
    GRID_GUTTERS_PROPERTY,
};

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};

use crate::ui_frame::TEXT_EDIT_CLASS;
use anyhow::{bail, ensure, Context, Result};
use oh_dbpf::Tgi;
use quick_xml::{
    events::{BytesStart, Event},
    Reader,
};

const MAIN_WINDOW: u32 = 1;
const WINDOW_CLASS: u32 = 0x4ec1_b8d8;
const LAYOUT_TYPE: u32 = 0x025c_95b6;

/// The window flags property (`0xEEC1B000`) at `+0x70`.
const FLAGS_PROPERTY: u32 = 0xeec1_b000;
/// The window id property `0xEEC1B001` at `+0x38`.
const ID_PROPERTY: u32 = 0xeec1_b001;
/// The children property `0xEEC1B00B` populates the list at `+0x210`.
const CHILDREN_PROPERTY: u32 = 0xeec1_b00b;
/// The custom control id of a layout proxy (`+0x254` in `Sims3CustomWindow`).
const CUSTOM_CONTROL_ID_PROPERTY: u32 = 0x03aa_2000;
/// The independent control flags word. The managed DisposeOnDetach bit starts set.
const CUSTOM_CONTROL_FLAGS_PROPERTY: u32 = 0x03aa_2001;
/// `WinProcs`: window procedures, among them the anchoring layouts.
const PROCEDURES_PROPERTY: u32 = 0xeec1_b00c;
/// `Area` (`+0x50`), relative to the parent.
const AREA_PROPERTY: u32 = 0xeec1_b005;
/// `ShadeColor` (`+0x1FC`). Its setter requests a redraw.
const SHADE_COLOR_PROPERTY: u32 = 0xeec1_b004;
/// The ordinary draw-state field aliases the button's state word.
const DRAW_STATE_PROPERTY: u32 = 0xeec1_b003;
/// The field at `+0x74` also requests a redraw when set.
const CURSOR_PROPERTY: u32 = 0xeec1_b009;
/// `ButtonStateFlags` uses the button's window state at `+0x78`.
const BUTTON_STATE_PROPERTY: u32 = 0xeec1_d001;
/// The flag a button sets on its first state change.
const BUTTON_STATE_FLAG: u32 = 8;
/// State changes report the new state followed by the old state.
const STATE_MESSAGE: u32 = 0x12;
/// A change to window flag 1 reports whether it is now set.
const VISIBLE_MESSAGE: u32 = 0x21;
/// `Tooltip` (`0xEEC1B00F`).
const TOOLTIP_PROPERTY: u32 = 0xeec1_b00f;
/// `Caption` (`0xEEC1B00A`).
const CAPTION_PROPERTY: u32 = 0xeec1_b00a;
/// The argument of message `0xE` after a caption change.
const CAPTION_CHANGE: i32 = 2;
const BUTTON_CLASS: u32 = 0xeeef_e2c3;
/// `Sims3IconButton` in layouts.
const ICON_BUTTON_CLASS: u32 = 0x0625_69a8;
const SCENE_MANAGER_CLASS: u32 = 0x0396_1f13;
const TEXT_CLASS: u32 = 0x6f15_f51b;
const GRID_CLASS: u32 = 0x6f1f_1aa6;
const SCROLLBAR_CLASS: u32 = 0x8ef3_7d6d;
/// The `Dialog` class in layouts.
const DIALOG_CLASS: u32 = 0x0f0b_8b73;
/// `Value`.
const SCROLLBAR_VALUE: u32 = 0xeec1_c001;
/// The script's target value (`+0x25C`), which has no layout name.
const SCROLLBAR_TARGET: u32 = 0xeec1_c00a;
const SCROLLBAR_MIN: u32 = 0xeec1_c002;
const SCROLLBAR_TOP: u32 = 0xeec1_c003;
const SCROLLBAR_VISIBLE: u32 = 0xeec1_c004;
const SCROLLBAR_ARROW: u32 = 0xeec1_c006;
const SCROLLBAR_ORIENTATION: u32 = 0xeec1_c007;
const SCROLLBAR_FLAGS: u32 = 0xeec1_c009;
/// `ScrollbarFlags` bit 2 snaps the target to the arrow step.
const SCROLLBAR_SNAP: u32 = 2;
/// Signed scroll bar defaults include `Value`, `MinValue`, `TopBoundValue`
/// 0x100, `VisibleRange` 0x10, `PageOverlap` 1, `ArrowDelta` 1, `MinThumbSize`
/// 8 and the target.
const SCROLLBAR_DEFAULTS: [(u32, i32); 8] = [
    (SCROLLBAR_VALUE, 0),
    (SCROLLBAR_MIN, 0),
    (SCROLLBAR_TOP, 0x100),
    (SCROLLBAR_VISIBLE, 0x10),
    (0xeec1_c005, 1),
    (SCROLLBAR_ARROW, 1),
    (0xeec1_c008, 8),
    (SCROLLBAR_TARGET, 0),
];
/// Flags the window constructor stores at `+0x70`.
const NEW_WINDOW_FLAGS: u32 = 0x2003;
/// A child with this flag stays ahead of children added after it.
const LEADING_CHILD: u32 = 0x40;
/// `Sims3CustomWindow`, `Sims3CustomButton` and `Sims3CustomDialog` implement
/// interface `0x03F29FC8` and store their custom control id as a property.
/// Their load hook (slot 6) posts the custom control load event.
const CUSTOM_PROXY_CLASSES: [u32; 3] = [0x03aa_4128, 0x03aa_4138, 0x03aa_4148];
/// `UIManager.CustomControlPreLoad` and `CustomControlLoad`, which the
/// script registers on the main window.
const PRELOAD_EVENT: u32 = 0x0369_97e5;
const LOAD_EVENT: u32 = 0x0369_97e6;
/// The window manager sends an area change before attaching the children, then
/// attach and `0xE`.
const AREA_CHANGE_MESSAGE: u32 = 0xf;
const ATTACH_MESSAGE: u32 = 0x10;
const ATTACHED_FOLLOW_UP_MESSAGE: u32 = 0xe;

/// `UIManager_InitUIHierarchyImpl` in call order. Each entry gives the parent
/// id (0 for the main window), child id and whether to set flag `0x40`.
const UI_HIERARCHY: [(u32, u32, bool); 19] = [
    (0, 0x0372_D500, false),
    (0x0372_D500, 0x0372_D50C, false),
    (0x0372_D500, 0x0372_D511, false),
    (0x0372_D500, 0x0372_D502, false),
    (0x0372_D502, 0x0372_D503, false),
    (0x0372_D500, 0x0372_D50D, false),
    (0x0372_D502, 0x0372_D50B, true),
    (0x0372_D500, 0x0372_D50E, false),
    (0x0372_D500, 0x0372_D504, false),
    (0x0372_D500, 0x0372_D505, false),
    (0x0372_D500, 0x0372_D506, false),
    (0x0372_D500, 0x0372_D50A, false),
    (0x0372_D500, 0x0372_D50F, false),
    (0x0372_D500, 0x0372_D510, false),
    (0x0372_D500, 0x0372_D512, false),
    (0x0372_D500, 0x0372_D507, false),
    (0x0372_D500, 0x0372_D508, false),
    (0x0372_D500, 0x0372_D501, false),
    (0x0372_D501, 0x0372_D509, true),
];

static WINDOWS: LazyLock<Mutex<WindowRegistry>> =
    LazyLock::new(|| Mutex::new(WindowRegistry::new()));

/// The bridge reports handled in bit zero and the hit test result in bit one.
type ScriptEventSink =
    extern "system" fn(u32, u32, u32, u32, i32, i32, i32, f32, f32, f32, f32) -> i32;

static SCRIPT_EVENTS: OnceLock<ScriptEventSink> = OnceLock::new();

/// One pass per timed UI frame, including frames with a paused game clock.
pub(crate) fn advance_ui_frame() {
    input::process();
    tick::process();
    input::settle_buttons(&WINDOWS, &send_to_script);
    text_edit::scroll::advance(&WINDOWS, &send_to_script);
    uint32::scroll::advance();
    grid::refresh_stale(&WINDOWS, &send_to_script);
    effects::advance_ui_frame();
}

/// Runs the UI frame of a session without a world. The frame of a lot does it
/// for all other sessions.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_ui_menu_frame_v1() {
    advance_ui_frame();
}

/// Roots the bridge to `Sims3.UI.UIManager.ProcessEventCallback`. Native
/// events require a live script UI object. The headless host starts posting
/// events once the bridge is rooted.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_ui_enable_events(sink: Option<ScriptEventSink>) -> i32 {
    i32::from(sink.is_some_and(|sink| SCRIPT_EVENTS.set(sink).is_ok()))
}

/// Each script event carries the window whose script receives the event, the
/// event type, the source and destination windows, the three integer
/// arguments and four floats for the window area or local pointer coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
struct UiEvent {
    window: u32,
    kind: u32,
    source: u32,
    destination: u32,
    argument: i32,
    second: i32,
    third: i32,
    area: [f32; 4],
}

fn send_to_script(event: UiEvent) {
    script_reply(event);
}

fn script_reply(event: UiEvent) -> i32 {
    SCRIPT_EVENTS.get().map_or(0, |sink| {
        post(&WINDOWS, event, |event| {
            sink(
                event.window,
                event.kind,
                event.source,
                event.destination,
                event.argument,
                event.second,
                event.third,
                event.area[0],
                event.area[1],
                event.area[2],
                event.area[3],
            )
        })
    })
}

/// The one way of an event to the script. Whatever the event is, the script
/// releases the references taken here: without them a window that only the
/// script holds would go with its layout.
fn post<T>(
    windows: &Mutex<WindowRegistry>,
    event: UiEvent,
    script: impl FnOnce(UiEvent) -> T,
) -> T {
    lock(windows).retain_event(event);
    script(event)
}

struct Window {
    id: u32,
    /// Serial of the last attachment to the manager, independent of ControlID.
    instance: u32,
    flags: u32,
    class: u32,
    /// Icon buttons report the ordinary button class but paint three parts.
    icon_button: bool,
    camera_flash: bool,
    trigger_dispatch: bool,
    cycle: Option<Box<cycling::Renderer>>,
    /// Scene windows report the custom window class but submit a 3D view.
    scene_manager: bool,
    scene: Option<Box<scene::Scene>>,
    /// `UIManager_GetCustomControlIDImpl`.
    custom: u32,
    /// Only a SceneWindow owns a pick record. Lookup references do not own it.
    scene_pick: Option<Box<pick::Snapshot>>,
    /// Created by a factory that the script registered for this class id.
    factory: bool,
    /// `+0x254` of a factory window: its attach handler ran before.
    loaded: bool,
    attached: bool,
    /// Owners outside the parent/child links.
    layout_refs: usize,
    script_refs: usize,
    children: Vec<u32>,
    /// Event types registered with the script window procedure.
    events: BTreeSet<u32>,
    tick_slot: Option<u64>,
    /// Factory window properties (`+0x258`) map each id to a value type and a
    /// pair of accessor delegates.
    custom_properties: BTreeMap<u32, CustomProperty>,
    /// Custom layout fields in document order, drained after the first load.
    pending_properties: Vec<custom::Pending>,
    /// Scalar layout fields by property id.
    properties: BTreeMap<u32, PropertyValue>,
    parent: Option<u32>,
    /// The layout gave the window procedures (`WinProcs`), such as anchoring
    /// layouts, which move the window when its parent's area changes.
    procedures: bool,
    /// The layout procedures in list order, as far as OpenHood knows them.
    layouts: Vec<LayoutProc>,
    /// How many of `layouts` run before the script procedure. The list puts a
    /// new procedure in front of those of its priority, and all have the same
    /// one, so the script comes before every layout read from a resource.
    before_script: usize,
    /// The area in use (`+0x40`), in the parent's coordinates. `None` when
    /// OpenHood cannot tell it.
    actual: Option<[f32; 4]>,
    /// A native window in the UI hierarchy inherits its parent's area.
    native: bool,
    /// Layout dirty byte for a button (`+0x254`), grid (`+0x258`) or scroll
    /// bar (`+0x28C`). Construction sets it with window flag 8. A draw pass
    /// clears both until the next change. The headless host never draws, so
    /// the byte stays set.
    loaded_state: bool,
    /// The scroll bar's clamped target (`+0x258`), initially 0.
    scroll_target: i32,
    scroll_motion: Option<uint32::scroll::Motion>,
    /// The draw state (`+0x78`) of a window without the button's state
    /// property: 0 from the window constructor.
    draw_state: u32,
    /// The grid's scroll and selection state.
    grid: GridState,
    combo: Option<Box<combo::State>>,
    slider: input::SliderParts,
}

impl Window {
    fn has_unknown_layout(&self) -> bool {
        self.layouts
            .iter()
            .any(|p| matches!(p, LayoutProc::Other | LayoutProc::NonEffect))
    }

    fn string_field(&self, property: u32) -> Option<&str> {
        match self.properties.get(&property) {
            Some(PropertyValue::Text(text)) => Some(text),
            None if matches!(property, CAPTION_PROPERTY | TOOLTIP_PROPERTY) => Some(""),
            _ => None,
        }
    }

    /// A new procedure goes first, ahead of the script's too.
    fn insert_procedure(&mut self, procedure: LayoutProc) {
        self.layouts.insert(0, procedure);
        self.before_script += 1;
        self.procedures = true;
    }

    /// Remove procedures and keep the script's place among the rest.
    fn retain_procedures(&mut self, keep: impl Fn(&LayoutProc) -> bool) {
        self.before_script = self.layouts[..self.before_script]
            .iter()
            .filter(|&layout| keep(layout))
            .count();
        self.layouts.retain(keep);
    }

    fn remove_trigger_procedures(&mut self) -> bool {
        let count = self.layouts.len();
        self.retain_procedures(|layout| !matches!(layout, LayoutProc::Hook { .. }));
        if self.layouts.len() == count {
            return false;
        }
        self.procedures = !self.layouts.is_empty();
        true
    }
}

/// A window procedure from a layout's `WinProcs` list.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LayoutProc<E = EffectId> {
    /// `SimpleLayout` (`0x2F418D72`) uses `Anchor` bits 8 right, 4 left, 2
    /// bottom and 1 top. The default is 5.
    Simple(u8),
    /// `CenterInParentLayout` (`0x5F1863A5`) defaults `VerticalSpacing` to
    /// 0.5.
    Center(f32),
    /// `HudLayout` (`0x1C9302DD`) uses the `SimpleLayout` anchor bits and the
    /// design size of the parent (`Dimensions`). Defaults are `Anchor` 5 and
    /// 1024 by 768.
    Hud { anchor: u8, dimensions: [f32; 2] },
    /// `ProportionalLayout` (`0xAF3DF411`) adds `Proportions` of the parent's
    /// width and height to the left, top, right and bottom edges. All default
    /// to zero.
    Proportional([f32; 4]),
    /// Layouts carry the initial fields. Installed procedures name a shared
    /// object whose lifetime is independent of the script's registrations.
    Effect(E),
    /// `UIManager_SetupScrollbarsImpl` adds `ScrollWindow` (`0x034DEC59`). It
    /// stores the modes for bars `0x8EF24284` and `0x8EF24283` at `+0x10` and
    /// `+0x14`, reports flags `0x88` and ignores message 0xF.
    Scroll([u32; 2]),
    /// The trigger manager shares two procedures. The one at `+0x3D0` (`keys`
    /// false, flags `0x400`) removes hooks on detach. The other is at `+0x3D4`
    /// (`keys` true, flags `0x40`). Neither receives message 0xF.
    Hook { keys: bool },
    /// A class that exposes neither effect interface. Its geometry and
    /// message handlers are still unknown to the layout engine.
    NonEffect,
    /// Any other procedure.
    Other,
}

/// The value field of the layouts (`Anchor`, `VerticalSpacing`).
const LAYOUT_VALUE_PROPERTY: u32 = 0x0f3d_0000;
/// `HudLayout`'s `Dimensions`.
const LAYOUT_DIMENSIONS_PROPERTY: u32 = 0x0f3d_0001;
/// An effect's `Time`, which `EffectBase.Duration` reads.
const EFFECT_TIME_PROPERTY: u32 = 0x4f2b_0000;

impl LayoutProc<EffectFields> {
    fn new(class: Option<u32>) -> Self {
        match class {
            Some(0x2f41_8d72) => Self::Simple(5),
            Some(0x5f18_63a5) => Self::Center(0.5),
            Some(0x1c93_02dd) => Self::Hud {
                anchor: 5,
                dimensions: [1024.0, 768.0],
            },
            Some(0xaf3d_f411) => Self::Proportional([0.0; 4]),
            // CascadeEffect, PerspectiveEffect, BillboardEffect and
            // FloatingLayout only inherit the common WinProc interfaces.
            Some(0x0f90_a5ae | 0xcf2b_2ad6 | 0x0486_5278 | 0xaf02_3d64) => Self::NonEffect,
            _ => class
                .and_then(EffectFields::new)
                .map_or(Self::Other, Self::Effect),
        }
    }

    /// A property of the procedure object. A value that does not parse
    /// leaves the procedure unknown.
    fn with_property(self, property: u32, text: &str) -> Self {
        let text = text.trim();
        match (self, property) {
            (Self::Effect(mut fields), _) => fields
                .parse(property, text)
                .map_or(Self::Other, |()| Self::Effect(fields)),
            (Self::Simple(_), LAYOUT_VALUE_PROPERTY) => {
                text.parse().map_or(Self::Other, Self::Simple)
            }
            (Self::Center(_), LAYOUT_VALUE_PROPERTY) => {
                text.parse().map_or(Self::Other, Self::Center)
            }
            (Self::Hud { dimensions, .. }, LAYOUT_VALUE_PROPERTY) => text
                .parse()
                .map_or(Self::Other, |anchor| Self::Hud { anchor, dimensions }),
            (Self::Proportional(_), LAYOUT_VALUE_PROPERTY) => {
                let values: Option<Vec<f32>> = text
                    .split(',')
                    .map(|part| part.trim().parse().ok())
                    .collect();
                values
                    .and_then(|values| <[f32; 4]>::try_from(values).ok())
                    .map_or(Self::Other, Self::Proportional)
            }
            (Self::Hud { anchor, .. }, LAYOUT_DIMENSIONS_PROPERTY) => {
                let values: Option<Vec<f32>> = text
                    .split(',')
                    .map(|part| part.trim().parse().ok())
                    .collect();
                match values.as_deref() {
                    Some(&[width, height]) => Self::Hud {
                        anchor,
                        dimensions: [width, height],
                    },
                    _ => Self::Other,
                }
            }
            (other, _) => other,
        }
    }
}

impl LayoutProc {
    /// On message `0xF`, apply the layout against the parent's area (slot
    /// `0x14`), then clamp the right and bottom edges to keep width and height
    /// nonnegative.
    fn apply(self, parent: Option<[f32; 4]>, area: &mut [f32; 4]) -> Option<()> {
        match self {
            Self::Simple(anchor) => simple_layout(anchor, parent?, area),
            Self::Center(spacing) => center_layout(spacing, parent?, area),
            Self::Hud { anchor, dimensions } => hud_layout(anchor, dimensions, parent?, area),
            Self::Proportional(proportions) => proportional_layout(proportions, parent?, area),
            // Message 0xF does not reach a layout handler, so nothing is
            // clamped either.
            Self::Effect(_) => return Some(()),
            // `ScrollWindow` receives 0xF (flags `0x88 & 0x108`) and passes it
            // on unhandled.
            Self::Scroll(_) | Self::Hook { .. } => return Some(()),
            Self::Other | Self::NonEffect => return None,
        }
        if area[0] > area[2] {
            area[2] = area[0];
        }
        if area[1] > area[3] {
            area[3] = area[1];
        }
        Some(())
    }
}

/// On each axis, the far anchor shifts the far edge by the parent's extent.
/// The near edge follows unless anchored. With neither anchor, subtract the
/// parent's near edge from both edges.
fn simple_axis(far: bool, near: bool, parent: [f32; 2], edges: [&mut f32; 2]) {
    let [low, high] = edges;
    if far {
        *high += parent[1] - parent[0];
        if !near {
            *low += parent[1] - parent[0];
        }
    } else if !near {
        *low -= parent[0];
        *high -= parent[0];
    }
}

fn simple_layout(anchor: u8, parent: [f32; 4], area: &mut [f32; 4]) {
    let [left, top, right, bottom] = area;
    simple_axis(
        anchor & 8 != 0,
        anchor & 4 != 0,
        [parent[0], parent[2]],
        [left, right],
    );
    simple_axis(
        anchor & 2 != 0,
        anchor & 1 != 0,
        [parent[1], parent[3]],
        [top, bottom],
    );
}

/// `cvttss2si`: truncation toward zero, `i32::MIN` when out of range.
#[allow(clippy::cast_possible_truncation)]
fn truncate(value: f32) -> i32 {
    if value.is_nan() || !(-2_147_483_648.0..2_147_483_648.0).contains(&value) {
        i32::MIN
    } else {
        value as i32
    }
}

/// `ProportionalLayout` shifts each edge by its share of the parent's width or
/// height, in order from left to right, then top to bottom.
fn proportional_layout(proportions: [f32; 4], parent: [f32; 4], area: &mut [f32; 4]) {
    let width = parent[2] - parent[0];
    let height = parent[3] - parent[1];
    area[0] += width * proportions[0];
    area[2] += width * proportions[2];
    area[1] += height * proportions[1];
    area[3] += height * proportions[3];
}

/// `HudLayout` skips empty parents. The right anchor (8) shifts the right edge
/// by the parent width minus the `Dimensions` width. The left edge follows
/// unless anchored (4). The bottom (2) and top (1) anchors do the same
/// vertically.
fn hud_layout(anchor: u8, dimensions: [f32; 2], parent: [f32; 4], area: &mut [f32; 4]) {
    let [left, top, right, bottom] = parent;
    if left >= right || top >= bottom {
        return;
    }
    if anchor & 8 != 0 {
        let shift = (right - left) - dimensions[0];
        area[2] += shift;
        if anchor & 4 == 0 {
            area[0] += shift;
        }
    }
    if anchor & 2 != 0 {
        let shift = (bottom - top) - dimensions[1];
        area[3] += shift;
        if anchor & 1 == 0 {
            area[1] += shift;
        }
    }
}

/// `CenterInParentLayout` skips empty parents. Move by half the free width and
/// the free height times spacing, subtracting the area's near edges and
/// truncating to whole units.
#[allow(clippy::cast_precision_loss)]
fn center_layout(spacing: f32, parent: [f32; 4], area: &mut [f32; 4]) {
    if parent[0] >= parent[2] || parent[1] >= parent[3] {
        return;
    }
    let dx = truncate(((parent[2] - parent[0]) - (area[2] - area[0])) * 0.5 - area[0]) as f32;
    let dy = truncate(((parent[3] - parent[1]) - (area[3] - area[1])) * spacing - area[1]) as f32;
    area[0] += dx;
    area[1] += dy;
    area[2] += dx;
    area[3] += dy;
}

/// A scalar window field as the layout writes it.
#[derive(Clone, Debug, PartialEq)]
enum PropertyValue {
    Unsigned(u32),
    Signed(i32),
    I8(i8),
    I16(i16),
    I64(i64),
    U8(u8),
    U16(u16),
    U64(u64),
    Float(f32),
    Rect([f32; 4]),
    Point([f32; 2]),
    Bool(bool),
    Text(String),
    /// A string array field such as the `ValueList` of a combo box.
    TextList(Vec<String>),
    /// State-dependent colours of a button or a selection list.
    ControlColors([u32; 8]),
    /// TreeView has one more state than the button palette.
    TreeColors([u32; 9]),
    /// A window drawable object from the layout.
    Drawable(Box<DrawableObject>),
}

impl PropertyValue {
    /// The four bytes `UIManager_GetUInt32PropertyImpl` reads from the
    /// start of a 32-bit integer field.
    fn word(&self) -> Option<u32> {
        match *self {
            Self::Unsigned(value) => Some(value),
            Self::Signed(value) => Some(value as u32),
            _ => None,
        }
    }
}

impl Window {
    fn state_word(&self) -> Option<u32> {
        match self
            .properties
            .get(&BUTTON_STATE_PROPERTY)
            .or_else(|| self.properties.get(&DRAW_STATE_PROPERTY))
        {
            Some(value) => value.word(),
            None => Some(self.draw_state),
        }
    }

    fn store_state(&mut self, state: u32) {
        self.draw_state = state;
        if let Some(field) = self.properties.get_mut(&DRAW_STATE_PROPERTY) {
            *field = PropertyValue::Signed(state as i32);
        }
        if family(self) == Family::Button || self.properties.contains_key(&BUTTON_STATE_PROPERTY) {
            self.properties
                .insert(BUTTON_STATE_PROPERTY, PropertyValue::Unsigned(state));
        }
    }

    fn new(class: u32) -> Self {
        // Controls that need an initial layout start with window flag 8.
        // Dialogs and derived classes also set flag 4.
        let dirty = matches!(
            class,
            BUTTON_CLASS
                | 0x03aa_4138
                | GRID_CLASS
                | SCROLLBAR_CLASS
                | DIALOG_CLASS
                | 0x03aa_4148
                | uint32::MESSAGE_DIALOG
                | uint32::SLIDER
                | uint32::SPINNER
                | COMBO_BOX_CLASS
        );
        let properties = if class == SCROLLBAR_CLASS {
            SCROLLBAR_DEFAULTS
                .iter()
                .map(|&(property, value)| (property, PropertyValue::Signed(value)))
                .chain([
                    (SCROLLBAR_ORIENTATION, PropertyValue::Unsigned(2)),
                    (SCROLLBAR_FLAGS, PropertyValue::Unsigned(0)),
                ])
                .collect()
        } else {
            BTreeMap::new()
        };
        Self {
            id: 0,
            instance: 0,
            flags: NEW_WINDOW_FLAGS
                | if dirty { BUTTON_STATE_FLAG } else { 0 }
                | if matches!(class, DIALOG_CLASS | 0x03aa_4148 | uint32::MESSAGE_DIALOG) {
                    4
                } else {
                    0
                },
            class,
            icon_button: false,
            camera_flash: false,
            trigger_dispatch: false,
            cycle: None,
            scene_manager: false,
            scene: None,
            custom: 0,
            scene_pick: None,
            factory: false,
            loaded: false,
            attached: false,
            layout_refs: 0,
            script_refs: 0,
            children: Vec::new(),
            events: BTreeSet::new(),
            tick_slot: None,
            custom_properties: BTreeMap::new(),
            pending_properties: Vec::new(),
            properties,
            parent: None,
            procedures: false,
            layouts: Vec::new(),
            before_script: 0,
            actual: None,
            native: false,
            loaded_state: dirty,
            scroll_target: 0,
            scroll_motion: None,
            draw_state: 0,
            grid: GridState::default(),
            combo: (class == COMBO_BOX_CLASS).then(Box::default),
            slider: input::SliderParts::default(),
        }
    }
}

/// A read layout: its exported windows and the windows directly under its
/// graph, which it holds (`+0xB0`).
#[derive(Default)]
struct Layout {
    exports: BTreeMap<i32, u32>,
    top: Vec<u32>,
    /// Only links made by the loader are undone on shutdown.
    parent: Option<u32>,
}

impl Layout {
    fn owners(&self) -> impl Iterator<Item = u32> + '_ {
        self.top.iter().copied().chain(self.parent)
    }
}

struct WindowRegistry {
    scene_draw: SceneDraw,
    next: u32,
    next_instance: u32,
    layouts: BTreeMap<u32, Layout>,
    windows: BTreeMap<u32, Window>,
    /// Class ids registered by `UIManager_RegisterCustomControlFactoryImpl`.
    factories: BTreeSet<u32>,
    /// Shared by every grid in this UI manager, including reentrant calls.
    grid_layout_depth: u8,
    grid_text: grid::cell_text::Tables,
    debug_names: debug_layout::Names,
    cursor: cursor::Manager,
    input: input::Input,
    /// Active modal last. This is a routing stack, not window ownership.
    modals: Vec<u32>,
    /// Each registration holds the window until replacement or removal.
    cursors: BTreeMap<u32, (u32, [i32; 2])>,
    triggers: triggers::Manager,
    ticks: tick::TickList,
    effects: Effects,
    map_tags: Option<map_tags::Manager>,
    anchors: BTreeMap<u32, map_tags::Anchors>,
    /// Drawables that `UIManager_GetDrawablePropertyImpl` registered in the
    /// handle table, with the object that holds each.
    drawables: BTreeMap<u32, DrawableHandle>,
    /// Image and hit mask objects registered in the handle table.
    images: BTreeMap<u32, RegisteredImage>,
}

impl WindowRegistry {
    fn new() -> Self {
        let mut main = Window::new(WINDOW_CLASS);
        main.attached = true;
        main.trigger_dispatch = true;
        main.instance = 1;
        Self {
            scene_draw: SceneDraw {
                visible: true,
                next: None,
            },
            next: MAIN_WINDOW + 1,
            next_instance: 2,
            layouts: BTreeMap::new(),
            windows: BTreeMap::from([(MAIN_WINDOW, main)]),
            factories: BTreeSet::new(),
            grid_layout_depth: 0,
            grid_text: BTreeMap::new(),
            debug_names: debug_layout::Names::default(),
            cursor: cursor::Manager::default(),
            input: input::Input::default(),
            modals: Vec::new(),
            cursors: BTreeMap::new(),
            triggers: triggers::Manager::default(),
            ticks: tick::TickList::default(),
            effects: Effects::default(),
            map_tags: None,
            anchors: BTreeMap::new(),
            drawables: BTreeMap::new(),
            images: BTreeMap::new(),
        }
    }

    /// The requested area (`+0x50`) comes from the layout or the latest
    /// setter. New windows default to zero.
    fn requested(&self, handle: u32) -> Option<[f32; 4]> {
        let window = self.windows.get(&handle)?;
        match window.properties.get(&AREA_PROPERTY) {
            Some(PropertyValue::Rect(rect)) => Some(*rect),
            Some(_) => None,
            None => (handle != MAIN_WINDOW
                && !window.native
                && !matches!(family(window), Family::Other))
            .then_some([0.0; 4]),
        }
    }

    /// Start with the requested area. An attached window's procedures adjust
    /// it against the parent's actual area.
    fn placed(&self, handle: u32) -> Option<[f32; 4]> {
        self.adjusted(handle, self.requested(handle)?, false)
            .and_then(|area| self.adjusted(handle, area, true))
    }

    /// Run the procedures before the script's (`after_script` false) or those
    /// after it over `area`.
    fn adjusted(&self, handle: u32, mut area: [f32; 4], after_script: bool) -> Option<[f32; 4]> {
        let window = self.windows.get(&handle)?;
        if window.attached && window.procedures {
            if window.layouts.is_empty() {
                return None;
            }
            // Only a positioning procedure reads the parent. The main window
            // can have a trigger hook, but never has a parent.
            let parent = window.parent.and_then(|id| self.windows.get(&id)?.actual);
            let (before, after) = window.layouts.split_at(window.before_script);
            for layout in if after_script { after } else { before } {
                if let LayoutProc::Effect(id) = layout {
                    self.effects.grow(*id, &mut area);
                } else {
                    layout.apply(parent, &mut area)?;
                }
            }
        }
        Some(area)
    }

    /// Store the requested area after applying window procedures.
    fn place(&mut self, handle: u32) {
        let actual = self.placed(handle);
        if let Some(window) = self.windows.get_mut(&handle) {
            window.actual = actual;
        }
    }

    /// Bit 4 of `+0x1F9` records window flag `0x400` on an ancestor. Propagate
    /// it when adding a child or changing flags.
    fn ancestor_follows(&self, handle: u32) -> bool {
        let mut current = self.windows.get(&handle).and_then(|window| window.parent);
        while let Some(parent) = current {
            let Some(window) = self.windows.get(&parent) else {
                return false;
            };
            if window.flags & 0x400 != 0 {
                return true;
            }
            current = window.parent;
        }
        false
    }

    /// A child follows parent resizes with window flag `0x800`, bit 4 of
    /// `+0x1F9` or bit `0x80` of `+0x1F8`. A procedure sets the last bit when
    /// its flags (slot `0x14`) include `0x100`. Layouts report `0x108`,
    /// effects other than `Grow` lack that bit, and the script procedure
    /// reports 0. Return `None` if an unknown procedure decides the result.
    fn follows_resize(&self, child: u32) -> Option<bool> {
        let window = self.windows.get(&child)?;
        if window.flags & 0x800 != 0 || self.ancestor_follows(child) {
            return Some(true);
        }
        if !window.procedures {
            return Some(false);
        }
        let layout = window.layouts.iter().any(|layout| {
            self.effects.is_grow(layout)
                || matches!(
                    layout,
                    LayoutProc::Simple(_)
                        | LayoutProc::Center(_)
                        | LayoutProc::Hud { .. }
                        | LayoutProc::Proportional(_)
                )
        });
        if layout {
            Some(true)
        } else if window.has_unknown_layout() {
            None
        } else {
            Some(false)
        }
    }

    /// After the area message, a resize repositions only children that follow
    /// resizes. Other areas stay relative to the parent. A move without
    /// resizing repositions children only with bit 4 of `+0x1F9` set. Return
    /// the children to reposition. Without a window manager (`+0x30`), only
    /// copy the area.
    fn children_after_move(&mut self, handle: u32, old: Option<[f32; 4]>) -> Vec<u32> {
        let Some(window) = self.windows.get(&handle) else {
            return Vec::new();
        };
        if !window.attached {
            return Vec::new();
        }
        let new = window.actual;
        let children = window.children.clone();
        let resized = match (old, new) {
            (Some(old), Some(new)) => {
                old[2] - old[0] != new[2] - new[0] || old[3] - old[1] != new[3] - new[1]
            }
            _ => true,
        };
        if !resized {
            let moved = old.map(|o| o[..2] != new.unwrap_or_default()[..2]) == Some(true);
            return if moved && self.ancestor_follows(handle) {
                children
            } else {
                Vec::new()
            };
        }
        let mut again = Vec::new();
        for child in children {
            match self.follows_resize(child) {
                Some(true) => again.push(child),
                Some(false) => {}
                None => self.forget(child),
            }
        }
        again
    }

    fn forget(&mut self, handle: u32) {
        let Some(window) = self.windows.get_mut(&handle) else {
            return;
        };
        window.actual = None;
        for child in window.children.clone() {
            self.forget(child);
        }
    }

    fn rect_field(&self, handle: u32, property: u32) -> Option<[f32; 4]> {
        if property == frame_border::WIDTH {
            return Some(self.frame_border(handle)?.width);
        }
        if let Some(PropertyValue::Rect(rect)) = self.effects.read(handle, property) {
            return Some(rect);
        }
        match self.windows.get(&handle)?.properties.get(&property)? {
            PropertyValue::Rect(rect) => Some(*rect),
            _ => None,
        }
    }

    /// Walk the child list from the head (`+0x20C`) by index. Negative or
    /// out-of-range indices yield no window.
    fn child_at(&self, handle: u32, index: u32) -> Option<u32> {
        let index = usize::try_from(i32::try_from(index).ok()?).ok()?;
        self.windows.get(&handle)?.children.get(index).copied()
    }

    /// `MoveDrawOrder` moves a child to the front or back of its group.
    /// Children with flag `0x40` always form the leading group. Moving a
    /// regular child to the front puts it just after that group.
    fn move_draw_order(&mut self, handle: u32, front: bool) -> Option<()> {
        let parent = self.windows.get(&handle)?.parent?;
        let leading = |windows: &BTreeMap<u32, Window>, child: &u32| {
            windows
                .get(child)
                .is_some_and(|window| window.flags & LEADING_CHILD != 0)
        };
        let own = leading(&self.windows, &handle);
        let mut children = self.windows.get(&parent)?.children.clone();
        children.retain(|&child| child != handle);
        let position = match (front, own) {
            (true, true) => 0,
            (true, false) | (false, true) => children
                .iter()
                .position(|child| !leading(&self.windows, child))
                .unwrap_or(children.len()),
            (false, false) => children.len(),
        };
        children.insert(position, handle);
        self.windows.get_mut(&parent)?.children = children;
        Some(())
    }

    fn attach_instance(&mut self, handle: u32) -> Option<&mut Window> {
        let window = self.windows.get_mut(&handle)?;
        window.attached = true;
        window.instance = self.next_instance;
        self.next_instance = self.next_instance.wrapping_add(1);
        Some(window)
    }

    fn instance_id(&self, handle: u32) -> u32 {
        self.windows
            .get(&handle)
            .map_or(0, |window| window.instance)
    }

    fn allocate(&mut self) -> Option<u32> {
        let handle = self.next;
        self.next = handle.checked_add(1)?;
        Some(handle)
    }

    /// Insert before the first child without flag 0x40.
    fn insert_child(&mut self, parent: u32, child: u32) -> Option<()> {
        let siblings = &self.windows.get(&parent)?.children;
        let position = siblings
            .iter()
            .position(|sibling| {
                self.windows
                    .get(sibling)
                    .map_or(true, |window| window.flags & LEADING_CHILD == 0)
            })
            .unwrap_or(siblings.len());
        self.windows
            .get_mut(&parent)?
            .children
            .insert(position, child);
        if let Some(window) = self.windows.get_mut(&child) {
            window.parent = Some(parent);
        }
        Some(())
    }

    /// Use the main window for parent id 0, otherwise search recursively from
    /// it. Give the new window the parent's area, its own id, flags `0x10` and
    /// `0x4000`, and optionally `0x40`.
    fn add_native(&mut self, parent_id: u32, id: u32, leading: bool) -> Option<u32> {
        let parent = if parent_id == 0 {
            MAIN_WINDOW
        } else {
            self.child(MAIN_WINDOW, parent_id, true)?
        };
        let attached = self.windows.get(&parent)?.attached;
        let handle = self.allocate()?;
        let mut window = Window::new(WINDOW_CLASS);
        window.id = id;
        window.flags |= 0x10 | 0x4000 | if leading { LEADING_CHILD } else { 0 };
        window.native = true;
        window.actual = self.windows.get(&parent)?.actual;
        if let Some(area) = window.actual {
            window.set_requested_area(area);
        }
        self.windows.insert(handle, window);
        self.insert_child(parent, handle)?;
        if attached {
            self.attach_instance(handle)?;
        }
        Some(handle)
    }

    /// Search in child list order. Recursive searches visit each subtree
    /// before the next sibling.
    fn child(&self, handle: u32, id: u32, recursive: bool) -> Option<u32> {
        for &child in &self.windows.get(&handle)?.children {
            if self
                .windows
                .get(&child)
                .is_some_and(|window| window.id == id)
            {
                return Some(child);
            }
            if recursive {
                if let Some(found) = self.child(child, id, true) {
                    return Some(found);
                }
            }
        }
        None
    }

    /// The layout reader uses a registered script factory for the class id
    /// when available. `Sims3IconButton` (`0x062569A8`) runs the button
    /// constructor and keeps the button's class id and setters. It overrides
    /// only drawing (slot `0x24`).
    fn create(&mut self, class: u32) -> Option<(u32, bool)> {
        let handle = self.allocate()?;
        let factory = self.factories.contains(&class);
        let mut window = Window::new(match class {
            ICON_BUTTON_CLASS if !factory => BUTTON_CLASS,
            SCENE_MANAGER_CLASS if !factory => CUSTOM_PROXY_CLASSES[0],
            class => class,
        });
        window.factory = factory;
        window.icon_button = !factory && class == ICON_BUTTON_CLASS;
        window.scene_manager = !factory && class == SCENE_MANAGER_CLASS;
        if window.factory {
            // A factory window uses its class id as its custom control id.
            window.custom = class;
        }
        let factory = window.factory;
        let grid = window.class == GRID_CLASS && !factory;
        self.windows.insert(handle, window);
        if grid {
            self.add_grid_cell_window(handle)?;
        }
        Some((handle, factory))
    }

    fn register_delegates(&mut self, handle: u32, property: u32, entry: CustomProperty) {
        if let Some(window) = self.windows.get_mut(&handle).filter(|w| w.factory) {
            window.custom_properties.entry(property).or_insert(entry);
        }
    }

    fn set_layout_property(&mut self, handle: u32, property: u32, value: u32) {
        let Some(window) = self.windows.get_mut(&handle) else {
            return;
        };
        match property {
            ID_PROPERTY => window.id = value,
            FLAGS_PROPERTY => window.flags = value,
            CUSTOM_CONTROL_ID_PROPERTY if CUSTOM_PROXY_CLASSES.contains(&window.class) => {
                window.custom = value;
            }
            _ => {}
        }
    }

    fn add_layout(&mut self, layout: Layout) -> Option<u32> {
        let handle = self.allocate()?;
        for owner in layout.owners() {
            self.windows.get_mut(&owner)?.layout_refs += 1;
        }
        self.layouts.insert(handle, layout);
        Some(handle)
    }

    fn retain_result(&mut self, result: Option<u32>) -> u32 {
        let Some(handle) = result else {
            return 0;
        };
        let Some(window) = self.windows.get_mut(&handle) else {
            return 0;
        };
        if handle != MAIN_WINDOW {
            window.script_refs += 1;
        }
        handle
    }

    /// ProcessEventCallback releases the recipient. Each non-null source
    /// and destination is also passed to a separate managed wrapper.
    fn retain_event(&mut self, event: UiEvent) {
        for handle in [event.window, event.source, event.destination] {
            if handle != 0 {
                self.retain_result(Some(handle));
            }
        }
    }

    fn release_result(&mut self, handle: u32) {
        let Some(window) = self.windows.get_mut(&handle) else {
            return;
        };
        if window.script_refs != 0 {
            window.script_refs -= 1;
            if window.script_refs == 0 && window.parent.is_none() {
                self.release_windows(vec![handle]);
            }
        }
    }

    /// `UIManager_DestroyLayoutImpl` drops the last layout reference and
    /// releases the graph. An unparented top window goes with its subtree.
    /// Return false for a handle without a layout.
    fn destroy_layout(&mut self, layout: u32) -> bool {
        let Some(layout) = self.layouts.remove(&layout) else {
            return false;
        };
        self.release_layout_windows(layout);
        true
    }

    fn release_layout_windows(&mut self, layout: Layout) {
        for owner in layout.owners() {
            if let Some(window) = self.windows.get_mut(&owner) {
                window.layout_refs -= 1;
            }
        }
        self.release_windows(layout.owners().collect());
    }

    fn release_windows(&mut self, mut candidates: Vec<u32>) {
        while let Some(handle) = candidates.pop() {
            if handle == MAIN_WINDOW
                || self.cursors.values().any(|(owner, _)| *owner == handle)
                || !self.windows.get(&handle).is_some_and(|window| {
                    window.parent.is_none() && window.layout_refs == 0 && window.script_refs == 0
                })
            {
                continue;
            }
            if let Some(mut window) = self.windows.remove(&handle) {
                self.modals.retain(|&h| h != handle);
                self.grid_text.remove(&handle);
                self.debug_names.forget(handle);
                services::window_shutdown(handle);
                self.ticks.remove(&window);
                self.release_anchor(handle);
                self.release_window_effects(handle, &window);
                self.release_window_drawables(&mut window);
                self.triggers.forget(handle);
                self.cursor.forget_window(handle);
                self.input.forget(handle);
                for child in window.children {
                    if let Some(window) = self.windows.get_mut(&child) {
                        window.parent = None;
                        candidates.push(child);
                    }
                }
            }
        }
    }

    fn exported_window(&self, layout: u32, export_id: i32) -> Option<u32> {
        self.layouts.get(&layout)?.exports.get(&export_id).copied()
    }

    fn proxy(&self, handle: u32) -> bool {
        self.windows
            .get(&handle)
            .is_some_and(|window| CUSTOM_PROXY_CLASSES.contains(&window.class))
    }

    fn registered(&self, handle: u32, kind: u32) -> bool {
        self.windows
            .get(&handle)
            .is_some_and(|window| window.events.contains(&kind))
    }
}

/// Script handlers run while no lock is held: they call back into the
/// window natives.
fn lock(windows: &Mutex<WindowRegistry>) -> MutexGuard<'_, WindowRegistry> {
    windows
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn load_event(kind: u32, source: u32) -> UiEvent {
    UiEvent {
        window: MAIN_WINDOW,
        kind,
        source,
        destination: 0,
        argument: 0,
        second: 0,
        third: 0,
        area: [0.0; 4],
    }
}

fn window_event(handle: u32, kind: u32, argument: i32) -> UiEvent {
    UiEvent {
        window: handle,
        kind,
        source: handle,
        destination: handle,
        argument,
        second: 0,
        third: 0,
        area: [0.0; 4],
    }
}

/// Place one window and return its previous area. The script procedure of an
/// attached window registered for `0xF` runs in its turn, without the lock: it
/// sees the area as the procedures before it left it, and the rest continue
/// from whatever area the script leaves. Outer `None` means no such window,
/// inner `None` an unknown area.
fn place_and_notify(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
) -> Option<Option<[f32; 4]>> {
    let mut registry = lock(windows);
    let window = registry.windows.get(&handle)?;
    let old = window.actual;
    if !window.attached || !window.events.contains(&AREA_CHANGE_MESSAGE) {
        registry.place(handle);
        return Some(old);
    }
    let area = registry
        .requested(handle)
        .and_then(|area| registry.adjusted(handle, area, false));
    if let Some(window) = registry.windows.get_mut(&handle) {
        window.actual = area;
    }
    drop(registry);
    let Some(area) = area else {
        return Some(old);
    };
    events(UiEvent {
        area,
        ..window_event(handle, AREA_CHANGE_MESSAGE, 0)
    });
    let mut registry = lock(windows);
    let area = registry.windows.get(&handle)?.actual;
    let area = area.and_then(|area| registry.adjusted(handle, area, true));
    if let Some(window) = registry.windows.get_mut(&handle) {
        window.actual = area;
    }
    Some(old)
}

/// After the requested area changes, notify the script, then move the
/// children.
fn move_window(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent), handle: u32) {
    let Some(old) = place_and_notify(windows, events, handle) else {
        return;
    };
    let again = lock(windows).children_after_move(handle, old);
    for child in again {
        relayout(windows, events, child);
    }
    grid::resized(windows, events, handle);
}

/// Reposition the window (slot `0x94`, message `0xF` to the script), then each
/// child.
fn relayout(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent), handle: u32) {
    place_and_notify(windows, events, handle);
    grid::resized(windows, events, handle);
    let children = lock(windows)
        .windows
        .get(&handle)
        .map(|window| window.children.clone())
        .unwrap_or_default();
    for child in children {
        relayout(windows, events, child);
    }
}

/// Link the child, attach it if the parent is attached, then call its load
/// hook (slot 6). Layout proxies post the custom control load event to the
/// main window's script.
fn add_child(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent), parent: u32, child: u32) {
    let attach_child = {
        let mut registry = lock(windows);
        if registry.insert_child(parent, child).is_none() {
            return;
        }
        registry
            .windows
            .get(&parent)
            .is_some_and(|window| window.attached)
    };
    if attach_child {
        attach(windows, events, child);
    }
    if lock(windows).proxy(child) {
        events(load_event(LOAD_EVENT, child));
    }
}

/// Mark the window attached, send the area change, attach the children, then
/// send attach and `0xE` (argument -1). Use the child list as it stood when
/// the window's messages began. A factory window posts its load event on
/// attach, with preload first on later attachments. The script procedure
/// forwards only registered message types.
fn attach(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent), handle: u32) {
    let (children, unknown_area) = {
        let mut registry = lock(windows);
        let Some(window) = registry.attach_instance(handle) else {
            return;
        };
        let children = window.children.clone();
        let listens = window.events.contains(&AREA_CHANGE_MESSAGE);
        registry.sync_tick(handle);
        let unknown = listens
            && registry
                .requested(handle)
                .and_then(|area| registry.adjusted(handle, area, false))
                .is_none();
        (children, unknown)
    };
    if unknown_area {
        // The script would miss an area change it registered for.
        trace_property_failure("UIManager_RegisterEventImpl", handle, AREA_CHANGE_MESSAGE);
        crate::saved_native_reader::record_unimplemented("UIManager_RegisterEventImpl");
    }
    place_and_notify(windows, events, handle);
    for child in children {
        attach(windows, events, child);
    }
    effects::attach_procedures(windows, events, handle);
    let factory_load = {
        let mut registry = lock(windows);
        match registry.windows.get_mut(&handle) {
            Some(window) if window.factory => {
                if window.loaded {
                    window.custom_properties.clear();
                }
                Some(window.loaded)
            }
            _ => None,
        }
    };
    if let Some(reloaded) = factory_load {
        if reloaded {
            events(load_event(PRELOAD_EVENT, handle));
        }
        events(load_event(LOAD_EVENT, handle));
        custom::finish_load(windows, handle);
    }
    if lock(windows).registered(handle, ATTACH_MESSAGE) {
        events(window_event(handle, ATTACH_MESSAGE, 0));
    }
    if !scroll_window::refresh(windows, events, handle)
        && lock(windows).registered(handle, ATTACHED_FOLLOW_UP_MESSAGE)
    {
        events(window_event(handle, ATTACHED_FOLLOW_UP_MESSAGE, -1));
    }
}

/// One step of the layout reader in document order.
#[derive(Debug, PartialEq)]
enum LayoutStep {
    Create {
        node: usize,
        class: u32,
    },
    Property {
        node: usize,
        property: u32,
        value: u32,
    },
    /// A nonempty `WinProcs` list (`0xEEC1B00C`).
    Procedures {
        node: usize,
        procs: Vec<LayoutProc<EffectFields>>,
    },
    /// Any other scalar field.
    Field {
        node: usize,
        property: u32,
        value: PropertyValue,
    },
    CellFormat {
        node: usize,
        format: grid::CellFormat,
    },
    /// The children property after its list has been read.
    Children {
        parent: usize,
        children: Vec<usize>,
    },
}

#[derive(Debug, Default)]
struct LayoutGraph {
    source: debug_layout::Source,
    steps: Vec<LayoutStep>,
    nodes: usize,
    /// Objects directly under the graph, in document order.
    top: Vec<usize>,
    exports: BTreeMap<i32, usize>,
}

enum Frame {
    Graph,
    Window(usize),
    Children {
        parent: usize,
        children: Vec<usize>,
    },
    /// A `Borders` structure field: left, top, right and bottom.
    Borders {
        /// None denotes the current drawable's scale area.
        node: Option<usize>,
        property: u32,
        sides: [Option<f32>; 4],
    },
    /// The `struct` element inside a `Borders` field.
    BordersBody,
    CellFormatField(usize),
    CellFormat {
        node: usize,
        format: grid::CellFormat,
    },
    CellColors(Vec<String>),
    /// A `WinProcs` list and the procedures read so far.
    Procedures {
        node: usize,
        procs: Vec<LayoutProc<EffectFields>>,
    },
    /// One procedure object inside a `WinProcs` list.
    Procedure,
    /// A procedure property whose values are `value` elements.
    ProcedureValues {
        property: Option<u32>,
        values: Vec<String>,
    },
    /// One `value` element of a procedure property or of a window string
    /// array.
    ProcedureValue(String),
    /// The window drawable field, waiting for its object.
    DrawableField {
        node: usize,
        property: u32,
    },
    /// A drawable being read, either the window's or one of a composite's.
    Drawable(Box<DrawableObject>),
    DrawableChildren(Vec<Option<Box<DrawableObject>>>),
    DrawableColors(Vec<String>),
    BorderStyles(Vec<frame_border::State>),
    BorderStyle(frame_border::State),
    /// An image array of a drawable object and the elements read so far.
    DrawableImages {
        property: u32,
        slots: Vec<ImageSlot>,
    },
    /// A window string array field and the values read so far.
    FieldValues {
        node: usize,
        property: u32,
        values: Vec<String>,
    },
    Skip,
}

fn attribute(tag: &BytesStart<'_>, name: &[u8]) -> Result<Option<Vec<u8>>> {
    for attribute in tag.attributes() {
        let attribute = attribute?;
        if attribute.key.as_ref() == name {
            if name == b"value" && attribute.value.contains(&b'&') {
                let raw = std::str::from_utf8(&attribute.value)?;
                return Ok(Some(
                    quick_xml::escape::unescape(raw)?.into_owned().into_bytes(),
                ));
            }
            return Ok(Some(attribute.value.into_owned()));
        }
    }
    Ok(None)
}

/// Reads a layout graph. Windows are the objects directly under the graph
/// and the objects in a children property. Drawables, layouts and effects
/// are part of their owner's properties.
fn parse_layout(bytes: &[u8]) -> Result<LayoutGraph> {
    parse_layout_with_strings(bytes, &crate::game_locale::layout_string)
}

fn parse_layout_with_strings(bytes: &[u8], lookup: &dyn Fn(u64) -> String) -> Result<LayoutGraph> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut reader = Reader::from_reader(bytes);
    let mut graph = LayoutGraph::default();
    let mut frames: Vec<Frame> = Vec::new();
    let mut found_graph = false;
    loop {
        let event = reader.read_event()?;
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                let open = matches!(event, Event::Start(_));
                let object = tag.name().as_ref() == b"object";
                let frame = match frames.last_mut() {
                    None => {
                        ensure!(
                            !found_graph && tag.name().as_ref() == b"graph",
                            "expected one layout graph"
                        );
                        ensure!(
                            attribute(tag, b"class")?.as_deref() == Some(b"Layout".as_slice())
                                && attribute(tag, b"type")?.as_deref()
                                    == Some(b"Layout".as_slice()),
                            "expected a layout graph"
                        );
                        found_graph = true;
                        graph.source.name = attribute(tag, b"name")?
                            .and_then(|v| String::from_utf8(v).ok())
                            .filter(|name| !name.trim().is_empty());
                        Frame::Graph
                    }
                    Some(Frame::Graph) if object => {
                        let node = window_object(&mut graph, tag)?;
                        graph.top.push(node);
                        Frame::Window(node)
                    }
                    Some(Frame::Children { children, .. }) if object => {
                        let node = window_object(&mut graph, tag)?;
                        children.push(node);
                        Frame::Window(node)
                    }
                    Some(Frame::Window(node)) if tag.name().as_ref() == b"prop" => {
                        window_property(&mut graph, *node, tag, open, lookup)?
                    }
                    Some(Frame::CellFormatField(node))
                        if tag.name().as_ref() == b"struct"
                            && attribute(tag, b"cls")?.as_deref() == Some(b"CellFormat") =>
                    {
                        Frame::CellFormat {
                            node: *node,
                            format: grid::CellFormat::default(),
                        }
                    }
                    Some(Frame::CellFormat { format, .. }) if tag.name().as_ref() == b"prop" => {
                        let property = attribute(tag, b"propid")?.as_deref().and_then(number);
                        match (property, attribute(tag, b"type")?.as_deref()) {
                            (Some(1), Some(b"uint32")) => {
                                if let Some(style) =
                                    attribute(tag, b"value")?.as_deref().and_then(number)
                                {
                                    format.text_style = style;
                                }
                                Frame::Skip
                            }
                            (Some(2), Some(b"uint32")) => Frame::CellColors(Vec::new()),
                            (Some(id @ (3..=5)), Some(b"int8")) => {
                                if let Some(value) = attribute(tag, b"value")?
                                    .and_then(|v| std::str::from_utf8(&v).ok()?.parse().ok())
                                {
                                    if id == 3 {
                                        format.wrapping = value;
                                    } else {
                                        format.alignment[id as usize - 4] = value;
                                    }
                                }
                                Frame::Skip
                            }
                            _ => Frame::Skip,
                        }
                    }
                    Some(Frame::BorderStyles(states)) if tag.name().as_ref() == b"struct" => {
                        ensure!(states.len() < 8, "too many border states");
                        let state = frame_border::Border::default().states[states.len()];
                        if open {
                            Frame::BorderStyle(state)
                        } else {
                            states.push(state);
                            Frame::Skip
                        }
                    }
                    Some(Frame::BorderStyle(state)) if tag.name().as_ref() == b"prop" => {
                        let id = attribute(tag, b"propid")?.as_deref().and_then(number);
                        if let Some(value) = attribute(tag, b"value")?.as_deref().and_then(number) {
                            match id {
                                Some(1) => state.style = value,
                                Some(2) => state.color = value,
                                _ => {}
                            }
                        }
                        Frame::Skip
                    }
                    Some(Frame::Borders { .. } | Frame::ProcedureValues { .. })
                        if tag.name().as_ref() == b"struct" =>
                    {
                        if attribute(tag, b"cls")?.as_deref() == Some(b"Borders".as_slice()) {
                            Frame::BordersBody
                        } else {
                            Frame::Skip
                        }
                    }
                    Some(Frame::BordersBody) if tag.name().as_ref() == b"prop" => {
                        let side = attribute(tag, b"propid")?
                            .as_deref()
                            .and_then(number)
                            .filter(|side| (1..=4).contains(side));
                        let value = attribute(tag, b"value")?;
                        let depth = frames.len();
                        if let (Some(side), Some(value)) = (side, value) {
                            let index = side as usize - 1;
                            match frames.get_mut(depth - 2) {
                                Some(Frame::Borders { sides, .. }) => {
                                    sides[index] = std::str::from_utf8(&value)
                                        .ok()
                                        .and_then(|s| s.parse().ok());
                                }
                                Some(Frame::ProcedureValues { values, .. }) => {
                                    values.resize_with(4, String::new);
                                    values[index] = String::from_utf8_lossy(&value).into_owned();
                                }
                                _ => {}
                            }
                        }
                        Frame::Skip
                    }
                    Some(Frame::DrawableField { .. } | Frame::DrawableChildren(_)) if object => {
                        // Drawables form a recursive value, unlike flat window nodes.
                        ensure!(frames.len() < 256, "drawable nesting too deep");
                        let class = attribute(tag, b"clsid")?
                            .as_deref()
                            .and_then(number)
                            .unwrap_or_default();
                        Frame::Drawable(Box::new(DrawableObject::new(class)))
                    }
                    Some(Frame::DrawableChildren(children)) if tag.name().as_ref() == b"value" => {
                        ensure!(
                            children.len() < images::MAX_DRAWABLES,
                            "too many child drawables"
                        );
                        children.push(None);
                        Frame::Skip
                    }
                    Some(Frame::Drawable(drawable)) if tag.name().as_ref() == b"prop" => {
                        let property = attribute(tag, b"propid")?.as_deref().and_then(number);
                        let kind = attribute(tag, b"type")?;
                        match (property, kind.as_deref()) {
                            (Some(frame_border::STATES), Some(b"struct"))
                                if open && drawable.frame.is_some() =>
                            {
                                Frame::BorderStyles(Vec::new())
                            }
                            (Some(frame_border::OUTLINE), _) if drawable.frame.is_some() => {
                                if let (Some(frame), Some(value)) = (
                                    drawable.frame.as_mut(),
                                    attribute(tag, b"value")?.as_deref().and_then(number),
                                ) {
                                    frame.outline = value;
                                }
                                Frame::Skip
                            }
                            (
                                Some(property @ (image_frame::SCALE_AREA | frame_border::WIDTH)),
                                Some(b"struct"),
                            ) if open => Frame::Borders {
                                node: None,
                                property,
                                sides: [None; 4],
                            },
                            (Some(image_frame::STATE_COLORS), Some(b"uint32"))
                                if drawable.class == image_frame::ICON && open =>
                            {
                                Frame::DrawableColors(Vec::new())
                            }
                            (Some(images::DRAWABLES), Some(b"object"))
                                if drawable.class == images::MULTI_DRAWABLE && open =>
                            {
                                Frame::DrawableChildren(Vec::new())
                            }
                            (Some(property), Some(b"image" | b"hitmask")) => {
                                if let Some(key) = attribute(tag, b"key")? {
                                    let slot = parse_image_key(&String::from_utf8_lossy(&key));
                                    drawable.images.insert(property, vec![slot]);
                                    Frame::Skip
                                } else if open {
                                    Frame::DrawableImages {
                                        property,
                                        slots: Vec::new(),
                                    }
                                } else {
                                    Frame::Skip
                                }
                            }
                            (Some(property), _) => {
                                if let Some(value) = attribute(tag, b"value")? {
                                    drawable.style.set(drawable.class, property, &value);
                                }
                                Frame::Skip
                            }
                            _ => Frame::Skip,
                        }
                    }
                    Some(Frame::DrawableImages { slots, .. })
                        if tag.name().as_ref() == b"value" =>
                    {
                        let key = attribute(tag, b"key")?.unwrap_or_default();
                        slots.push(parse_image_key(&String::from_utf8_lossy(&key)));
                        Frame::Skip
                    }
                    Some(Frame::Procedures { procs, .. }) if object => {
                        let class = attribute(tag, b"clsid")?.as_deref().and_then(number);
                        procs.push(LayoutProc::new(class));
                        Frame::Procedure
                    }
                    Some(Frame::Procedure) if tag.name().as_ref() == b"prop" => {
                        let property = attribute(tag, b"propid")?.as_deref().and_then(number);
                        let text = attribute(tag, b"value")?;
                        let text = text
                            .as_deref()
                            .and_then(|text| std::str::from_utf8(text).ok());
                        let depth = frames.len();
                        if text.is_none() && open {
                            Frame::ProcedureValues {
                                property,
                                values: Vec::new(),
                            }
                        } else {
                            if let (
                                Some(property),
                                Some(text),
                                Some(Frame::Procedures { procs, .. }),
                            ) = (property, text, frames.get_mut(depth - 2))
                            {
                                if let Some(last) = procs.last_mut() {
                                    *last = last.with_property(property, text);
                                }
                            }
                            Frame::Skip
                        }
                    }
                    Some(Frame::FieldValues {
                        property, values, ..
                    }) if tag.name().as_ref() == b"value"
                        && !uint32::palette(*property)
                        && *property != float_fields::TREE_COLORS =>
                    {
                        match layout_strings::value(tag, lookup)? {
                            None if open => Frame::ProcedureValue(String::new()),
                            value => {
                                values.push(value.unwrap_or_default());
                                Frame::Skip
                            }
                        }
                    }
                    Some(
                        Frame::ProcedureValues { values, .. }
                        | Frame::FieldValues { values, .. }
                        | Frame::CellColors(values)
                        | Frame::DrawableColors(values),
                    ) if tag.name().as_ref() == b"value" => {
                        if !open {
                            values.push(String::new());
                        }
                        Frame::ProcedureValue(String::new())
                    }
                    Some(_) => Frame::Skip,
                };
                if open {
                    frames.push(frame);
                } else if let Frame::Drawable(drawable) = frame {
                    finish_drawable(&mut graph, &mut frames, drawable)?;
                }
            }
            Event::Text(text) => {
                if let Some(Frame::ProcedureValue(value)) = frames.last_mut() {
                    value.push_str(&text.decode()?);
                }
            }
            Event::CData(text) => {
                if let Some(Frame::ProcedureValue(value)) = frames.last_mut() {
                    value.push_str(&text.decode()?);
                }
            }
            Event::GeneralRef(reference) => {
                if let Some(Frame::ProcedureValue(value)) = frames.last_mut() {
                    if let Some(ch) = reference.resolve_char_ref()? {
                        value.push(ch);
                    } else {
                        value.push_str(
                            quick_xml::escape::resolve_xml_entity(&reference.decode()?)
                                .context("unknown layout XML entity")?,
                        );
                    }
                }
            }
            Event::End(_) => match frames.pop() {
                Some(Frame::ProcedureValue(value)) => {
                    if let Some(
                        Frame::ProcedureValues { values, .. }
                        | Frame::FieldValues { values, .. }
                        | Frame::CellColors(values)
                        | Frame::DrawableColors(values),
                    ) = frames.last_mut()
                    {
                        values.push(value);
                    }
                }
                Some(Frame::CellColors(values)) => {
                    if let Some(Frame::CellFormat { format, .. }) = frames.last_mut() {
                        for (slot, index) in [0, 6, 4, 2].into_iter().enumerate() {
                            let color =
                                |i: usize| values.get(i).and_then(|v| number(v.trim().as_bytes()));
                            if let Some(value) = color(index) {
                                format.text_colors[slot] = value;
                            }
                            if let Some(value) = color(index + 1) {
                                format.colors[slot] = value;
                            }
                        }
                    }
                }
                Some(Frame::CellFormat { node, format }) => {
                    graph.steps.push(LayoutStep::CellFormat { node, format })
                }
                Some(Frame::FieldValues {
                    node,
                    property,
                    values,
                }) => graph.steps.push(LayoutStep::Field {
                    node,
                    property,
                    value: if property == float_fields::TREE_COLORS {
                        let mut colors = float_fields::DEFAULT_TREE_COLORS;
                        for (color, value) in colors.iter_mut().zip(values) {
                            *color =
                                number(value.trim().as_bytes()).context("invalid tree colour")?;
                        }
                        PropertyValue::TreeColors(colors)
                    } else if uint32::palette(property) {
                        let mut colors = if property == uint32::EDIT_COLORS {
                            uint32::DEFAULT_EDIT_COLORS
                        } else {
                            [0; 8]
                        };
                        for (color, value) in colors.iter_mut().zip(values) {
                            *color = number(value.trim().as_bytes())
                                .context("invalid control colour")?;
                        }
                        PropertyValue::ControlColors(colors)
                    } else {
                        PropertyValue::TextList(values)
                    },
                }),
                Some(Frame::ProcedureValues {
                    property: Some(property),
                    values,
                }) => {
                    let depth = frames.len();
                    if let Some(Frame::Procedures { procs, .. }) =
                        depth.checked_sub(2).and_then(|index| frames.get_mut(index))
                    {
                        if let Some(last) = procs.last_mut() {
                            *last = last.with_property(property, &values.join(","));
                        }
                    }
                }
                Some(Frame::Children { parent, children }) => {
                    graph.steps.push(LayoutStep::Children { parent, children });
                }
                Some(Frame::Drawable(drawable)) => {
                    finish_drawable(&mut graph, &mut frames, drawable)?
                }
                Some(Frame::DrawableChildren(children)) => {
                    if let Some(Frame::Drawable(drawable)) = frames.last_mut() {
                        drawable.children = children;
                    }
                }
                Some(Frame::DrawableImages { property, slots }) => {
                    if let Some(Frame::Drawable(drawable)) = frames.last_mut() {
                        drawable.images.insert(property, slots);
                    }
                }
                Some(Frame::BorderStyle(state)) => {
                    if let Some(Frame::BorderStyles(states)) = frames.last_mut() {
                        states.push(state);
                    }
                }
                Some(Frame::BorderStyles(states)) => {
                    if let Some(Frame::Drawable(object)) = frames.last_mut() {
                        if let Some(frame) = object.frame.as_mut() {
                            frame.states[..states.len()].copy_from_slice(&states);
                        }
                    }
                }
                Some(Frame::DrawableColors(values)) => {
                    if let Some(Frame::Drawable(drawable)) = frames.last_mut() {
                        ensure!(values.len() <= 8, "too many icon state colors");
                        for (color, value) in drawable.style.colors.iter_mut().zip(values) {
                            if let Some(number) = number(value.trim().as_bytes()) {
                                *color = number;
                            }
                        }
                    }
                }
                Some(Frame::Procedures { node, procs }) => {
                    graph.steps.push(LayoutStep::Procedures { node, procs });
                }
                Some(Frame::Borders {
                    node: Some(node),
                    property,
                    sides: [Some(left), Some(top), Some(right), Some(bottom)],
                }) => graph.steps.push(LayoutStep::Field {
                    node,
                    property,
                    value: PropertyValue::Rect([left, top, right, bottom]),
                }),
                Some(Frame::Borders {
                    node: Some(node),
                    property,
                    sides,
                }) => {
                    if let Some(value) = float_fields::partial_border(&graph, node, property, sides)
                    {
                        graph.steps.push(LayoutStep::Field {
                            node,
                            property,
                            value,
                        });
                    }
                }
                Some(Frame::Borders {
                    node: None,
                    property,
                    sides,
                }) => {
                    if let Some(Frame::Drawable(drawable)) = frames.last_mut() {
                        if property == frame_border::WIDTH {
                            if let Some(frame) = drawable.frame.as_mut() {
                                frame.width =
                                    sides.map(|v| v.filter(|n| n.is_finite()).unwrap_or(1.));
                            }
                        } else {
                            for (slot, side) in drawable.style.area.iter_mut().zip(sides) {
                                if let Some(value) = side.filter(|n| n.is_finite()) {
                                    *slot = value;
                                }
                            }
                        }
                    }
                }
                Some(_) => {}
                None => bail!("unexpected layout closing tag"),
            },
            Event::DocType(_) => bail!("unexpected layout document type"),
            Event::Eof => {
                ensure!(found_graph && frames.is_empty(), "incomplete layout graph");
                return Ok(graph);
            }
            _ => {}
        }
    }
}

fn finish_drawable(
    graph: &mut LayoutGraph,
    frames: &mut [Frame],
    drawable: Box<DrawableObject>,
) -> Result<()> {
    match frames.last_mut() {
        Some(Frame::DrawableField { node, property }) => graph.steps.push(LayoutStep::Field {
            node: *node,
            property: *property,
            value: PropertyValue::Drawable(drawable),
        }),
        Some(Frame::DrawableChildren(children)) => {
            ensure!(
                children.len() < images::MAX_DRAWABLES,
                "too many child drawables"
            );
            children.push(Some(drawable));
        }
        _ => bail!("drawable without owner"),
    }
    Ok(())
}

fn window_property(
    graph: &mut LayoutGraph,
    node: usize,
    tag: &BytesStart<'_>,
    open: bool,
    lookup: &dyn Fn(u64) -> String,
) -> Result<Frame> {
    // Editor notes carry the name `Comment` as their id; like every
    // property the headless host does not use, they are skipped.
    let Some(property) = attribute(tag, b"propid")?.as_deref().and_then(number) else {
        return Ok(Frame::Skip);
    };
    if property == CHILDREN_PROPERTY {
        if !open {
            graph.steps.push(LayoutStep::Children {
                parent: node,
                children: Vec::new(),
            });
        }
        return Ok(Frame::Children {
            parent: node,
            children: Vec::new(),
        });
    }
    if matches!(
        property,
        ID_PROPERTY | FLAGS_PROPERTY | CUSTOM_CONTROL_ID_PROPERTY
    ) {
        ensure!(
            attribute(tag, b"type")?.as_deref() == Some(b"uint32".as_slice()),
            "unexpected window property type"
        );
        let value = attribute(tag, b"value")?
            .as_deref()
            .and_then(number)
            .context("unreadable window property")?;
        graph.steps.push(LayoutStep::Property {
            node,
            property,
            value,
        });
        return Ok(Frame::Skip);
    }
    let kind = attribute(tag, b"type")?;
    if property == PROCEDURES_PROPERTY {
        let count = attribute(tag, b"count")?.as_deref().and_then(number);
        if count.is_some_and(|count| count > 0) {
            if open {
                return Ok(Frame::Procedures {
                    node,
                    procs: Vec::new(),
                });
            }
            graph.steps.push(LayoutStep::Procedures {
                node,
                procs: vec![LayoutProc::Other],
            });
        }
        return Ok(Frame::Skip);
    }
    if open && (property == DRAWABLE_PROPERTY || !images::auxiliary_owners(property).is_empty()) {
        return Ok(Frame::DrawableField { node, property });
    }
    if (uint32::palette(property) || property == float_fields::TREE_COLORS) && open {
        return Ok(Frame::FieldValues {
            node,
            property,
            values: Vec::new(),
        });
    }
    if kind.as_deref() == Some(b"string") {
        let list = attribute(tag, b"count")?.is_some();
        if list && open {
            return Ok(Frame::FieldValues {
                node,
                property,
                values: Vec::new(),
            });
        }
        graph.steps.push(LayoutStep::Field {
            node,
            property,
            value: if list {
                PropertyValue::TextList(Vec::new())
            } else {
                PropertyValue::Text(layout_strings::value(tag, lookup)?.unwrap_or_default())
            },
        });
        return Ok(Frame::Skip);
    }
    if open && kind.as_deref() == Some(b"struct".as_slice()) {
        if property == grid::GRID_CELL_FORMAT_PROPERTY {
            return Ok(Frame::CellFormatField(node));
        }
        return Ok(Frame::Borders {
            node: Some(node),
            property,
            sides: [None; 4],
        });
    }
    let text = attribute(tag, b"value")?;
    let floats = |text: &[u8]| -> Option<Vec<f32>> {
        std::str::from_utf8(text)
            .ok()?
            .split(',')
            .map(|part| part.trim().parse().ok())
            .collect()
    };
    let value = match (kind.as_deref(), text.as_deref()) {
        (Some(b"int8"), Some(text)) => decimal(text).map(PropertyValue::I8),
        (Some(b"int16"), Some(text)) => decimal(text).map(PropertyValue::I16),
        (Some(b"int32"), Some(text)) => decimal(text).map(PropertyValue::Signed),
        (Some(b"int64"), Some(text)) => decimal(text).map(PropertyValue::I64),
        (Some(b"uint8"), Some(text)) => unsigned_number(text).map(PropertyValue::U8),
        (Some(b"uint16"), Some(text)) => unsigned_number(text).map(PropertyValue::U16),
        (Some(b"uint32"), Some(text)) => number(text).map(PropertyValue::Unsigned),
        (Some(b"uint64"), Some(text)) => unsigned_number(text).map(PropertyValue::U64),
        (Some(b"float"), Some(text)) => floats(text)
            .filter(|values| values.len() == 1)
            .map(|values| PropertyValue::Float(values[0])),
        (Some(b"rectf"), Some(text)) => floats(text)
            .and_then(|values| <[f32; 4]>::try_from(values).ok())
            .map(PropertyValue::Rect),
        (Some(b"pointf"), Some(text)) => floats(text)
            .and_then(|values| <[f32; 2]>::try_from(values).ok())
            .map(PropertyValue::Point),
        (Some(b"bool"), Some(text)) if text.eq_ignore_ascii_case(b"true") => {
            Some(PropertyValue::Bool(true))
        }
        (Some(b"bool"), Some(text)) if text.eq_ignore_ascii_case(b"false") => {
            Some(PropertyValue::Bool(false))
        }
        _ => None,
    };
    if let Some(value) = value {
        graph.steps.push(LayoutStep::Field {
            node,
            property,
            value,
        });
    }
    Ok(Frame::Skip)
}

/// Create the object and export any nonzero `id` outside `-0x10000..=-0x8001`.
/// The last object with a given id wins.
fn window_object(graph: &mut LayoutGraph, tag: &BytesStart<'_>) -> Result<usize> {
    let class = attribute(tag, b"clsid")?
        .as_deref()
        .and_then(number)
        .context("layout object without a class id")?;
    let node = graph.nodes;
    graph.nodes += 1;
    graph.steps.push(LayoutStep::Create { node, class });
    if let Some(id) = attribute(tag, b"id")? {
        let id = number(&id).context("unreadable layout object id")?;
        if id != 0 && id.wrapping_add(0x10000) > 0x7fff {
            graph.exports.insert(id as i32, node);
        }
    }
    Ok(node)
}

fn number(value: &[u8]) -> Option<u32> {
    unsigned_number(value)
}

fn decimal<T: std::str::FromStr>(value: &[u8]) -> Option<T> {
    std::str::from_utf8(value).ok()?.parse().ok()
}

fn unsigned_number<T: TryFrom<u64>>(value: &[u8]) -> Option<T> {
    let text = std::str::from_utf8(value).ok()?;
    let value = match text.strip_prefix("0x") {
        Some(digits) => u64::from_str_radix(digits, 16).ok()?,
        None => text.parse().ok()?,
    };
    T::try_from(value).ok()
}

/// Create windows in document order. Factory constructors post preload. Link
/// children in reverse so the resulting list keeps document order. Post load
/// for top-level proxies before adding each top window to its parent.
fn build_layout(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    graph: &LayoutGraph,
    parent: Option<u32>,
) -> Option<u32> {
    let mut handles = vec![0u32; graph.nodes];
    for step in &graph.steps {
        match step {
            LayoutStep::Create { node, class } => {
                let (handle, factory) = lock(windows).create(*class)?;
                handles[*node] = handle;
                if factory {
                    events(load_event(PRELOAD_EVENT, handle));
                }
            }
            LayoutStep::Property {
                node,
                property,
                value,
            } => lock(windows).set_layout_property(handles[*node], *property, *value),
            LayoutStep::Procedures { node, procs } => {
                lock(windows).set_procedures(handles[*node], procs);
            }
            LayoutStep::Field {
                node,
                property,
                value,
            } => {
                let handle = handles[*node];
                let mut registry = lock(windows);
                if let Some(window) = registry.windows.get_mut(&handle) {
                    if *property == uint32::SELECTION && family(window) == Family::Combo {
                        if let Some(index) = value.word() {
                            // During layout construction the combo is still detached.
                            drop(registry);
                            combo::select(windows, &|_| 0, handle, index);
                            continue;
                        }
                    }
                    custom::read_field(window, *property, value);
                    if matches!(*property, DRAW_STATE_PROPERTY | BUTTON_STATE_PROPERTY) {
                        if let Some(state) = window
                            .properties
                            .get(property)
                            .and_then(PropertyValue::word)
                        {
                            window.store_state(state);
                        }
                    }
                }
            }
            LayoutStep::CellFormat { node, format } => {
                if let Some(window) = lock(windows)
                    .windows
                    .get_mut(&handles[*node])
                    .filter(|w| family(w) == Family::Grid)
                {
                    window.grid.format = *format;
                }
            }
            LayoutStep::Children { parent, children } => {
                for child in children.iter().rev() {
                    add_child(windows, events, handles[*parent], handles[*child]);
                }
            }
        }
    }
    let exports = graph
        .exports
        .iter()
        .map(|(&id, &node)| (id, handles[node]))
        .collect();
    let top = graph.top.iter().map(|&node| handles[node]).collect();
    let layout = lock(windows).add_layout(Layout {
        exports,
        top,
        parent,
    })?;
    if graph.source.name.is_some() || graph.source.key.is_some() {
        let mut r = lock(windows);
        for &node in &graph.top {
            r.debug_names
                .sources
                .insert(handles[node], graph.source.clone());
        }
    }
    for &node in &graph.top {
        if lock(windows).proxy(handles[node]) {
            events(load_event(LOAD_EVENT, handles[node]));
        }
    }
    if let Some(parent) = parent {
        for &node in &graph.top {
            add_child(windows, events, parent, handles[node]);
        }
    }
    Some(layout)
}

pub(crate) fn main_window() -> u32 {
    MAIN_WINDOW
}

/// `UIManager_GetClassIDImpl` returns a window's class (the custom control id
/// for a factory window), an effect's class from
/// `UIManager_EffectListGenericImpl`, or a drawable's class from
/// `UIManager_GetDrawablePropertyImpl`. Drawable interface `0xEEC58382`, slot
/// `0x14`, reports the layout class id, such as `0xCF3C4EAE` for
/// `ImageDrawable`.
pub(crate) fn class_id(handle: u32) -> u32 {
    class_id_with(&lock(&WINDOWS), handle)
}

pub(crate) fn instance_id(handle: u32) -> u32 {
    lock(&WINDOWS).instance_id(handle)
}

fn class_id_with(registry: &WindowRegistry, handle: u32) -> u32 {
    if let Some(drawable) = registry.drawables.get(&handle) {
        return drawable.class;
    }
    registry.windows.get(&handle).map_or_else(
        || registry.effects.class_id(handle).unwrap_or(0),
        |window| window.class,
    )
}

/// `UIManager_GetCustomControlIDImpl` returns a factory window's class id or
/// the custom control id property of a layout proxy. Invalid handles and
/// standard windows return 0.
pub(crate) fn custom_control_id(handle: u32) -> u32 {
    lock(&WINDOWS)
        .windows
        .get(&handle)
        .map_or(0, |window| window.custom)
}

/// Release one lookup reference. The parent and the loading layout can
/// still own the window, and the host owns the main window throughout.
pub(crate) fn destroy_window(handle: u32) {
    lock(&WINDOWS).release_result(handle);
}

/// `UIManager_InitUIHierarchyImpl` requires the main window, always present in
/// the headless host. It builds top window `0x0372D500` and its layers in
/// native order. Attach sends no script events because no script procedure
/// exists yet.
pub(crate) fn init_ui_hierarchy() {
    let mut windows = lock(&WINDOWS);
    if let Some(main) = windows.windows.get_mut(&MAIN_WINDOW) {
        main.actual = display_mode().map(display_area);
        if let Some(area) = main.actual {
            main.set_requested_area(area);
        }
    }
    for (parent, id, leading) in UI_HIERARCHY {
        windows.add_native(parent, id, leading);
    }
}

/// `UIManager_GetChildByIDImpl` searches the children by id
/// and returns 0 for a handle without a live window. TS3W's
/// native UI host also gives the main window children that no script call
/// creates, among them the scene window (`0x034B248B`). Only the scene
/// initializer adds that window to the tree.
pub(crate) fn child_by_id(handle: u32, id: u32, recursive: bool) -> u32 {
    let mut registry = lock(&WINDOWS);
    let child = registry.child(handle, id, recursive);
    registry.retain_result(child)
}

/// `UIManager_IsWindowAttachedImpl` tests membership in the window manager's
/// tree.
pub(crate) fn is_window_attached(handle: u32) -> bool {
    lock(&WINDOWS)
        .windows
        .get(&handle)
        .is_some_and(|window| window.attached)
}

/// The main window uses the same live list as a layout window, including
/// native layers, the scene and any tool windows currently attached.
pub(crate) fn child_by_index(handle: u32, index: u32) -> u32 {
    child_by_index_with(&mut lock(&WINDOWS), handle, index)
}

fn child_by_index_with(registry: &mut WindowRegistry, handle: u32, index: u32) -> u32 {
    let child = registry.child_at(handle, index);
    registry.retain_result(child)
}

/// `UIManager_MoveDrawOrderImpl` leaves unparented windows in place.
/// Invalidation only schedules drawing.
pub(crate) fn move_draw_order(handle: u32, front: bool) {
    lock(&WINDOWS).move_draw_order(handle, front);
}

/// `UIManager_WindowScreenTransformImpl` converts coordinates between window
/// and screen space. An unknown handle leaves the output untouched. Return
/// false if the transform is unknown.
pub(crate) fn window_screen_transform(
    handle: u32,
    point: [f32; 2],
    to_screen: bool,
) -> (bool, Option<[f32; 2]>) {
    let windows = lock(&WINDOWS);
    if !windows.windows.contains_key(&handle) {
        return (true, None);
    }
    if !to_screen {
        return match windows.screen_to_window(handle, point) {
            Some((_, point)) => (true, Some(point)),
            None => (false, None),
        };
    }
    match windows.window_to_screen(handle, point) {
        Some(point) => (true, Some(point)),
        None => (false, None),
    }
}

/// # Safety
///
/// `input` must be null or readable for two `f32` values, and `output`
/// null or writable for two.
#[allow(unsafe_code)]
pub(crate) unsafe fn window_screen_transform_into(
    handle: u32,
    input: *const core::ffi::c_void,
    output: *mut core::ffi::c_void,
    to_screen: bool,
) -> bool {
    if input.is_null() || output.is_null() {
        return true;
    }
    let point = unsafe { read_point(input) };
    let (known, result) = window_screen_transform(handle, point, to_screen);
    if let Some(result) = result {
        unsafe { output.cast::<[f32; 2]>().write_unaligned(result) };
    }
    known
}

/// The `ComboBox` class implements interface `0x2F5528D9` at `+0x250`.
const COMBO_BOX_CLASS: u32 = 0xaf55_2c4b;
/// `ValueList` holds the strings at `+0x294`.
const COMBO_VALUE_LIST_PROPERTY: u32 = 0xaf58_f7d1;
const COMBO_ADD: u32 = 0;
/// The ids `UIManager_SetupScrollbarsImpl` gives scroll bars of
/// orientation 1 and of any other orientation.
const SCROLLBAR_IDS: [u32; 2] = [0x8ef2_4284, 0x8ef2_4283];
const COMBO_COUNT: u32 = 6;

/// `UIManager_SetupScrollbarsImpl` finds direct children with the scroll bar
/// interface (`0x2EF0C885`). Orientation 1 at `+0x280` selects id
/// `0x8EF24284`, all others `0x8EF24283`. Slot `0x54` writes the id to
/// `+0x38`. An existing `ScrollWindow` takes both modes and calls
/// [`lay_out_scroll_bars`] immediately. A new procedure goes first in the
/// list. Its flags `0x88` lack the attach bit `0x400`, so it receives neither
/// message 0x1000 nor attach and defers layout.
fn setup_scrollbars_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    modes: [u32; 2],
) -> bool {
    let mut registry = lock(windows);
    let Some(window) = registry.windows.get(&handle) else {
        return true;
    };
    for child in window.children.clone() {
        if let Some(child) = registry.windows.get_mut(&child) {
            if family(child) == Family::Scrollbar {
                // Orientation 1 measures the bar horizontally.
                let across = scrollbar_field(child, SCROLLBAR_ORIENTATION) == 1;
                child.id = SCROLLBAR_IDS[usize::from(!across)];
            }
        }
    }
    let Some(window) = registry.windows.get_mut(&handle) else {
        return false;
    };
    let procedure = window
        .layouts
        .iter_mut()
        .find(|layout| matches!(layout, LayoutProc::Scroll(_)));
    if let Some(procedure) = procedure {
        *procedure = LayoutProc::Scroll(modes);
        drop(registry);
        return lay_out_scroll_bars(windows, events, handle, modes);
    }
    window.insert_procedure(LayoutProc::Scroll(modes));
    true
}

pub(crate) fn setup_scrollbars(handle: u32, first: u32, second: u32) -> bool {
    setup_scrollbars_with(&WINDOWS, &send_to_script, handle, [first, second])
}

/// The bar thickness used by `ScrollWindow`.
const SCROLLBAR_THICKNESS: f32 = 18.0;

/// Union two areas. If either has exactly zero width or height, return the
/// other area. Check the first argument before the second.
fn area_union(first: [f32; 4], second: [f32; 4]) -> [f32; 4] {
    let empty = |area: [f32; 4]| area[2] == area[0] || area[3] == area[1];
    if empty(first) {
        return second;
    }
    if empty(second) {
        return first;
    }
    // `comiss` keeps the first operand only when it is strictly smaller or
    // greater; otherwise the second one.
    let low = |a: f32, b: f32| if b > a { a } else { b };
    let high = |a: f32, b: f32| if a > b { a } else { b };
    [
        low(second[0], first[0]),
        low(second[1], first[1]),
        high(second[2], first[2]),
        high(second[3], first[3]),
    ]
}

/// Scroll bar slot `0x28` clamps to `TopBoundValue - VisibleRange`, then
/// `MinValue`. Store a changed value and, without animation, the target
/// (`+0x25C`), then call slot `0x9C`. A notifying change carries both
/// endpoints so that a ScrollWindow can move its content by the difference.
fn bar_set_value(
    window: &mut Window,
    handle: u32,
    value: i32,
    animate: bool,
    sent: &mut Vec<UiEvent>,
) -> Option<()> {
    if family(window) != Family::Scrollbar {
        return None;
    }
    let top = scrollbar_field(window, SCROLLBAR_TOP)
        .wrapping_sub(scrollbar_field(window, SCROLLBAR_VISIBLE));
    let value = value.min(top).max(scrollbar_field(window, SCROLLBAR_MIN));
    let old = scrollbar_field(window, SCROLLBAR_VALUE);
    if value == old {
        return Some(());
    }
    window
        .properties
        .insert(SCROLLBAR_VALUE, PropertyValue::Signed(value));
    if animate {
        let command = window.word_or(0xeec1_b002, 0);
        let id = if command == 0 { window.id } else { command };
        if window.attached {
            sent.push(UiEvent {
                destination: window.parent.unwrap_or(0),
                second: old,
                third: value,
                ..window_event(handle, scroll_window::CHANGED, id as i32)
            });
        }
    } else {
        window.scroll_motion = None;
        window
            .properties
            .insert(SCROLLBAR_TARGET, PropertyValue::Signed(value));
    }
    first_change_flag(window, handle, sent);
    Some(())
}

/// Scroll bar slots `0x30` (`MinValue`), `0x38` (`TopBoundValue`) and `0x40`
/// (`VisibleRange`) store changes and reapply the value through slot `0x28`.
/// `TopBoundValue` first adjusts the target and sets the value to it only when
/// `ScrollbarFlags & 3` is 0. The frame clock handles an animated target.
/// `VisibleRange` also determines the internal page step
/// `+0x278`. Slot `0x9C` follows each change.
fn bar_set_field(
    window: &mut Window,
    handle: u32,
    property: u32,
    value: i32,
    animate: bool,
    sent: &mut Vec<UiEvent>,
) -> Option<()> {
    if scrollbar_field(window, property) == value {
        return Some(());
    }
    window
        .properties
        .insert(property, PropertyValue::Signed(value));
    let again = if property == SCROLLBAR_TOP {
        let target = scrollbar_field(window, SCROLLBAR_TARGET);
        let immediate = scrollbar_field(window, SCROLLBAR_FLAGS) & 3 == 0;
        if !scroll_to(window, target) {
            return None;
        }
        immediate.then(|| scrollbar_field(window, SCROLLBAR_TARGET))
    } else {
        Some(scrollbar_field(window, SCROLLBAR_VALUE))
    };
    if let Some(again) = again {
        bar_set_value(window, handle, again, animate, sent)?;
    }
    first_change_flag(window, handle, sent);
    Some(())
}

/// `ScrollWindow` uses the first direct child with the scroll bar interface
/// for each id, `0x8EF24284` across and `0x8EF24283` down. Layout creates
/// missing bars even for disabled axes. Content spans the
/// window's size from the origin and the other children's requested areas
/// (slot `0x34`, `+0x50`).
///
/// Mode 1 hides the bar (window flag 1). Otherwise show it for oversized
/// content or mode 3. Set `MinValue` to 0, `TopBoundValue` to the content
/// size, `VisibleRange` to the window size (animated) and the value to
/// `|content start|`, truncating to integers. Slot `0x64` places visible bars
/// along the right and bottom edges, 18 wide and shortened by 18 when both
/// show.
fn lay_out_scroll_bars(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    modes: [u32; 2],
) -> bool {
    let Some(bars) = scroll_window::ensure_pair(windows, events, handle) else {
        return false;
    };
    let (size, content) = {
        let registry = lock(windows);
        let Some(window) = registry.windows.get(&handle) else {
            return false;
        };
        let Some(area) = registry.requested(handle) else {
            return false;
        };
        let size = [area[2] - area[0], area[3] - area[1]];
        let mut content = [0.0, 0.0, size[0], size[1]];
        for &child in &window.children {
            if registry
                .windows
                .get(&child)
                .is_some_and(|c| SCROLLBAR_IDS.contains(&c.id))
            {
                continue;
            }
            let Some(area) = registry.requested(child) else {
                return false;
            };
            content = area_union(content, area);
        }
        (size, content)
    };
    for axis in 0..2 {
        let mut registry = lock(windows);
        let Some(bar) = registry.windows.get_mut(&bars[axis]) else {
            return false;
        };
        let mut sent = Vec::new();
        let extent = content[axis + 2] - content[axis];
        let mode = modes[axis];
        let show = mode != 1 && (extent > size[axis] || mode == 3);
        if show {
            let done = bar_set_field(bar, bars[axis], SCROLLBAR_MIN, 0, false, &mut sent)
                .and_then(|()| {
                    bar_set_field(
                        bar,
                        bars[axis],
                        SCROLLBAR_TOP,
                        truncate(extent),
                        false,
                        &mut sent,
                    )
                })
                .and_then(|()| {
                    bar_set_field(
                        bar,
                        bars[axis],
                        SCROLLBAR_VISIBLE,
                        truncate(size[axis]),
                        true,
                        &mut sent,
                    )
                })
                .and_then(|()| {
                    let start = truncate(content[axis]).wrapping_abs();
                    bar_set_value(bar, bars[axis], start, false, &mut sent)
                });
            if done.is_none() {
                return false;
            }
        }
        set_flag(bar, bars[axis], 1, show, &mut sent);
        deliver(windows, registry, events, bars[axis], sent);
    }
    let shown = {
        let registry = lock(windows);
        bars.map(|bar| registry.windows.get(&bar).is_some_and(|b| b.flags & 1 != 0))
    };
    let [width, height] = size;
    let edge = SCROLLBAR_THICKNESS;
    let placed: Vec<(u32, [f32; 4])> = match shown {
        [true, true] => vec![
            (bars[1], [width - edge, 0.0, width, height - edge]),
            (bars[0], [0.0, height - edge, width - edge, height]),
        ],
        [false, true] => vec![(bars[1], [width - edge, 0.0, width, height])],
        [true, false] => vec![(bars[0], [0.0, height - edge, width, height])],
        [false, false] => Vec::new(),
    };
    for (bar, area) in placed {
        if lock(windows).requested(bar) == Some(area) {
            continue;
        }
        if !set_rect_float_with(windows, events, bar, AREA_PROPERTY, area) {
            return false;
        }
    }
    true
}

/// The window's single drawable at `+0x204`.
const DRAWABLE_PROPERTY: u32 = 0xeec1_b007;

/// Registers one scalar window field or one component of a MultiDrawable.
fn drawable_property_with(
    registry: &mut WindowRegistry,
    handle: u32,
    property: u32,
    index: u32,
) -> Option<u32> {
    let field = if registry.drawables.contains_key(&handle) {
        let object = registry.drawable_object(handle)?;
        if property != images::DRAWABLES || object.class != images::MULTI_DRAWABLE {
            return images::known_drawable(object.class).then_some(0);
        }
        images::DrawableField::Child(index as usize)
    } else {
        // The main window has the ordinary Window class. A released ID or
        // another kind of handle cannot supply a drawable property.
        let Some(window) = registry.windows.get(&handle) else {
            return Some(0);
        };
        if property != DRAWABLE_PROPERTY
            && !images::auxiliary_owners(property).contains(&window.class)
        {
            return images::known_window(window.class).then_some(0);
        }
        if index != 0 {
            return Some(0);
        }
        if !window.properties.contains_key(&property) {
            return images::known_window(window.class).then_some(0);
        }
        images::DrawableField::Window(property)
    };
    let Some(object) = registry.drawable_at(handle, field) else {
        return matches!(field, images::DrawableField::Child(_)).then_some(0);
    };
    if let Some(known) = object.handle {
        return registry.retain_drawable(known);
    }
    let class = object.property_class();
    let drawable = registry.allocate()?;
    registry.drawable_at(handle, field)?.handle = Some(drawable);
    registry
        .drawables
        .insert(drawable, DrawableHandle::new(handle, field, class));
    Some(drawable)
}

pub(crate) fn drawable_property(handle: u32, property: u32, index: u32) -> Option<u32> {
    let value = drawable_property_with(&mut lock(&WINDOWS), handle, property, index);
    traced("UIManager_GetDrawablePropertyImpl", handle, property, value)
}

/// `UIManager_GridGenericImpl` passes `a`, `b`, `c` and `f` by reference.
///
/// # Safety
///
/// Each pointer must be null or valid for one value of its type.
#[allow(unsafe_code)]
pub(crate) unsafe fn grid_generic_from(
    handle: u32,
    operation: u32,
    first: *mut core::ffi::c_void,
    second: *mut core::ffi::c_void,
    third: *mut core::ffi::c_void,
    fourth: *mut core::ffi::c_void,
) -> Option<i8> {
    let read = |pointer: *mut core::ffi::c_void| {
        if pointer.is_null() {
            0
        } else {
            unsafe { pointer.cast::<u32>().read_unaligned() }
        }
    };
    let (mut a, mut b, mut c) = (read(first) as i32, read(second) as i32, read(third));
    let mut f = f32::from_bits(read(fourth));
    let arguments = (a, b, c, f);
    let result = grid_generic_events(
        &WINDOWS,
        &send_to_script,
        handle,
        operation,
        &mut a,
        &mut b,
        &mut c,
        &mut f,
    );
    if result.is_none() && std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
        eprintln!("{}", grid_failure_line(handle, operation, arguments));
    }
    let result = result?;
    for (pointer, value) in [
        (first, a as u32),
        (second, b as u32),
        (third, c),
        (fourth, f.to_bits()),
    ] {
        if !pointer.is_null() {
            unsafe { pointer.cast::<u32>().write_unaligned(value) };
        }
    }
    Some(i8::from(result))
}

/// One native carries every grid operation, so its refusal names the one that
/// failed and the arguments it was called with.
fn grid_failure_line(handle: u32, operation: u32, (a, b, c, f): (i32, i32, u32, f32)) -> String {
    format!(
        "UI_FAIL entry=UIManager_GridGenericImpl window={handle} operation={operation} \
         a={a} b={b} c={c:#010X} f={f}"
    )
}

/// Image types with dedicated readers. The lookup ignores the two low bits.
const READER_IMAGE_TYPES: [u32; 27] = [
    0x0580_a2b4,
    0x0589_dc44,
    0x0580_a2cc,
    0x05b1_7698,
    0x05b1_b524,
    0x626f_60cc,
    0x2e75_c764,
    0xad36_6f94,
    0xd84e_7fc4,
    0x6b6d_837c,
    0x2653_e3c8,
    0x5de9_dba0,
    0x2d42_84f0,
    0xfcea_b658,
    0xf6a0_b710,
    0x9a6b_ff0c,
    0x8f78_f748,
    0x4894_85b4,
    0x5437_2470,
    0x4638_d6d0,
    0xf708_262c,
    0xdc0f_b990,
    0x85aa_4520,
    0x7461_adb0,
    0x56fe_4680,
    0x0e99_21f0,
    0x7aed_2fc0,
];
/// The UI image factory accepts DDS, PNG, JPEG and TGA.
const FACTORY_IMAGE_TYPES: [u32; 4] = [0x00b2_d882, 0x2f7d_0004, 0x2f7d_0002, 0x2f7d_0006];
/// The UI image loader reads this type from the local featured image cache.
const BUILT_IMAGE_TYPE: u32 = 0x0cc0_ec90;

/// A new image or hit mask gets a handle from the window manager's table
/// (slot `0xC8`, prefix `0x30`), which the headless host shares with the
/// windows. `None` when the game lookup is not ready.
fn image_handle(instance: u64, group: u32, type_id: u32, hit_mask: bool) -> Option<u32> {
    let key = oh_dbpf::Tgi {
        type_id,
        group,
        instance,
    };
    if !images::readable(&key)? {
        return Some(0);
    }
    lock(&WINDOWS).register_image(ImageObject::from_key(key, hit_mask))
}

/// `UIManager_LoadUIImageImpl` uses the type's dedicated reader when
/// available. Otherwise the UI image factory accepts only its own types.
/// Layout reading pushes and pops image replacements, leaving the stack empty
/// during script execution. A missing resource returns 0 and an unknown result
/// returns `None`.
pub(crate) fn load_ui_image(instance: u64, group: u32, type_id: u32) -> Option<u32> {
    if READER_IMAGE_TYPES.contains(&(type_id & !3))
        || FACTORY_IMAGE_TYPES.contains(&type_id)
        || type_id == BUILT_IMAGE_TYPE
    {
        return image_handle(instance, group, type_id, false);
    }
    Some(0)
}

/// `UIManager_LoadUIHitMaskImpl` uses the hit mask factory for both
/// the UI image range and the wildcard type. The latter is accepted by the
/// factory and still uses the original full key in the resource lookup.
pub(crate) fn load_ui_hit_mask(instance: u64, group: u32, type_id: u32) -> Option<u32> {
    if hit_mask_type(type_id)? {
        return image_handle(instance, group, type_id, true);
    }
    Some(0)
}

fn hit_mask_type(type_id: u32) -> Option<bool> {
    Some(type_id == u32::MAX || (0x2f7d_0000..0x2f7d_0032).contains(&type_id))
}

/// # Safety
///
/// A non-null `point` must be readable for two `f32` values.
#[allow(unsafe_code)]
pub(crate) unsafe fn read_point(point: *const core::ffi::c_void) -> [f32; 2] {
    if point.is_null() {
        return [0.0; 2];
    }
    unsafe { point.cast::<[f32; 2]>().read_unaligned() }
}

/// `UIManager_RegisterCustomControlFactoryImpl` registers or removes the
/// factory for a class id.
pub(crate) fn register_custom_control_factory(class: u32, register: bool) {
    let mut windows = lock(&WINDOWS);
    if register {
        windows.factories.insert(class);
    } else {
        windows.factories.remove(&class);
    }
}

/// `UIManager_RegisterCustomControlDelegatesImpl` accepts only factory windows
/// with the custom control interface `0x056BB768`. The first registration for
/// each property wins. The layout retains managed delegates before the caller
/// releases its interface pointers.
pub(crate) fn register_custom_control_delegates(
    handle: u32,
    property: u32,
    kind: u16,
    get: *mut core::ffi::c_void,
    set: *mut core::ffi::c_void,
) {
    if !lock(&WINDOWS)
        .windows
        .get(&handle)
        .is_some_and(|window| window.factory && !window.custom_properties.contains_key(&property))
    {
        return;
    }
    let entry = CustomProperty::bind(kind, get, set);
    lock(&WINDOWS).register_delegates(handle, property, entry);
}

/// `UIManager_RegisterEventImpl` adds an event type to the script procedure.
/// Installing the procedure on an attached window sends an attach message
/// before the script registers its handler, so no handler receives it.
pub(crate) fn register_event(handle: u32, kind: u32) {
    lock(&WINDOWS).set_registration(handle, kind, true);
}

/// `UIManager_DeRegisterEventImpl` removes the event type.
pub(crate) fn deregister_event(handle: u32, kind: u32) {
    lock(&WINDOWS).set_registration(handle, kind, false);
}

pub(crate) fn deregister_all_events(handle: u32) {
    lock(&WINDOWS).deregister_all_events(handle);
}

/// A missing native field returns zero. Keep a failed read of a known
/// field distinct so the caller can report it.
pub(crate) fn uint32_property(handle: u32, property: u32) -> Option<u32> {
    let value = uint32_lookup(handle, property);
    traced("UIManager_GetUInt32PropertyImpl", handle, property, value)
}

fn uint32_lookup(handle: u32, property: u32) -> Option<u32> {
    if let Some(result) = custom::get_word(&WINDOWS, handle, property) {
        return result;
    }
    let registry = lock(&WINDOWS);
    uint32_field(&registry, handle, property)
        .or_else(|| uint32::absent(&registry, handle, property).then_some(0))
}

fn uint32_field(registry: &WindowRegistry, handle: u32, property: u32) -> Option<u32> {
    uint32::read(registry, handle, property)
        .or_else(|| float_fields::read_word(registry, handle, property))
}

/// Float fields read from layout objects, grid defaults and effect descriptors.
pub(crate) fn float_property(handle: u32, property: u32) -> Option<f32> {
    let value = match custom::get_word(&WINDOWS, handle, property) {
        Some(value) => value.map(f32::from_bits),
        None => float_property_with(&lock(&WINDOWS), handle, property),
    };
    traced("UIManager_GetFloatPropertyImpl", handle, property, value)
}

fn float_property_with(registry: &WindowRegistry, handle: u32, property: u32) -> Option<f32> {
    float_fields::scalar(registry, handle, property)
}

/// `UIManager_GetRectFloatPropertyImpl` reads a layout rectangle or `Borders`.
/// `Area` returns the requested area (`+0x50`). Procedures such as
/// `SimpleLayout` receive only the actual area (`+0x40`) in message `0xF` and
/// adjust that copy.
/// A known miss leaves the caller's rectangle untouched. Outer None means
/// the class, width or source data is unsupported.
pub(crate) fn rect_float_property(handle: u32, property: u32) -> Option<Option<[f32; 4]>> {
    let value = match custom::get_word(&WINDOWS, handle, property) {
        Some(value) => value.map(|_| None),
        None => float_fields::rectangle(&lock(&WINDOWS), handle, property),
    };
    traced(
        "UIManager_GetRectFloatPropertyImpl",
        handle,
        property,
        value,
    )
}

/// # Safety
///
/// A non-null `out` must be writable for four `f32` values.
#[allow(unsafe_code)]
pub(crate) unsafe fn write_rect(out: *mut core::ffi::c_void, rect: [f32; 4]) {
    if !out.is_null() {
        unsafe { out.cast::<[f32; 4]>().write_unaligned(rect) };
    }
}

/// `Window`, `Text`, `TextEdit`, custom window proxies and factory windows use
/// ordinary placement after an area change. Buttons and custom button proxies
/// set flag 8 once before placement. These classes share a caption setter
/// except for `TextEdit`. Other overrides require class-specific handling.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Combo,
    Window,
    TextEdit,
    Button,
    Grid,
    Scrollbar,
    Slider,
    Text,
    Dialog,
    Other,
}

fn family(window: &Window) -> Family {
    if window.factory {
        return Family::Window;
    }
    match window.class {
        WINDOW_CLASS | 0x03aa_4128 => Family::Window,
        TEXT_CLASS => Family::Text,
        TEXT_EDIT_CLASS => Family::TextEdit,
        BUTTON_CLASS | 0x03aa_4138 => Family::Button,
        GRID_CLASS => Family::Grid,
        SCROLLBAR_CLASS => Family::Scrollbar,
        uint32::SLIDER => Family::Slider,
        DIALOG_CLASS => Family::Dialog,
        COMBO_BOX_CLASS => Family::Combo,
        _ => Family::Other,
    }
}

/// A `Window`, `Grid`, scroll bar or `Text` class table can expose a plain
/// 32-bit integer, unsigned (type 9) or signed (type 5), without its own
/// accessor.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldKind {
    Word,
    Signed,
}

/// The class that owns a generic field: the setter calls that class's
/// change hook (descriptor `+0x1C`), not the hook of the window's class.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    /// Refresh the window.
    Window,
    /// Buttons, dialogs and grids mark the layout dirty once, then refresh.
    DirtyLayout,
    /// Apply a changed scroll target, set flag 8 once and refresh.
    Scrollbar,
}

fn plain_field(window: &Window, property: u32) -> Option<(Owner, FieldKind)> {
    use FieldKind::{Signed, Word};
    let family = family(window);
    Some(match property {
        0xeec1_b001 | 0xeec1_b002 | 0xeec1_b006 | 0xeec1_b00e | 0xeec1_b010 => {
            (Owner::Window, Word)
        }
        DRAW_STATE_PROPERTY => (Owner::Window, Signed),
        CUSTOM_CONTROL_FLAGS_PROPERTY if window.factory || window.class == 0x03aa_4128 => {
            (Owner::Window, Word)
        }
        CUSTOM_CONTROL_FLAGS_PROPERTY if matches!(window.class, 0x03aa_4138 | 0x03aa_4148) => {
            (Owner::DirtyLayout, Word)
        }
        0x6f43_fccd if family == Family::Text => (Owner::Window, Word),
        combo::ALIGNMENT | combo::FLAGS | combo::VISIBLE_COUNT if family == Family::Combo => {
            (Owner::DirtyLayout, Word)
        }
        0xeec2_b000 | 0xeec2_b009 | 0xeec2_b00a | 0xeec2_b00b if family == Family::Grid => {
            (Owner::DirtyLayout, Word)
        }
        0xeec2_b00e | 0xeec2_b00f if family == Family::Grid => (Owner::DirtyLayout, Signed),
        SCROLLBAR_ORIENTATION | SCROLLBAR_FLAGS if family == Family::Scrollbar => {
            (Owner::Scrollbar, Word)
        }
        0xeec1_c001..=0xeec1_c00a if family == Family::Scrollbar => (Owner::Scrollbar, Signed),
        _ => return None,
    })
}

/// The change hook of a generic field's owner. Returns false when it starts
/// an effect that is not modelled.
fn field_changed(window: &mut Window, handle: u32, owner: Owner, sent: &mut Vec<UiEvent>) -> bool {
    match owner {
        Owner::Window => {}
        Owner::DirtyLayout => first_change_flag(window, handle, sent),
        Owner::Scrollbar => {
            let target = scrollbar_field(window, SCROLLBAR_TARGET);
            if target != window.scroll_target && !scroll_to(window, target) {
                return false;
            }
            first_change_flag(window, handle, sent);
        }
    }
    if window.attached {
        sent.push(window_event(handle, ATTACHED_FOLLOW_UP_MESSAGE, -1));
    }
    true
}

fn scrollbar_field(window: &Window, property: u32) -> i32 {
    window
        .properties
        .get(&property)
        .and_then(PropertyValue::word)
        .unwrap_or_default() as i32
}

/// Optionally snap the target to the arrow step, clamp to
/// `TopBoundValue - VisibleRange` and then `MinValue`, and store at `+0x258`
/// and `+0x25C`. An animated target advances on the UI frame clock.
/// Reject a zero snap step before dividing.
fn scroll_to(window: &mut Window, target: i32) -> bool {
    let mut value = target;
    if scrollbar_field(window, SCROLLBAR_FLAGS) as u32 & SCROLLBAR_SNAP != 0 {
        let step = scrollbar_field(window, SCROLLBAR_ARROW);
        // TS3W divides by the step without a check.
        if step == 0 {
            return false;
        }
        let (quotient, remainder) = (value.wrapping_div(step), value.wrapping_rem(step));
        let round_up = i32::from(remainder.wrapping_mul(2) >= step);
        value = quotient.wrapping_add(round_up).wrapping_mul(step);
    }
    let top = scrollbar_field(window, SCROLLBAR_TOP)
        .wrapping_sub(scrollbar_field(window, SCROLLBAR_VISIBLE));
    value = value.min(top).max(scrollbar_field(window, SCROLLBAR_MIN));
    window.scroll_target = value;
    window
        .properties
        .insert(SCROLLBAR_TARGET, PropertyValue::Signed(value));
    uint32::scroll::target(window, value);
    true
}

/// The first change to a button or grid sets window flag 8.
fn first_change_flag(window: &mut Window, handle: u32, sent: &mut Vec<UiEvent>) {
    if !window.loaded_state {
        window.loaded_state = true;
        set_flag(window, handle, BUTTON_STATE_FLAG, true, sent);
    }
}

/// Sends the collected messages that the window's script registered, after
/// the lock is dropped.
fn deliver(
    windows: &Mutex<WindowRegistry>,
    mut registry: std::sync::MutexGuard<'_, WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    sent: Vec<UiEvent>,
) {
    let refresh = sent
        .iter()
        .any(|event| event.kind == ATTACHED_FOLLOW_UP_MESSAGE)
        && scroll_window::modes(&registry, handle).is_some();
    if sent.iter().any(|event| {
        event.kind == ATTACHED_FOLLOW_UP_MESSAGE
            && event.argument == 1
            && (event.second ^ event.third) as u32 & BUTTON_STATE_FLAG != 0
    }) {
        registry.sync_tick(handle);
    }
    registry.react_to_effect_messages(handle, &sent);
    let sent: Vec<_> = sent
        .into_iter()
        .chain(registry.effect_notifications())
        .filter(|event| {
            event.kind == scroll_window::CHANGED
                || ((!refresh || event.kind != ATTACHED_FOLLOW_UP_MESSAGE)
                    && registry.registered(event.window, event.kind))
        })
        .collect();
    drop(registry);
    if refresh {
        scroll_window::refresh(windows, events, handle);
    }
    for event in sent {
        if event.kind == scroll_window::CHANGED {
            scroll_window::dispatch(windows, events, event);
        } else {
            events(event);
        }
    }
}

/// # Safety
///
/// A non-null `rect` must be readable for four `f32` values.
#[allow(unsafe_code)]
pub(crate) unsafe fn set_rect_float_from(
    handle: u32,
    property: u32,
    rect: *const core::ffi::c_void,
) {
    // Ignore a null rectangle.
    if rect.is_null() {
        return;
    }
    let rect = unsafe { rect.cast::<[f32; 4]>().read_unaligned() };
    if !set_rect_float_property(handle, property, rect) {
        crate::saved_native_reader::record_initialization_stub(
            "UIManager_SetRectFloatPropertyImpl",
        );
    }
}

/// Only a proven miss is a no-op. Unsupported property handling is reported
/// by the import, including non-scalar destinations of a scalar write.
pub(crate) fn set_uint32_property(handle: u32, property: u32, value: u32) -> bool {
    if !uint32::set(
        &WINDOWS,
        &send_to_script,
        &script_reply,
        handle,
        property,
        value,
    ) {
        let absent = uint32::absent(&lock(&WINDOWS), handle, property);
        return traced_ok("UIManager_SetUInt32PropertyImpl", handle, property, absent);
    }
    if property == FLAGS_PROPERTY && value & 1 == 0 {
        input::close_hidden_combo();
    }
    true
}

fn set_uint32_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    property: u32,
    value: u32,
) -> bool {
    uint32::set(
        windows,
        events,
        &|event| {
            events(event);
            0
        },
        handle,
        property,
        value,
    )
}

/// Moving an attached window sends message 0xF and lays out children again.
/// Whether the move meets a procedure whose effect on the area is unknown.
fn area_reaches_procedures(registry: &WindowRegistry, handle: u32) -> bool {
    let Some(window) = registry.windows.get(&handle) else {
        return false;
    };
    (window.procedures && (window.layouts.is_empty() || window.has_unknown_layout()))
        || window
            .children
            .iter()
            .any(|&child| area_reaches_procedures(registry, child))
}

/// `UIManager_SetRectFloatPropertyImpl`. An `Area` change
/// stores the new rectangle and calls slot `0x94`. Grid gutters and Grow
/// borders belong to their respective class property tables.
/// Zero and expired handles take nothing. Returns false when the window, class
/// or effect is not modelled.
pub(crate) fn set_rect_float_property(handle: u32, property: u32, rect: [f32; 4]) -> bool {
    let ok = set_rect_float_with(&WINDOWS, &send_to_script, handle, property, rect);
    traced_ok("UIManager_SetRectFloatPropertyImpl", handle, property, ok)
}

fn set_rect_float_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    property: u32,
    rect: [f32; 4],
) -> bool {
    if handle == MAIN_WINDOW {
        return false;
    }
    if uint32::no_target(&lock(windows), handle) {
        return true;
    }
    if property == frame_border::WIDTH {
        let mut r = lock(windows);
        let Some(frame) = r.drawable_object(handle).and_then(|d| d.frame.as_mut()) else {
            return false;
        };
        if !rect.iter().all(|n| n.is_finite()) {
            return false;
        }
        frame.width = rect;
        return true;
    }
    if property != AREA_PROPERTY {
        if let Some(result) =
            lock(windows)
                .effects
                .write(handle, property, PropertyValue::Rect(rect))
        {
            return result;
        }
        return set_grid_rect(windows, events, handle, property, rect);
    }
    store_area(windows, events, handle, rect)
}

/// `CellGutter`, `Gutter` and `ClipGutter` use the same generic setter and
/// grid change hook as plain fields.
fn set_grid_rect(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    property: u32,
    rect: [f32; 4],
) -> bool {
    if !matches!(
        property,
        GRID_GUTTERS_PROPERTY
            | GRID_CELL_GUTTER_PROPERTY
            | GRID_CLIP_GUTTER_PROPERTY
            | grid::GRID_SCROLLBAR_OFFSETS_PROPERTY
    ) {
        return false;
    }
    let mut registry = lock(windows);
    let Some(window) = registry
        .windows
        .get_mut(&handle)
        .filter(|window| family(window) == Family::Grid)
    else {
        return false;
    };
    window
        .properties
        .insert(property, PropertyValue::Rect(rect));
    let mut sent = Vec::new();
    field_changed(window, handle, Owner::DirtyLayout, &mut sent);
    deliver(windows, registry, events, handle, sent);
    true
}

/// Slot `0x64` stores the changed area, then moves the window. Return false
/// for an unsupported window class or procedure reached by the move.
fn store_area(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    rect: [f32; 4],
) -> bool {
    let mut registry = lock(windows);
    let Some(window) = registry.windows.get(&handle) else {
        return false;
    };
    let button = match family(window) {
        Family::Window | Family::Text | Family::TextEdit | Family::Grid => false,
        // For scroll bars, sliders and dialogs, slot `0x94` calls the class's
        // slot `0x9C` first.
        Family::Button | Family::Scrollbar | Family::Slider | Family::Dialog | Family::Combo => {
            true
        }
        Family::Other => return false,
    };
    if window.attached && area_reaches_procedures(&registry, handle) {
        return false;
    }
    let Some(window) = registry.windows.get_mut(&handle) else {
        return false;
    };
    if !window.set_requested_area(rect) {
        return true;
    }
    let mut sent = Vec::new();
    if button {
        first_change_flag(window, handle, &mut sent);
    }
    deliver(windows, registry, events, handle, sent);
    move_window(windows, events, handle);
    true
}

/// The `OPENHOOD_QUERY_TRACE` line for a window property that is not modelled.
fn property_failure_line(entry: &str, handle: u32, class: Option<u32>, property: u32) -> String {
    let class = class.map_or_else(|| "none".to_owned(), |class| format!("{class:#010X}"));
    format!("UI_FAIL entry={entry} window={handle} class={class} property={property:#010X}")
}

/// Name the window class and field behind a refused property access, so a
/// live stop shows what still needs a model. Call without the window lock.
pub(crate) fn trace_property_failure(entry: &str, handle: u32, property: u32) {
    if std::env::var_os("OPENHOOD_QUERY_TRACE").is_none() {
        return;
    }
    let class = lock(&WINDOWS)
        .windows
        .get(&handle)
        .map(|window| window.class);
    eprintln!("{}", property_failure_line(entry, handle, class, property));
}

/// Pass a property result through, tracing a refusal (`None`).
pub(crate) fn traced<T>(entry: &str, handle: u32, property: u32, result: Option<T>) -> Option<T> {
    if result.is_none() {
        trace_property_failure(entry, handle, property);
    }
    result
}

/// Pass a property setter result through, tracing a refusal (`false`).
pub(crate) fn traced_ok(entry: &str, handle: u32, property: u32, ok: bool) -> bool {
    traced(entry, handle, property, ok.then_some(())).is_some()
}

/// Return a fresh LPWStr to Mono, including an allocation for an empty field.
pub(crate) fn string_property(handle: u32, property: u32) -> *mut core::ffi::c_void {
    let units = {
        let registry = lock(&WINDOWS);
        let Some(window) = registry.windows.get(&handle) else {
            return std::ptr::null_mut();
        };
        window
            .string_field(property)
            .map(|text| text.encode_utf16().collect::<Vec<_>>())
    };
    if let Some(units) = units {
        if let Ok(buffer) = crate::resources::task_string(&units, 0u16) {
            return buffer.cast();
        }
    }
    trace_property_failure("UIManager_GetStringPropertyImpl", handle, property);
    crate::saved_native_reader::record_unimplemented("UIManager_GetStringPropertyImpl");
    std::ptr::null_mut()
}

/// `UIManager_SetStringPropertyImpl` stores a changed caption and sends
/// message 0xE (2) to an attached window. `Tooltip` (`0xEEC1B00F`) uses the
/// generic setter and `Window` refresh. A `TextEdit` replaces its text
/// instead: see [`text_edit`]. Unsupported windows, classes or
/// properties return false.
pub(crate) fn set_string_property(handle: u32, property: u32, text: String) -> bool {
    let edit = property == CAPTION_PROPERTY
        && lock(&WINDOWS)
            .windows
            .get(&handle)
            .is_some_and(|window| family(window) == Family::TextEdit);
    if edit {
        text_edit::set_caption(handle, &text);
        return true;
    }
    let ok = set_string_with(&WINDOWS, &send_to_script, handle, property, text);
    traced_ok("UIManager_SetStringPropertyImpl", handle, property, ok)
}

fn set_string_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    handle: u32,
    property: u32,
    text: String,
) -> bool {
    if handle == MAIN_WINDOW {
        return false;
    }
    let mut registry = lock(windows);
    let Some(window) = registry.windows.get_mut(&handle) else {
        return false;
    };
    let mut sent = Vec::new();
    match property {
        CAPTION_PROPERTY => {
            if matches!(
                family(window),
                Family::TextEdit | Family::Slider | Family::Dialog | Family::Other
            ) {
                return false;
            }
            // A new window's caption is empty.
            let old = window.string_field(property).unwrap_or_default();
            if old != text {
                window
                    .properties
                    .insert(property, PropertyValue::Text(text));
                if window.attached {
                    sent.push(window_event(
                        handle,
                        ATTACHED_FOLLOW_UP_MESSAGE,
                        CAPTION_CHANGE,
                    ));
                }
            }
        }
        TOOLTIP_PROPERTY => {
            window
                .properties
                .insert(property, PropertyValue::Text(text));
            field_changed(window, handle, Owner::Window, &mut sent);
        }
        _ => return false,
    }
    deliver(windows, registry, events, handle, sent);
    true
}

/// Set or clear one flag. On an attached window, changing flag 1 sends message
/// 0x21 (visible). Every changed flag then sends 0xE (1, old flags, new
/// flags). The headless host leaves drawing and pointer slots empty.
fn set_flag(window: &mut Window, handle: u32, bit: u32, on: bool, sent: &mut Vec<UiEvent>) {
    let old = window.flags;
    let new = if on { old | bit } else { old & !bit };
    if new == old {
        return;
    }
    window.flags = new;
    if !window.attached {
        return;
    }
    if bit == 1 {
        sent.push(window_event(handle, VISIBLE_MESSAGE, i32::from(on)));
    }
    sent.push(UiEvent {
        second: old as i32,
        third: new as i32,
        ..window_event(handle, ATTACHED_FOLLOW_UP_MESSAGE, 1)
    });
}

/// A headless or profiling run receives no external pointer input.
pub(crate) const HEADLESS_CURSOR: [f32; 2] = [0.0, 0.0];

pub(crate) fn freeze_mouse(freeze: bool) {
    lock(&WINDOWS).cursor.freeze(freeze);
}

/// The script starts a drag at the last published client coordinate.
/// Losing the pointer releases the drag without warping on focus regain.
pub(crate) fn rotate_camera(pressed: bool) {
    let mut windows = lock(&WINDOWS);
    let cursor = &mut windows.cursor;
    if pressed {
        let point = cursor.pointer.map(|p| p.position);
        if cursor.rotation_origin.is_none() {
            cursor.rotation_origin = point;
        }
        cursor.rotation_last = point;
    } else if let Some(origin) = cursor.rotation_origin.take() {
        cursor.rotation_last = None;
        cursor.request_position(origin);
    }
}

pub(crate) fn take_camera_delta() -> [f32; 2] {
    let mut windows = lock(&WINDOWS);
    let cursor = &mut windows.cursor;
    if let (Some(last), Some(pointer)) = (cursor.rotation_last, cursor.pointer) {
        cursor.rotation_last = Some(pointer.position);
        std::array::from_fn(|i| pointer.position[i] - last[i])
    } else {
        [0.; 2]
    }
}

pub(crate) fn live_pointer() -> Option<crate::ui_frame::LivePointerV1> {
    lock(&WINDOWS).cursor.pointer
}

/// # Safety
///
/// A non-null output must be writable for one pointer snapshot.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn oh_get_live_pointer_v1(out: *mut crate::ui_frame::LivePointerV1) -> i32 {
    if out.is_null() {
        return 0;
    }
    let Some(pointer) = live_pointer() else {
        return 0;
    };
    // SAFETY: the host provided storage for a complete, owned copy.
    unsafe { out.write_unaligned(pointer) };
    1
}

/// # Safety
///
/// A non-null `out` must be writable for two `f32` values.
#[allow(unsafe_code)]
pub(crate) unsafe fn cursor_position(out: *mut core::ffi::c_void) {
    if !out.is_null() {
        let point = live_pointer().map_or(HEADLESS_CURSOR, |p| p.position);
        unsafe { out.cast::<[f32; 2]>().write_unaligned(point) };
    }
}

/// # Safety
///
/// A non-null `src` must be readable for two `f32` values.
#[allow(unsafe_code)]
pub(crate) unsafe fn set_cursor_position(src: *mut core::ffi::c_void) {
    if !src.is_null() {
        // SAFETY: the managed Vector2 is borrowed only for this call.
        let point = unsafe { src.cast::<[f32; 2]>().read_unaligned() };
        lock(&WINDOWS).cursor.request_position(point);
    }
}

/// Consume a script's requested client position once, without moving the hit target.
///
/// # Safety
///
/// A non-null `out` must be writable for one pair of client coordinates.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn oh_take_cursor_position_v1(out: *mut [i32; 2]) -> i32 {
    if out.is_null() {
        return 0;
    }
    let Some(point) = lock(&WINDOWS).cursor.pending_position.take() else {
        return 0;
    };
    // SAFETY: the caller provides space for the coordinate pair.
    unsafe { out.write_unaligned(point) };
    1
}

pub(crate) fn window_from_point(point: [f32; 2]) -> u32 {
    if lock(&WINDOWS).cursor.pointer.is_none() {
        return 0;
    }
    let hit = input::window_at(point);
    lock(&WINDOWS).retain_result(hit)
}

fn installed_layout(instance: u64, group: u32, type_id: u32) -> Option<LayoutGraph> {
    if type_id != LAYOUT_TYPE {
        return None;
    }
    let key = Tgi {
        type_id,
        group,
        instance,
    };
    let bytes = crate::resources::installed_bytes(key).ok()??;
    let mut graph = parse_layout(&bytes).ok()?;
    graph.source.key = Some(key);
    Some(graph)
}

fn load_layout(instance: u64, group: u32, type_id: u32, parent: Option<u32>) -> u32 {
    let Some(graph) = installed_layout(instance, group, type_id) else {
        return 0;
    };
    build_layout(&WINDOWS, &send_to_script, &graph, parent).unwrap_or(0)
}

/// `UIManager_LoadLayoutImpl` reads a new layout without a parent. It calls
/// the load hook (slot 6) on each top window implementing `0x03F29FC8`.
/// Windows stay detached until the script adds them.
pub(crate) fn load_layout_detached(instance: u64, group: u32, type_id: u32) -> u32 {
    load_layout(instance, group, type_id, None)
}

/// `UIManager_LoadLayoutAndAddToWindowByIDImpl` searches recursively from the
/// main window. A missing parent returns 0 before reading the layout.
pub(crate) fn load_layout_by_id(instance: u64, group: u32, type_id: u32, parent_id: u32) -> u32 {
    let Some(parent) = lock(&WINDOWS).child(MAIN_WINDOW, parent_id, true) else {
        return 0;
    };
    load_layout(instance, group, type_id, Some(parent))
}

/// `UIManager_LoadLayoutAndAddToWindowImpl` adds the layout to the given
/// window and returns 0 without a window.
pub(crate) fn load_layout_into(instance: u64, group: u32, type_id: u32, parent: u32) -> u32 {
    if !lock(&WINDOWS).windows.contains_key(&parent) {
        return 0;
    }
    load_layout(instance, group, type_id, Some(parent))
}

/// The scene window's id and custom control id. The latter is stored at
/// `+0x254`.
const SCENE_WINDOW_ID: u32 = 0x034b_248b;
/// Scene draw commands are consumed at the render boundary. A command
/// during an active submission cannot alter the frame already being drawn.
struct SceneDraw {
    visible: bool,
    next: Option<bool>,
}

impl SceneDraw {
    fn begin(&mut self) -> bool {
        if let Some(enabled) = self.next.take() {
            self.visible = enabled;
        }
        self.visible
    }
}

pub(crate) fn enable_scene_draw(enabled: bool) {
    lock(&WINDOWS).scene_draw.next = Some(enabled);
}

/// Consume pending renderer messages once per saved scene frame.
#[allow(unsafe_code)] // Unique versioned symbol for the saved-renderer DLL boundary.
#[no_mangle]
pub extern "system" fn oh_scene_draw_begin_v1() -> i32 {
    i32::from(lock(&WINDOWS).scene_draw.begin())
}

const SCENE_CUSTOM_CONTROL: u32 = 0x0423_6c67;

/// `GameUtils_InitSceneWindowImpl` sizes the scene window to the display mode.
/// Return the scene handle or `None` for an unsupported step.
fn init_scene_with(
    windows: &Mutex<WindowRegistry>,
    events: &dyn Fn(UiEvent),
    width: i32,
    height: i32,
) -> Option<u32> {
    // `SceneWindow` implements the custom window proxy (`0x03AA4128`).
    let scene = {
        let mut registry = lock(windows);
        let (scene, _) = registry.create(CUSTOM_PROXY_CLASSES[0])?;
        let window = registry.windows.get_mut(&scene)?;
        window.custom = SCENE_CUSTOM_CONTROL;
        window.scene_manager = true;
        window.scene_pick = Some(Box::default());
        scene
    };
    // Add the scene to the main window (slot `0xDC`), then move it to the back
    // (slot `0xF0`).
    add_child(windows, events, MAIN_WINDOW, scene);
    lock(windows).move_draw_order(scene, false);
    #[allow(clippy::cast_precision_loss)]
    let area = [0.0, 0.0, width as f32, height as f32];
    if !set_rect_float_with(windows, events, scene, AREA_PROPERTY, area) {
        return None;
    }
    // Slot `0x54` stores the id without a message.
    lock(windows).windows.get_mut(&scene)?.id = SCENE_WINDOW_ID;
    Some(scene)
}

/// `GameUtils_InitSceneWindowImpl` takes its display mode from `resolution` in
/// `Options.ini`.
pub(crate) fn init_scene_window() {
    let size = display_mode();
    let created =
        size.and_then(|(width, height)| init_scene_with(&WINDOWS, &send_to_script, width, height));
    if created.is_none() {
        crate::saved_native_reader::record_unimplemented("GameUtils_InitSceneWindowImpl");
    }
}

fn display_mode() -> Option<(i32, i32)> {
    crate::device_config::read_profile()
        .as_deref()
        .and_then(display_size)
}

#[cfg(native_stubs)]
pub(crate) fn scene_client_size() -> Option<[f32; 2]> {
    let active = hud::display_area(&lock(&WINDOWS));
    let [_, _, width, height] = active.or_else(|| display_mode().map(display_area))?;
    (width > 0. && height > 0.).then_some([width, height])
}

/// Both main and scene windows span the display mode from the origin.
#[allow(clippy::cast_precision_loss)]
fn display_area((width, height): (i32, i32)) -> [f32; 4] {
    [0.0, 0.0, width as f32, height as f32]
}

/// Physical client size after UI resize, independent of the layout scale.
pub(crate) fn scene_dimensions() -> Option<[f32; 2]> {
    let [_, _, width, height] = hud::display_area(&lock(&WINDOWS))?;
    Some([width, height])
}

/// The width and height of the single `resolution = W H R` entry in the
/// `[options]` section.
pub(crate) fn display_size(profile: &str) -> Option<(i32, i32)> {
    let profile = profile.strip_prefix('\u{feff}').unwrap_or(profile);
    let mut in_options = false;
    let mut found = None;
    for line in profile.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_options = line.eq_ignore_ascii_case("[options]");
            continue;
        }
        let Some((key, text)) = line.split_once('=') else {
            continue;
        };
        if !in_options || !key.trim().eq_ignore_ascii_case("resolution") {
            continue;
        }
        let mut parts = text.split_whitespace().map(str::parse::<i32>);
        let (Some(Ok(width)), Some(Ok(height))) = (parts.next(), parts.next()) else {
            return None;
        };
        if found.replace((width, height)).is_some() {
            return None;
        }
    }
    found
}

/// `UIManager_DestroyLayoutImpl` ignores handles without a layout.
pub(crate) fn destroy_layout(layout: u32) {
    lock(&WINDOWS).destroy_layout(layout);
}

pub(crate) fn shutdown_layout(layout: u32) {
    shutdown_with(&WINDOWS, &send_to_script, layout);
}

fn shutdown_with(windows: &Mutex<WindowRegistry>, events: &dyn Fn(UiEvent), handle: u32) {
    // Transfer the references to this call across synchronous detach events.
    // A handler may look up an export or even destroy the layout.
    let graph = {
        let mut registry = lock(windows);
        let Some(layout) = registry.layouts.get_mut(&handle) else {
            return;
        };
        if layout.top.is_empty() && layout.parent.is_none() {
            return;
        }
        Layout {
            top: std::mem::take(&mut layout.top),
            parent: layout.parent.take(),
            ..Layout::default()
        }
    };
    if let Some(parent) = graph.parent {
        for &child in &graph.top {
            let linked = lock(windows)
                .windows
                .get(&child)
                .is_some_and(|w| w.parent == Some(parent));
            if linked {
                grid::remove_child(windows, events, parent, child);
            }
        }
    }
    let mut registry = lock(windows);
    if let Some(layout) = registry.layouts.get_mut(&handle) {
        layout.exports.clear();
    }
    registry.release_layout_windows(graph);
}

/// `UIManager_GetParentWindowImpl` returns the parent (`+0x2C`) or 0 if
/// absent.
pub(crate) fn parent_window(handle: u32) -> u32 {
    let mut registry = lock(&WINDOWS);
    let parent = registry
        .windows
        .get(&handle)
        .and_then(|window| window.parent);
    registry.retain_result(parent)
}

pub(crate) fn add_child_window(parent: u32, child: u32) {
    management::link_with(&WINDOWS, &send_to_script, parent, child);
}

/// `UIManager_GetWindowByExportIDImpl` returns the window exported by the
/// layout under the requested id.
pub(crate) fn exported_window(layout: u32, export_id: i32) -> u32 {
    let mut registry = lock(&WINDOWS);
    let window = registry.exported_window(layout, export_id);
    registry.retain_result(window)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn a_property_refusal_names_the_window_class_and_field() {
        assert_eq!(
            [
                property_failure_line("UIManager_GetFloatPropertyImpl", 7, Some(TEXT_CLASS), 0x8b),
                property_failure_line("UIManager_GetStringPropertyImpl", 9, None, 0xEEC1_B00A),
            ],
            [
                format!(
                    "UI_FAIL entry=UIManager_GetFloatPropertyImpl window=7 class={TEXT_CLASS:#010X} property=0x0000008B"
                ),
                "UI_FAIL entry=UIManager_GetStringPropertyImpl window=9 class=none property=0xEEC1B00A"
                    .to_owned(),
            ]
        );
    }

    #[test]
    fn only_the_main_handle_has_a_window_class_before_loading() {
        assert_eq!(class_id(main_window()), WINDOW_CLASS);
        assert_eq!(class_id(0), 0);
        assert_eq!(class_id(u32::MAX), 0);
        assert!(is_window_attached(main_window()));
        assert!(!is_window_attached(0));
    }

    #[test]
    #[allow(unsafe_code)]
    fn the_headless_pointer_rests_outside_every_window() {
        let mut cursor = [1.0_f32, 2.0];
        // SAFETY: cursor has room for both input and output values.
        unsafe {
            set_cursor_position(cursor.as_mut_ptr().cast());
            set_cursor_position(std::ptr::null_mut());
            cursor_position(cursor.as_mut_ptr().cast());
        }
        assert_eq!(cursor, HEADLESS_CURSOR);
        assert_eq!(window_from_point(cursor), 0);
        assert_eq!(custom_control_id(0), 0);
        assert_eq!(custom_control_id(main_window()), 0);
        destroy_window(0);
        destroy_window(main_window());
    }

    const PROCEDURE_LAYOUT: &[u8] = br#"<?xml version="1.0" encoding="utf-8"?>
<graph class="Layout" type="Layout">
  <object cls="Window" clsid="0x4ec1b8d8" id="0x00000001">
    <prop name="WinProcs" propid="0xeec1b00c" type="object" count="8">
      <object cls="SimpleLayout" clsid="0x2f418d72">
        <prop name="Anchor" propid="0x0f3d0000" type="uint8" value="9" />
      </object>
      <object cls="CenterInParentLayout" clsid="0x5f1863a5">
        <prop name="VerticalSpacing" propid="0x0f3d0000" type="float" value="0.25" />
      </object>
      <object cls="SimpleLayout" clsid="0x2f418d72" />
      <object cls="HudLayout" clsid="0x1c9302dd" />
      <object cls="HudLayout" clsid="0x1c9302dd">
        <prop name="Anchor" propid="0x0f3d0000" type="uint8" value="15" />
        <prop name="Dimensions" propid="0x0f3d0001" type="pointf" value="800, 600" />
      </object>
      <object cls="ProportionalLayout" clsid="0xaf3df411">
        <prop name="Proportions" propid="0x0f3d0000" type="float" count="4">
          <value>0</value>
          <value>0.5</value>
          <value>0.25</value>
          <value>1</value>
        </prop>
      </object>
      <object cls="Fade" clsid="0x6f2b6d2c">
        <prop name="Time" propid="0x4f2b0000" type="float" value="0.2" />
      </object>
      <object cls="Glide" clsid="0xcf2b2ad4" />
    </prop>
  </object>
</graph>"#;

    #[test]
    fn layout_procedures_are_read_in_list_order() -> Result<()> {
        let graph = parse_layout(PROCEDURE_LAYOUT)?;
        assert!(graph.steps.contains(&LayoutStep::Procedures {
            node: 0,
            procs: vec![
                LayoutProc::Simple(9),
                LayoutProc::Center(0.25),
                LayoutProc::Simple(5),
                LayoutProc::Hud {
                    anchor: 5,
                    dimensions: [1024.0, 768.0]
                },
                LayoutProc::Hud {
                    anchor: 15,
                    dimensions: [800.0, 600.0]
                },
                LayoutProc::Proportional([0.0, 0.5, 0.25, 1.0]),
                LayoutProc::new(Some(0x6f2b_6d2c)).with_property(EFFECT_TIME_PROPERTY, "0.2"),
                LayoutProc::new(Some(0xcf2b_2ad4)),
            ],
        }));
        Ok(())
    }

    #[test]
    fn layouts_move_the_area_in_use_as_ts3w_does() {
        let parent = [10.0, 20.0, 206.0, 70.0];
        let moved = |layout: LayoutProc, mut area: [f32; 4]| {
            layout.apply(Some(parent), &mut area).map(|()| area)
        };
        // HudLayout moves by the parent's size less the design size: right
        // and bottom anchors without left and top move the whole area.
        let hud = |anchor| LayoutProc::Hud {
            anchor,
            dimensions: [100.0, 40.0],
        };
        assert_eq!(
            moved(hud(10), [1.0, 2.0, 3.0, 4.0]),
            Some([97.0, 12.0, 99.0, 14.0])
        );
        assert_eq!(
            moved(hud(15), [1.0, 2.0, 3.0, 4.0]),
            Some([1.0, 2.0, 99.0, 14.0])
        );
        assert_eq!(
            moved(hud(5), [1.0, 2.0, 3.0, 4.0]),
            Some([1.0, 2.0, 3.0, 4.0])
        );
        // Proportions of the parent's 196 by 50, then the clamp.
        assert_eq!(
            moved(
                LayoutProc::Proportional([0.5, 0.5, 0.25, 0.0]),
                [1.0, 2.0, 3.0, 4.0]
            ),
            Some([99.0, 27.0, 99.0, 27.0])
        );
        // Effects ignore message 0xF, so even an inverted area stays.
        assert_eq!(
            moved(LayoutProc::Effect(1), [3.0, 4.0, 1.0, 2.0],),
            Some([3.0, 4.0, 1.0, 2.0])
        );
        let mut area = [1.0, 2.0, 3.0, 4.0];
        assert_eq!(
            hud(15).apply(Some([5.0, 0.0, 5.0, 9.0]), &mut area),
            Some(())
        );
        assert_eq!(area, [1.0, 2.0, 3.0, 4.0]);
        // Right and top: the right edge follows the parent's width.
        assert_eq!(
            moved(LayoutProc::Simple(9), [-24.0, 11.0, 4.0, 39.0]),
            Some([172.0, 11.0, 200.0, 39.0])
        );
        // Left, right, top and bottom: both far edges stretch.
        assert_eq!(
            moved(LayoutProc::Simple(15), [5.0, 5.0, -5.0, -5.0]),
            Some([5.0, 5.0, 191.0, 45.0])
        );
        // No anchor: both edges move back by the parent's near edges.
        assert_eq!(
            moved(LayoutProc::Simple(0), [5.0, 5.0, 15.0, 15.0]),
            Some([-5.0, -15.0, 5.0, -5.0])
        );
        // The right edge is kept at or past the left one.
        assert_eq!(
            moved(LayoutProc::Simple(5), [30.0, 30.0, 10.0, 10.0]),
            Some([30.0, 30.0, 30.0, 30.0])
        );
        // Centred by whole units, vertically by the spacing.
        assert_eq!(
            moved(LayoutProc::Center(0.25), [0.0, 0.0, 41.0, 10.0]),
            Some([77.0, 10.0, 118.0, 20.0])
        );
        let mut area = [1.0, 2.0, 3.0, 4.0];
        center_layout(0.5, [5.0, 0.0, 5.0, 9.0], &mut area);
        assert_eq!(area, [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(moved(LayoutProc::Other, [0.0; 4]), None);
    }

    #[test]
    fn a_drawable_gets_one_handle_from_the_window_counter() {
        let graph = parse_layout(
            br#"<graph class="Layout" type="Layout">
  <object clsid="0x8ed27e7a" id="0x1">
    <prop name="FillDrawable" propid="0xeec1b007" type="object">
      <object cls="StdDrawable" clsid="0xb03c196f">
        <prop name="Image" propid="0x0f3ac75e" type="image" count="2">
          <value type="image" key="2f7d0004:00000000:0000000000000007" />
          <value type="image" key="" />
        </prop>
        <prop name="GlowMask" propid="0x0f3c0011" type="image" key="2f7d0004:00000001:0000000000000008" />
        <prop name="Scale" propid="0x0f3c0012" type="float" value="1" />
      </object>
    </prop>
  </object>
</graph>"#,
        )
        .unwrap();
        let mut object = DrawableObject::new(0xb03c_196f);
        let image = |group, instance| {
            ImageSlot::Key(oh_dbpf::Tgi {
                type_id: 0x2f7d_0004,
                group,
                instance,
            })
        };
        object.images = BTreeMap::from([
            (0x0f3a_c75e, vec![image(0, 7), ImageSlot::Null]),
            (0x0f3c_0011, vec![image(1, 8)]),
        ]);
        assert!(graph.steps.iter().any(|step| *step
            == LayoutStep::Field {
                node: 0,
                property: DRAWABLE_PROPERTY,
                value: PropertyValue::Drawable(Box::new(object.clone())),
            }));
        let mut registry = WindowRegistry::new();
        let (button, _) = registry.create(BUTTON_CLASS).unwrap();
        let (plain, _) = registry.create(WINDOW_CLASS).unwrap();
        assert_eq!(
            drawable_property_with(&mut registry, button, DRAWABLE_PROPERTY, 0),
            Some(0)
        );
        registry
            .windows
            .get_mut(&button)
            .unwrap()
            .properties
            .insert(
                DRAWABLE_PROPERTY,
                PropertyValue::Drawable(Box::new(DrawableObject::new(0xcf3c_4eae))),
            );
        let first = drawable_property_with(&mut registry, button, DRAWABLE_PROPERTY, 0).unwrap();
        assert_eq!(first, plain + 1);
        assert_eq!(
            drawable_property_with(&mut registry, button, DRAWABLE_PROPERTY, 0),
            Some(first)
        );
        assert_eq!(
            drawable_property_with(&mut registry, button, DRAWABLE_PROPERTY, 1),
            Some(0)
        );
        assert_eq!(
            drawable_property_with(&mut registry, plain, DRAWABLE_PROPERTY, 0),
            Some(0)
        );
        assert_eq!(
            drawable_property_with(&mut registry, plain, 0x0f3a_c75f, 0),
            Some(0)
        );
        assert_eq!(registry.allocate(), Some(first + 1));
        // The drawable answers its layout class, which `ImageDrawable`'s
        // wrapper (`DrawableWrapperFromHandle`) needs.
        assert_eq!(class_id_with(&registry, first), 0xcf3c_4eae);
    }

    #[test]
    fn setting_up_scroll_bars_names_them_and_adds_the_procedure() {
        let mut registry = WindowRegistry::new();
        let (list, _) = registry.create(WINDOW_CLASS).unwrap();
        let (across, _) = registry.create(SCROLLBAR_CLASS).unwrap();
        let (down, _) = registry.create(SCROLLBAR_CLASS).unwrap();
        let (plain, _) = registry.create(WINDOW_CLASS).unwrap();
        registry
            .windows
            .get_mut(&across)
            .unwrap()
            .properties
            .insert(SCROLLBAR_ORIENTATION, PropertyValue::Unsigned(1));
        registry.windows.get_mut(&plain).unwrap().id = 7;
        registry.windows.get_mut(&list).unwrap().children = vec![across, down, plain];
        let windows = Mutex::new(registry);
        let events = |_| {};
        assert!(setup_scrollbars_with(&windows, &events, list, [1, 2]));
        let registry = lock(&windows);
        let id = |registry: &WindowRegistry, handle| registry.windows[&handle].id;
        assert_eq!(
            [
                id(&registry, across),
                id(&registry, down),
                id(&registry, plain)
            ],
            [0x8ef2_4284, 0x8ef2_4283, 7]
        );
        let window = &registry.windows[&list];
        assert!(window.procedures);
        assert_eq!(window.layouts, vec![LayoutProc::Scroll([1, 2])]);
        assert_eq!(scroll_window::modes(&registry, list), Some([1, 2]));
        assert_eq!(scroll_window::modes(&registry, down), None);
        drop(registry);
        assert!(setup_scrollbars_with(&windows, &events, 0xdead, [1, 2]));
    }

    #[test]
    fn a_second_scroll_bar_setup_lays_out_the_bars() {
        let mut registry = WindowRegistry::new();
        let (list, _) = registry.create(WINDOW_CLASS).unwrap();
        let (across, _) = registry.create(SCROLLBAR_CLASS).unwrap();
        let (down, _) = registry.create(SCROLLBAR_CLASS).unwrap();
        let (item, _) = registry.create(WINDOW_CLASS).unwrap();
        let area = |registry: &mut WindowRegistry, handle, rect| {
            registry
                .windows
                .get_mut(&handle)
                .unwrap()
                .properties
                .insert(AREA_PROPERTY, PropertyValue::Rect(rect));
        };
        area(&mut registry, list, [10.0, 10.0, 110.0, 60.0]);
        area(&mut registry, item, [-5.5, 0.0, 80.0, 130.0]);
        registry
            .windows
            .get_mut(&across)
            .unwrap()
            .properties
            .insert(SCROLLBAR_ORIENTATION, PropertyValue::Unsigned(1));
        registry.windows.get_mut(&list).unwrap().children = vec![across, down, item];
        let windows = Mutex::new(registry);
        let events = |_| {};
        assert!(setup_scrollbars_with(&windows, &events, list, [1, 2]));
        // Across: mode 2 and the content (-5.5..100) is wider than 100.
        // Down: mode 2 and the content (0..130) is taller than 50.
        assert!(setup_scrollbars_with(&windows, &events, list, [2, 2]));
        let registry = lock(&windows);
        assert_eq!(
            registry.windows[&list].layouts,
            vec![LayoutProc::Scroll([2, 2])]
        );
        let field = |handle, property| scrollbar_field(&registry.windows[&handle], property);
        assert_eq!(
            [
                field(across, SCROLLBAR_MIN),
                field(across, SCROLLBAR_TOP),
                field(across, SCROLLBAR_VISIBLE),
                field(across, SCROLLBAR_VALUE),
            ],
            [0, 105, 100, 5]
        );
        assert_eq!(
            [
                field(down, SCROLLBAR_TOP),
                field(down, SCROLLBAR_VISIBLE),
                field(down, SCROLLBAR_VALUE),
            ],
            [130, 50, 0]
        );
        assert_eq!(registry.windows[&across].flags & 1, 1);
        assert_eq!(registry.windows[&down].flags & 1, 1);
        assert_eq!(registry.requested(down), Some([82.0, 0.0, 100.0, 32.0]));
        assert_eq!(registry.requested(across), Some([0.0, 32.0, 82.0, 50.0]));
        drop(registry);
        // Mode 1 hides the bar across; the one down then takes the full
        // height.
        assert!(setup_scrollbars_with(&windows, &events, list, [1, 2]));
        let registry = lock(&windows);
        assert_eq!(registry.windows[&across].flags & 1, 0);
        assert_eq!(registry.requested(down), Some([82.0, 0.0, 100.0, 50.0]));
    }

    #[test]
    fn an_area_union_lets_an_empty_area_give_way() {
        assert_eq!(
            area_union([0.0, 0.0, 0.0, 5.0], [1.0, 2.0, 3.0, 4.0]),
            [1.0, 2.0, 3.0, 4.0]
        );
        assert_eq!(
            area_union([1.0, 2.0, 3.0, 4.0], [7.0, 7.0, 7.0, 9.0]),
            [1.0, 2.0, 3.0, 4.0]
        );
        assert_eq!(
            area_union([1.0, 2.0, 3.0, 4.0], [-1.0, 3.0, 2.0, 9.0]),
            [-1.0, 2.0, 3.0, 9.0]
        );
        assert_eq!(truncate(-5.5), -5);
        assert_eq!(truncate(f32::NAN), i32::MIN);
        assert_eq!(truncate(3e9), i32::MIN);
    }

    #[test]
    fn combo_boxes_count_their_layout_values_and_additions() {
        let graph = parse_layout(
            br#"<graph class="Layout" type="Layout">
  <object clsid="0xaf552c4b" id="0x1">
    <prop name="ValueList" propid="0xaf58f7d1" type="string" count="2">
      <value>one</value>
      <value>two</value>
    </prop>
  </object>
  <object clsid="0xaf552c4b" id="0x2">
    <prop name="ValueList" propid="0xaf58f7d1" type="string" count="0" />
  </object>
</graph>"#,
        )
        .unwrap();
        assert!(graph.steps.iter().any(|step| matches!(
            step,
            LayoutStep::Field { property: COMBO_VALUE_LIST_PROPERTY, value: PropertyValue::TextList(values), .. }
                if values == &["one".to_owned(), "two".to_owned()]
        )));
        assert!(graph.steps.iter().any(|step| matches!(
            step,
            LayoutStep::Field { node: 1, value: PropertyValue::TextList(values), .. }
                if values.is_empty()
        )));
        let mut registry = WindowRegistry::new();
        let (combo, _) = registry.create(COMBO_BOX_CLASS).unwrap();
        let (plain, _) = registry.create(WINDOW_CLASS).unwrap();
        let windows = Mutex::new(registry);
        let call = |handle, operation, text: Option<&str>| {
            combo::invoke(
                &windows,
                &|_| 0,
                handle,
                operation,
                0,
                text.map(str::to_owned),
            )
        };
        assert_eq!(call(combo, COMBO_COUNT, Some("")), 0);
        assert_eq!(call(combo, COMBO_ADD, Some("a")), 0);
        assert_eq!(call(combo, COMBO_ADD, Some("b")), 1);
        assert_eq!(call(combo, COMBO_COUNT, Some("")), 2);
        assert_eq!(call(plain, COMBO_COUNT, Some("")), 0);
        assert_eq!(call(combo, 3, Some("")), 1);
        assert_eq!(call(combo, COMBO_COUNT, Some("")), 0);
        assert_eq!(call(combo, 8, Some("")), 1);
        assert_eq!(call(combo, 7, Some("")), 0);
        assert_eq!(call(0xdead, COMBO_COUNT, Some("")), 0);
        lock(&windows)
            .windows
            .get_mut(&combo)
            .unwrap()
            .properties
            .insert(
                COMBO_VALUE_LIST_PROPERTY,
                PropertyValue::TextList(vec!["x".into()]),
            );
        assert_eq!(call(combo, COMBO_ADD, Some("y")), 1);
    }

    #[test]
    fn custom_control_flags_preserve_the_dispose_bit_and_refresh_the_owner() {
        const FLAGS: u32 = 0x03aa_2001;
        const FACTORY: u32 = 0x0aa0_0001;
        let mut registry = WindowRegistry::new();
        registry.factories.insert(FACTORY);
        let plain = registry.create(WINDOW_CLASS).unwrap().0;
        let windows = Mutex::new(registry);
        let posted = RefCell::new(Vec::new());
        let events = |event| posted.borrow_mut().push(event);
        assert_eq!(uint32_field(&lock(&windows), plain, FLAGS), None);
        assert!(!set_uint32_with(&windows, &events, plain, FLAGS, 1));

        for class in CUSTOM_PROXY_CLASSES.into_iter().chain([FACTORY]) {
            let handle = lock(&windows).create(class).unwrap().0;
            assert_eq!(uint32_field(&lock(&windows), handle, FLAGS), Some(1));
            let dirty = matches!(class, 0x03aa_4138 | 0x03aa_4148);
            {
                let mut registry = lock(&windows);
                let window = registry.windows.get_mut(&handle).unwrap();
                assert_eq!(window.loaded_state, dirty);
                custom::read_field(window, FLAGS, &PropertyValue::Unsigned(0x8000_0001));
                assert_eq!(uint32_field(&registry, handle, FLAGS), Some(0x8000_0001));
            }
            assert!(set_uint32_with(
                &windows,
                &events,
                handle,
                FLAGS,
                0x8000_0000
            ));
            assert_eq!(
                uint32_field(&lock(&windows), handle, FLAGS),
                Some(0x8000_0000)
            );
            assert!(posted.borrow().is_empty());
            {
                let mut registry = lock(&windows);
                let window = registry.windows.get_mut(&handle).unwrap();
                window.loaded_state = false;
                window.flags = NEW_WINDOW_FLAGS;
                window.attached = true;
                window.events.insert(ATTACHED_FOLLOW_UP_MESSAGE);
            }
            for _ in 0..2 {
                assert!(set_uint32_with(&windows, &events, handle, FLAGS, 0));
            }
            let refresh = window_event(handle, ATTACHED_FOLLOW_UP_MESSAGE, -1);
            let mut expected = Vec::new();
            if dirty {
                expected.push(UiEvent {
                    second: NEW_WINDOW_FLAGS as i32,
                    third: (NEW_WINDOW_FLAGS | 8) as i32,
                    ..window_event(handle, ATTACHED_FOLLOW_UP_MESSAGE, 1)
                });
            }
            expected.extend([refresh, refresh]);
            assert_eq!(posted.take(), expected);
            assert_eq!(uint32_field(&lock(&windows), handle, FLAGS), Some(0));
        }
    }

    #[test]
    fn custom_proxies_answer_their_custom_control_id() {
        let mut registry = WindowRegistry::new();
        let (proxy, _) = registry.create(CUSTOM_PROXY_CLASSES[1]).unwrap();
        let (plain, _) = registry.create(WINDOW_CLASS).unwrap();
        assert_eq!(
            uint32_field(&registry, proxy, CUSTOM_CONTROL_ID_PROPERTY),
            Some(0)
        );
        registry.set_layout_property(proxy, CUSTOM_CONTROL_ID_PROPERTY, 0x0396_1f14);
        registry.set_layout_property(plain, CUSTOM_CONTROL_ID_PROPERTY, 0x0396_1f14);
        assert_eq!(
            uint32_field(&registry, proxy, CUSTOM_CONTROL_ID_PROPERTY),
            Some(0x0396_1f14)
        );
        assert_eq!(
            uint32_field(&registry, plain, CUSTOM_CONTROL_ID_PROPERTY),
            None
        );
    }

    #[test]
    fn the_script_gets_the_area_change_before_the_children_move() {
        let mut registry = WindowRegistry::new();
        let (parent, _) = registry.create(WINDOW_CLASS).unwrap();
        let (child, _) = registry.create(WINDOW_CLASS).unwrap();
        registry.insert_child(parent, child).unwrap();
        for (handle, area) in [
            (parent, [0.0, 0.0, 10.0, 10.0]),
            (child, [1.0, 2.0, 3.0, 4.0]),
        ] {
            let window = registry.windows.get_mut(&handle).unwrap();
            window.attached = true;
            window.actual = Some(area);
            window
                .properties
                .insert(AREA_PROPERTY, PropertyValue::Rect(area));
            window.events.insert(AREA_CHANGE_MESSAGE);
        }
        registry.windows.get_mut(&child).unwrap().flags |= 0x800;
        let windows = Mutex::new(registry);
        let seen = RefCell::new(Vec::new());
        let events = |event: UiEvent| {
            // No lock is held, and the child has not moved yet when the
            // parent's script runs.
            let child_area = lock(&windows).windows[&child].actual;
            seen.borrow_mut().push((event, child_area));
        };
        assert!(set_rect_float_with(
            &windows,
            &events,
            parent,
            AREA_PROPERTY,
            [5.0, 5.0, 25.0, 25.0]
        ));
        let area_change = |handle, area| UiEvent {
            area,
            ..window_event(handle, AREA_CHANGE_MESSAGE, 0)
        };
        let child_area = Some([1.0, 2.0, 3.0, 4.0]);
        assert_eq!(
            seen.into_inner(),
            vec![
                (area_change(parent, [5.0, 5.0, 25.0, 25.0]), child_area),
                (area_change(child, [1.0, 2.0, 3.0, 4.0]), child_area),
            ]
        );
    }

    #[test]
    fn the_script_runs_before_the_layouts_and_after_later_procedures() {
        let mut registry = WindowRegistry::new();
        let (parent, _) = registry.create(WINDOW_CLASS).unwrap();
        let (child, _) = registry.create(WINDOW_CLASS).unwrap();
        registry.insert_child(parent, child).unwrap();
        for (handle, area) in [
            (parent, [0.0, 0.0, 100.0, 50.0]),
            (child, [-10.0, -10.0, 0.0, 0.0]),
        ] {
            let window = registry.windows.get_mut(&handle).unwrap();
            window
                .properties
                .insert(AREA_PROPERTY, PropertyValue::Rect(area));
        }
        registry.set_procedures(child, &[LayoutProc::Simple(10)]);
        registry.set_registration(child, AREA_CHANGE_MESSAGE, true);
        let windows = Mutex::new(registry);
        let seen = RefCell::new(Vec::new());
        let events = |event: UiEvent| {
            let actual = lock(&windows).windows[&event.window].actual;
            seen.borrow_mut().push((event.kind, event.area, actual));
        };
        // Attaching: the script gets the area of the layout file, then the
        // right and bottom anchors move the window.
        add_child(&windows, &events, MAIN_WINDOW, parent);
        let requested = [-10.0, -10.0, 0.0, 0.0];
        let from_file = (AREA_CHANGE_MESSAGE, requested, Some(requested));
        assert_eq!(seen.take(), [from_file]);
        assert_eq!(
            lock(&windows).windows[&child].actual,
            Some([90.0, 40.0, 100.0, 50.0])
        );
        // The same order when the parent grows.
        assert!(set_rect_float_with(
            &windows,
            &events,
            parent,
            AREA_PROPERTY,
            [0.0, 0.0, 200.0, 60.0]
        ));
        assert_eq!(seen.take(), [from_file]);
        assert_eq!(
            lock(&windows).windows[&child].actual,
            Some([190.0, 50.0, 200.0, 60.0])
        );
        // A procedure added later goes in front of the script's, and the
        // script keeps its place when that one leaves.
        let place = || lock(&windows).windows[&child].before_script;
        assert_eq!(place(), 0);
        let hook =
            triggers::register(&mut lock(&windows), child, 0, 0, false, Some(Vec::new())).unwrap();
        assert_eq!(place(), 1);
        assert!(triggers::remove_with(&mut lock(&windows), hook));
        assert_eq!(place(), 0);
        assert_eq!(lock(&windows).windows[&child].layouts.len(), 1);
    }

    #[test]
    fn a_refused_grid_call_names_its_operation() {
        assert_eq!(
            grid_failure_line(7, grid::GRID_REFRESH, (1, -2, 3, 0.5)),
            "UI_FAIL entry=UIManager_GridGenericImpl window=7 operation=33 \
             a=1 b=-2 c=0x00000003 f=0.5"
        );
    }

    #[test]
    fn a_scroll_bar_area_sets_flag_eight_once_then_moves() {
        let mut registry = WindowRegistry::new();
        let (bar, _) = registry.create(SCROLLBAR_CLASS).unwrap();
        {
            let window = registry.windows.get_mut(&bar).unwrap();
            window.loaded_state = false;
            window.flags = NEW_WINDOW_FLAGS;
        }
        let windows = Mutex::new(registry);
        let events = |_| {};
        assert!(set_rect_float_with(
            &windows,
            &events,
            bar,
            AREA_PROPERTY,
            [1.0, 2.0, 3.0, 4.0]
        ));
        let registry = lock(&windows);
        let window = &registry.windows[&bar];
        assert!(window.loaded_state);
        assert_eq!(window.flags, NEW_WINDOW_FLAGS | 8);
        assert_eq!(
            registry.rect_field(bar, AREA_PROPERTY),
            Some([1.0, 2.0, 3.0, 4.0])
        );
    }

    #[test]
    fn an_icon_button_is_a_button() {
        let mut registry = WindowRegistry::new();
        let (icon, factory) = registry.create(ICON_BUTTON_CLASS).unwrap();
        assert!(!factory);
        let window = &registry.windows[&icon];
        assert_eq!(class_id_with(&registry, icon), BUTTON_CLASS);
        assert!(matches!(family(window), Family::Button));
        assert!(window.loaded_state);
        assert_eq!(window.flags, NEW_WINDOW_FLAGS | BUTTON_STATE_FLAG);
        // A factory the script registered for the id takes precedence.
        registry.factories.insert(ICON_BUTTON_CLASS);
        let (custom, factory) = registry.create(ICON_BUTTON_CLASS).unwrap();
        assert!(factory);
        assert_eq!(class_id_with(&registry, custom), ICON_BUTTON_CLASS);
    }

    #[test]
    fn a_dialog_starts_with_flags_eight_and_four_and_takes_an_area() {
        let mut registry = WindowRegistry::new();
        let (dialog, _) = registry.create(DIALOG_CLASS).unwrap();
        let window = &registry.windows[&dialog];
        assert!(window.loaded_state);
        assert_eq!(window.flags, NEW_WINDOW_FLAGS | 8 | 4);
        let windows = Mutex::new(registry);
        let sent = std::cell::RefCell::new(Vec::new());
        let events = |event| sent.borrow_mut().push(event);
        assert!(set_rect_float_with(
            &windows,
            &events,
            dialog,
            AREA_PROPERTY,
            [1.0, 2.0, 3.0, 4.0]
        ));
        assert_eq!(
            lock(&windows).rect_field(dialog, AREA_PROPERTY),
            Some([1.0, 2.0, 3.0, 4.0])
        );
    }

    #[test]
    fn procedures_that_leave_the_area_alone_do_not_block_a_move() {
        let mut registry = WindowRegistry::new();
        let (window, _) = registry.create(WINDOW_CLASS).unwrap();
        let entry = registry.windows.get_mut(&window).unwrap();
        entry.procedures = true;
        entry.layouts = vec![LayoutProc::Scroll([1, 2])];
        entry.events.insert(AREA_CHANGE_MESSAGE);
        assert!(!area_reaches_procedures(&registry, window));
        let entry = registry.windows.get_mut(&window).unwrap();
        entry.layouts.push(LayoutProc::Simple(5));
        assert!(!area_reaches_procedures(&registry, window));
        let entry = registry.windows.get_mut(&window).unwrap();
        entry.layouts.push(LayoutProc::Other);
        assert!(area_reaches_procedures(&registry, window));
        // A window whose only procedure was a trigger hook has none left.
        let entry = registry.windows.get_mut(&window).unwrap();
        entry.layouts = vec![LayoutProc::Hook { keys: false }];
        let hook =
            triggers::register(&mut registry, window, 0, 0, false, Some(Vec::new())).unwrap();
        assert!(triggers::remove_with(&mut registry, hook));
        assert!(!registry.windows[&window].procedures);
        assert!(!area_reaches_procedures(&registry, window));
    }

    #[test]
    fn setting_the_area_of_a_laid_out_window_runs_its_layouts() {
        let mut registry = WindowRegistry::new();
        registry.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some(display_area((800, 600)));
        let layer = registry.add_native(0, 0x10, false).unwrap();
        let mut make = |layouts: Vec<LayoutProc>| {
            let (handle, _) = registry.create(WINDOW_CLASS).unwrap();
            let window = registry.windows.get_mut(&handle).unwrap();
            window
                .properties
                .insert(AREA_PROPERTY, PropertyValue::Rect([0.0, 0.0, 100.0, 50.0]));
            window.procedures = !layouts.is_empty();
            window.layouts = layouts;
            handle
        };
        let panel = make(Vec::new());
        let icon = make(vec![LayoutProc::Simple(9)]);
        let other = make(Vec::new());
        let hud = make(vec![LayoutProc::Other]);
        registry.insert_child(panel, icon).unwrap();
        registry.insert_child(other, hud).unwrap();
        let windows = Mutex::new(registry);
        let events = |_| {};
        add_child(&windows, &events, layer, panel);
        add_child(&windows, &events, layer, other);
        // The right anchor moves the area by the parent's width.
        assert!(set_rect_float_with(
            &windows,
            &events,
            icon,
            AREA_PROPERTY,
            [-24.0, 11.0, 4.0, 39.0]
        ));
        assert_eq!(
            lock(&windows).windows[&icon].actual,
            Some([76.0, 11.0, 104.0, 39.0])
        );
        // A child with a procedure that OpenHood does not model.
        assert!(!set_rect_float_with(
            &windows,
            &events,
            other,
            AREA_PROPERTY,
            [1.0, 1.0, 2.0, 2.0]
        ));
    }

    /// A script of Create a Sim sets the area of a window it did not find. That
    /// once ended a session.
    #[test]
    fn an_area_for_no_window_changes_nothing() {
        let mut registry = WindowRegistry::new();
        let (window, _) = registry.create(WINDOW_CLASS).unwrap();
        let before = registry.windows[&window].actual;
        let windows = Mutex::new(registry);
        let events = |_| panic!("an event without a window");
        let set = |handle, property| {
            set_rect_float_with(&windows, &events, handle, property, [1.0, 2.0, 3.0, 4.0])
        };
        for property in [AREA_PROPERTY, frame_border::WIDTH, GRID_GUTTERS_PROPERTY] {
            assert!(set(0, property), "zero, {property:#x}");
            assert!(set(window + 0x100, property), "expired, {property:#x}");
        }
        // The main window and a property the window lacks stay refused.
        assert!(!set(MAIN_WINDOW, AREA_PROPERTY));
        assert!(!set(window, GRID_GUTTERS_PROPERTY));
        assert_eq!(lock(&windows).windows[&window].actual, before);
    }

    #[test]
    fn detached_windows_round_trip_until_an_ancestor_needs_placement() {
        let mut registry = WindowRegistry::new();
        let (parent, _) = registry.create(WINDOW_CLASS).unwrap();
        let (child, _) = registry.create(WINDOW_CLASS).unwrap();
        registry.insert_child(parent, child).unwrap();
        let point = [4.0, -6.0];
        let screen = registry.window_to_screen(child, point).unwrap();
        assert_eq!(
            registry.screen_to_window(child, screen),
            Some((true, point))
        );

        let window = registry.windows.get_mut(&parent).unwrap();
        window.procedures = true;
        window.layouts.push(LayoutProc::Simple(9));
        assert_eq!(registry.window_to_screen(child, point), None);
        assert_eq!(registry.screen_to_window(child, screen), None);

        registry.windows.get_mut(&parent).unwrap().actual = Some([8.0, 3.0, 24.0, 12.0]);
        let screen = registry.window_to_screen(child, point).unwrap();
        assert_eq!(screen, [12.0, -3.0]);
        assert_eq!(
            registry.screen_to_window(child, screen),
            Some((true, point))
        );
    }

    #[test]
    fn the_area_in_use_follows_attachment_and_moves() {
        let mut registry = WindowRegistry::new();
        registry.windows.get_mut(&MAIN_WINDOW).unwrap().actual = Some(display_area((800, 600)));
        let layer = registry.add_native(0, 0x10, false).unwrap();
        assert_eq!(
            registry.windows[&layer].actual,
            Some([0.0, 0.0, 800.0, 600.0])
        );
        let mut make = |area: Option<[f32; 4]>, layouts: Vec<LayoutProc>| {
            let (handle, _) = registry.create(WINDOW_CLASS).unwrap();
            let window = registry.windows.get_mut(&handle).unwrap();
            if let Some(area) = area {
                window
                    .properties
                    .insert(AREA_PROPERTY, PropertyValue::Rect(area));
            }
            window.procedures = !layouts.is_empty();
            window.layouts = layouts;
            handle
        };
        let panel = make(Some([10.0, 20.0, 206.0, 70.0]), Vec::new());
        let icon = make(Some([-24.0, 11.0, 4.0, 39.0]), vec![LayoutProc::Simple(9)]);
        let centred = make(Some([0.0, 0.0, 40.0, 10.0]), vec![LayoutProc::Center(0.25)]);
        let hud = make(None, vec![LayoutProc::Other]);
        let plain = make(None, Vec::new());
        for child in [icon, centred, hud, plain] {
            registry.insert_child(panel, child).unwrap();
        }
        // Detached windows are not placed yet.
        assert_eq!(registry.windows[&icon].actual, None);
        assert_eq!(registry.window_to_screen(icon, [1.0, 2.0]), None);
        let windows = Mutex::new(registry);
        add_child(&windows, &|_| {}, layer, panel);
        let mut registry = lock(&windows);
        let actual = |registry: &WindowRegistry, handle| registry.windows[&handle].actual;
        assert_eq!(actual(&registry, panel), Some([10.0, 20.0, 206.0, 70.0]));
        assert_eq!(actual(&registry, icon), Some([172.0, 11.0, 200.0, 39.0]));
        assert_eq!(actual(&registry, centred), Some([78.0, 10.0, 118.0, 20.0]));
        assert_eq!(actual(&registry, hud), None);
        assert_eq!(actual(&registry, plain), Some([0.0; 4]));
        assert_eq!(
            registry.window_to_screen(icon, [1.0, 2.0]),
            Some([183.0, 33.0])
        );
        assert_eq!(registry.window_to_screen(hud, [1.0, 2.0]), None);
        assert_eq!(
            registry.screen_to_window(icon, [183.0, 33.0]),
            Some((true, [1.0, 2.0]))
        );
        assert_eq!(registry.screen_to_window(hud, [1.0, 2.0]), None);
        // At their initial state both a fade and an inflate leave the point unchanged.
        for class in [0x6f2b_6d2c, 0x4f3d_af02] {
            registry.set_procedures(icon, &[LayoutProc::Simple(9), LayoutProc::new(Some(class))]);
            assert_eq!(
                registry.window_to_screen(icon, [1.0, 2.0]),
                Some([183.0, 33.0])
            );
            assert_eq!(
                registry.screen_to_window(icon, [183.0, 33.0]),
                Some((true, [1.0, 2.0]))
            );
        }
        registry.set_procedures(icon, &[LayoutProc::Simple(9)]);
        // A resize places again the children with flag 0x800 or a layout.
        // A child with an unknown procedure becomes unknown, the others
        // keep their areas.
        registry.windows.get_mut(&centred).unwrap().flags |= 0x800;
        registry.windows.get_mut(&panel).unwrap().properties.insert(
            AREA_PROPERTY,
            PropertyValue::Rect([10.0, 20.0, 306.0, 70.0]),
        );
        drop(registry);
        move_window(&windows, &|_| {}, panel);
        let mut registry = lock(&windows);
        assert_eq!(actual(&registry, centred), Some([128.0, 10.0, 168.0, 20.0]));
        assert_eq!(actual(&registry, icon), Some([272.0, 11.0, 300.0, 39.0]));
        assert_eq!(actual(&registry, hud), None);
        assert_eq!(actual(&registry, plain), Some([0.0; 4]));
        // A move without a resize leaves the children as they are.
        registry.windows.get_mut(&centred).unwrap().actual = Some([1.0; 4]);
        registry
            .windows
            .get_mut(&panel)
            .unwrap()
            .properties
            .insert(AREA_PROPERTY, PropertyValue::Rect([0.0, 0.0, 296.0, 50.0]));
        drop(registry);
        move_window(&windows, &|_| {}, panel);
        let mut registry = lock(&windows);
        assert_eq!(actual(&registry, panel), Some([0.0, 0.0, 296.0, 50.0]));
        assert_eq!(actual(&registry, centred), Some([1.0; 4]));
        // Below an ancestor with window flag 0x400 it places them again.
        registry.windows.get_mut(&layer).unwrap().flags |= 0x400;
        registry
            .windows
            .get_mut(&panel)
            .unwrap()
            .properties
            .insert(AREA_PROPERTY, PropertyValue::Rect([5.0, 5.0, 301.0, 55.0]));
        drop(registry);
        move_window(&windows, &|_| {}, panel);
        let registry = lock(&windows);
        assert_eq!(actual(&registry, centred), Some([128.0, 10.0, 168.0, 20.0]));
        assert_eq!(actual(&registry, plain), Some([0.0; 4]));
        drop(registry);
        assert_eq!(
            window_screen_transform(u32::MAX, [0.0; 2], true),
            (true, None)
        );
    }

    #[test]
    fn only_image_types_with_a_reader_load_images() {
        assert_eq!(load_ui_image(0, 0, 0), Some(0));
        assert_eq!(load_ui_hit_mask(0, 0, 0), Some(0));
        assert_eq!(load_ui_image(1, 0, 0x1234_5678), Some(0));
        assert_eq!(load_ui_image(1, 0, BUILT_IMAGE_TYPE), Some(0));
        assert_eq!(load_ui_hit_mask(1, 0, 0x2f7d_0032), Some(0));
        assert_eq!(hit_mask_type(0x2f7d_0000), Some(true));
        assert_eq!(hit_mask_type(0x2f7d_0031), Some(true));
        assert_eq!(hit_mask_type(u32::MAX), Some(true));
        // Without the game lookup the resource cannot be checked.
        if crate::resources::installed_resource_exists(&oh_dbpf::Tgi {
            type_id: 0x2f7d_0004,
            group: 0,
            instance: 1,
        })
        .is_none()
        {
            assert_eq!(load_ui_image(1, 0, 0x2f7d_0004), None);
            assert_eq!(load_ui_image(1, 0, 0x0580_a2b5), None);
            assert_eq!(load_ui_hit_mask(1, 0, 0x2f7d_0000), None);
            assert_eq!(load_ui_hit_mask(1, 0, u32::MAX), None);
        }
    }

    #[test]
    fn children_are_indexed_from_the_head_and_reordered_around_leading_ones() {
        let mut windows = WindowRegistry::new();
        let (parent, _) = windows.create(0x0aa0_0002).unwrap();
        let mut make = |leading: bool| {
            let (child, _) = windows.create(0x0aa0_0002).unwrap();
            if leading {
                windows.windows.get_mut(&child).unwrap().flags |= LEADING_CHILD;
            }
            windows.insert_child(parent, child).unwrap();
            child
        };
        let a = make(false);
        let b = make(false);
        let l = make(true);
        let m = make(true);
        let order = |windows: &WindowRegistry| windows.windows[&parent].children.clone();
        // A child goes ahead of the first one without flag 0x40, so leading
        // children keep their order and the others insert at their front.
        assert_eq!(order(&windows), [l, m, b, a]);
        assert_eq!(windows.child_at(parent, 0), Some(l));
        assert_eq!(windows.child_at(parent, 3), Some(a));
        assert_eq!(windows.child_at(parent, 4), None);
        assert_eq!(windows.child_at(parent, u32::MAX), None);
        windows.move_draw_order(a, true).unwrap();
        assert_eq!(order(&windows), [l, m, a, b]);
        windows.move_draw_order(a, false).unwrap();
        assert_eq!(order(&windows), [l, m, b, a]);
        windows.move_draw_order(m, true).unwrap();
        assert_eq!(order(&windows), [m, l, b, a]);
        windows.move_draw_order(m, false).unwrap();
        assert_eq!(order(&windows), [l, m, b, a]);
        assert!(windows.move_draw_order(parent, true).is_none());
        assert_eq!(child_by_index_with(&mut windows, MAIN_WINDOW, 0), 0);
        let layer = windows.add_native(0, 1, false).unwrap();
        let front = windows.add_native(0, 2, true).unwrap();
        assert_eq!(child_by_index_with(&mut windows, MAIN_WINDOW, 0), front);
        assert_eq!(child_by_index_with(&mut windows, MAIN_WINDOW, 1), layer);
        assert_eq!(child_by_index_with(&mut windows, MAIN_WINDOW, 2), 0);
        assert_eq!(child_by_index_with(&mut windows, MAIN_WINDOW, u32::MAX), 0);
        assert_eq!(windows.windows[&front].script_refs, 1);
        assert_eq!(windows.windows[&layer].script_refs, 1);
        assert_eq!(child_by_index(u32::MAX, 0), 0);
    }

    #[test]
    fn cursors_keep_the_window_and_truncated_pick_point_by_id() {
        register_window_cursor(0x7001, main_window(), [3.9, -2.7], true);
        register_window_cursor(0x7002, u32::MAX, [1.0, 1.0], true);
        {
            let windows = lock(&WINDOWS);
            assert_eq!(
                windows.cursors.get(&0x7001),
                Some(&(main_window(), [3, -2]))
            );
            assert!(!windows.cursors.contains_key(&0x7002));
        }
        register_window_cursor(0x7001, u32::MAX, [0.0, 0.0], false);
        assert!(!lock(&WINDOWS).cursors.contains_key(&0x7001));
        invalidate_cursor(main_window());
    }

    #[test]
    fn the_headless_main_window_has_no_scene_window() {
        assert_eq!(child_by_id(main_window(), 0x034B_248B, false), 0);
        for id in [0x034B_248B, 0x0372_D500] {
            assert_eq!(child_by_id(0, id, false), 0);
            assert_eq!(child_by_id(u32::MAX, id, true), 0);
        }
    }

    #[test]
    fn factory_windows_keep_the_first_delegates_of_each_property() {
        let mut windows = WindowRegistry::new();
        windows.factories.insert(0x0aa0_0001);
        let (factory, _) = windows.create(0x0aa0_0001).unwrap();
        let (plain, _) = windows.create(0x0aa0_0002).unwrap();
        let entry = |kind| CustomProperty {
            kind,
            getter: None,
            setter: None,
        };
        windows.register_delegates(factory, 7, entry(3));
        windows.register_delegates(factory, 7, entry(4));
        windows.register_delegates(factory, 8, entry(1));
        windows.register_delegates(plain, 7, entry(3));
        windows.register_delegates(u32::MAX, 7, entry(3));
        // An unknown handle is ignored as TS3W ignores it.
        register_custom_control_delegates(
            u32::MAX,
            7,
            3,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        let table = &windows.windows[&factory].custom_properties;
        assert_eq!(table[&7].kind, 3);
        assert_eq!(table[&8].kind, 1);
        assert!(windows.windows[&plain].custom_properties.is_empty());
    }

    fn hierarchy() -> WindowRegistry {
        let mut windows = WindowRegistry::new();
        for (parent, id, leading) in UI_HIERARCHY {
            assert!(windows.add_native(parent, id, leading).is_some(), "{id:#x}");
        }
        windows
    }

    #[test]
    fn instance_ids_follow_attachment_not_handle_or_control_order() {
        let mut registry = WindowRegistry::new();
        let (child, _) = registry.create(WINDOW_CLASS).unwrap();
        let (parent, _) = registry.create(WINDOW_CLASS).unwrap();
        let layer = registry.add_native(0, 37, false).unwrap();
        registry.insert_child(parent, child).unwrap();
        registry.insert_child(layer, parent).unwrap();
        assert_eq!(registry.instance_id(MAIN_WINDOW), 1);
        assert_eq!(registry.instance_id(layer), 2);
        assert_eq!(registry.instance_id(child), 0);
        assert_eq!(registry.instance_id(parent), 0);
        assert_eq!(registry.instance_id(u32::MAX), 0);
        let windows = Mutex::new(registry);
        attach(&windows, &|_| {}, parent);
        let ids = || {
            let r = lock(&windows);
            [r.instance_id(parent), r.instance_id(child)]
        };
        assert_eq!(ids(), [3, 4]);
        grid::detach(&windows, &|_| {}, parent);
        assert_eq!(ids(), [3, 4]);
        lock(&windows).set_layout_property(parent, ID_PROPERTY, 37);
        attach(&windows, &|_| {}, parent);
        assert_eq!(ids(), [5, 6]);
        assert_eq!(lock(&windows).instance_id(layer), 2);
    }

    #[test]
    fn the_ui_hierarchy_hangs_its_layers_under_the_top_window() {
        let windows = hierarchy();
        let top = windows.child(MAIN_WINDOW, 0x0372_D500, false).unwrap();
        assert_eq!(windows.windows[&MAIN_WINDOW].children, [top]);
        let map_tags = windows.child(top, 0x0372_D50C, false).unwrap();
        assert_eq!(windows.child(MAIN_WINDOW, 0x0372_D50C, false), None);
        assert_eq!(
            windows.child(MAIN_WINDOW, 0x0372_D50C, true),
            Some(map_tags)
        );
        let pair = windows.child(top, 0x0372_D502, false).unwrap();
        assert_eq!(windows.child(top, 0x0372_D50B, false), None);
        let ids = |handle: u32| -> Vec<u32> {
            windows.windows[&handle]
                .children
                .iter()
                .map(|child| windows.windows[child].id)
                .collect()
        };
        // Each new child goes ahead of the first child without flag 0x40.
        assert_eq!(ids(pair), [0x0372_D50B, 0x0372_D503]);
        assert_eq!(
            ids(top),
            [
                0x0372_D501,
                0x0372_D508,
                0x0372_D507,
                0x0372_D512,
                0x0372_D510,
                0x0372_D50F,
                0x0372_D50A,
                0x0372_D506,
                0x0372_D505,
                0x0372_D504,
                0x0372_D50E,
                0x0372_D50D,
                0x0372_D502,
                0x0372_D511,
                0x0372_D50C,
            ]
        );
        assert_eq!(windows.windows[&map_tags].flags, 0x6013);
        assert!(windows.windows[&map_tags].attached);
        let leading = windows.child(top, 0x0372_D509, true).unwrap();
        assert_eq!(windows.windows[&leading].flags, 0x6053);
    }

    #[test]
    fn a_layer_under_a_missing_parent_is_not_created() {
        let mut windows = WindowRegistry::new();
        assert_eq!(windows.add_native(0x0372_D500, 0x0372_D50C, false), None);
        assert!(windows.windows[&MAIN_WINDOW].children.is_empty());
    }

    const LAYOUT: &[u8] = b"\xef\xbb\xbf<?xml version=\"1.0\" encoding=\"utf-8\"?>\
        <graph class=\"Layout\" type=\"Layout\">\
          <object cls=\"Sims3CustomWindow\" clsid=\"0x03aa4128\" id=\"0x00000001\">\
            <prop name=\"Area\" propid=\"0xeec1b005\" type=\"rect\" value=\"0,0,1,1\" />\
            <prop name=\"Comment\" propid=\"Comment\" type=\"string\" value=\"note\" />\
            <prop name=\"Children\" propid=\"0xeec1b00b\" type=\"object\">\
              <object cls=\"TabControl\" clsid=\"0xabe1d879\" id=\"0x00000002\">\
                <prop name=\"ControlID\" propid=\"0xeec1b001\" type=\"uint32\" value=\"0x00000010\" />\
                <prop name=\"FillDrawable\" propid=\"0xeec1b007\" type=\"object\">\
                  <object cls=\"StdDrawable\" clsid=\"0xb03c196f\" />\
                </prop>\
              </object>\
              <object cls=\"Sims3CustomWindow\" clsid=\"0x03aa4128\">\
                <prop name=\"WindowFlags\" propid=\"0xeec1b000\" type=\"uint32\" value=\"0x00000013\" />\
                <prop name=\"CustomControlID\" propid=\"0x03aa2000\" type=\"uint32\" value=\"0x47e97a4d\" />\
                <prop name=\"Children\" propid=\"0xeec1b00b\" type=\"object\" />\
              </object>\
            </prop>\
            <prop name=\"CustomControlID\" propid=\"0x03aa2000\" type=\"uint32\" value=\"0x6c70e821\" />\
          </object>\
          <object cls=\"Window\" clsid=\"0x4ec1b8d8\" id=\"0x00000002\" />\
        </graph>";

    #[test]
    fn a_layout_reads_its_windows_in_document_order() -> Result<()> {
        let graph = parse_layout(LAYOUT)?;
        assert_eq!(graph.nodes, 4);
        assert_eq!(graph.top, [0, 3]);
        assert_eq!(
            graph.steps,
            [
                LayoutStep::Create {
                    node: 0,
                    class: 0x03aa_4128
                },
                LayoutStep::Create {
                    node: 1,
                    class: 0xabe1_d879
                },
                LayoutStep::Property {
                    node: 1,
                    property: ID_PROPERTY,
                    value: 0x10
                },
                LayoutStep::Field {
                    node: 1,
                    property: DRAWABLE_PROPERTY,
                    value: PropertyValue::Drawable(Box::new(DrawableObject::new(0xb03c_196f)))
                },
                LayoutStep::Create {
                    node: 2,
                    class: 0x03aa_4128
                },
                LayoutStep::Property {
                    node: 2,
                    property: FLAGS_PROPERTY,
                    value: 0x13
                },
                LayoutStep::Property {
                    node: 2,
                    property: CUSTOM_CONTROL_ID_PROPERTY,
                    value: 0x47e9_7a4d
                },
                LayoutStep::Children {
                    parent: 2,
                    children: vec![]
                },
                LayoutStep::Children {
                    parent: 0,
                    children: vec![1, 2]
                },
                LayoutStep::Property {
                    node: 0,
                    property: CUSTOM_CONTROL_ID_PROPERTY,
                    value: 0x6c70_e821
                },
                LayoutStep::Create {
                    node: 3,
                    class: WINDOW_CLASS
                },
            ]
        );
        // A later object replaces an earlier one with the same export id.
        assert_eq!(graph.exports, BTreeMap::from([(1, 0), (2, 3)]));
        assert!(parse_layout(b"<graph class=\"Layout\" type=\"Layout\">").is_err());
        assert!(parse_layout(b"<graph class=\"Other\" type=\"Layout\"/>").is_err());
        Ok(())
    }

    const FIELD_LAYOUT: &[u8] = br#"<?xml version="1.0" encoding="utf-8"?>
<graph class="Layout" type="Layout">
  <object cls="Button" clsid="0xeeefe2c3" id="0x00000001">
    <prop name="WindowFlags" propid="0xeec1b000" type="uint32" value="0x00002012" />
    <prop name="ControlID" propid="0xeec1b001" type="uint32" value="0x00000007" />
    <prop name="Area" propid="0xeec1b005" type="rectf" value="3,1,71.5,99" />
    <prop name="ShadeColor" propid="0xeec1b004" type="uint32" value="0xffffffff" />
    <prop name="Caption" propid="0xeec1b00a" type="string" value="Play" />
    <prop name="ButtonStateFlags" propid="0xeec1d001" type="uint32" value="0" />
    <prop name="VisibleRange" propid="0xeec1c004" type="int32" value="-3" />
    <prop name="DefaultRowHeight" propid="0xeec2b00d" type="float" value="24.5" />
    <prop name="Gutters" propid="0xeec2b001" type="struct">
      <struct cls="Borders" clsid="Borders">
        <prop name="Left" propid="1" type="float" value="15" />
        <prop name="Top" propid="2" type="float" value="10" />
        <prop name="Right" propid="3" type="float" value="30" />
        <prop name="Bottom" propid="4" type="float" value="12" />
      </struct>
    </prop>
  </object>
  <object cls="Window" clsid="0x4ec1b8d8" id="0x00000002">
    <prop name="WindowFlags" propid="0xeec1b000" type="uint32" value="0x00002013" />
    <prop name="Area" propid="0xeec1b005" type="rectf" value="0,0,10,10" />
    <prop name="WinProcs" propid="0xeec1b00c" type="object" count="1">
      <object cls="SimpleLayout" clsid="0x2f418d72">
        <prop name="Anchor" propid="0x1" type="uint32" value="5" />
      </object>
    </prop>
  </object>
</graph>"#;

    #[test]
    fn layout_fields_answer_the_property_getters_and_setters_as_ts3w_does() -> Result<()> {
        let registry = hierarchy();
        let layer = registry.child(MAIN_WINDOW, 0x0372_D50D, true).unwrap();
        let windows = Mutex::new(registry);
        let posted = RefCell::new(Vec::new());
        let events = |event: UiEvent| posted.borrow_mut().push(event);
        let graph = parse_layout(FIELD_LAYOUT)?;
        build_layout(&windows, &events, &graph, Some(layer)).unwrap();
        let (button, anchored) = (21, 22);
        {
            let registry = lock(&windows);
            let fields = &registry.windows[&button].properties;
            assert_eq!(
                fields[&AREA_PROPERTY],
                PropertyValue::Rect([3.0, 1.0, 71.5, 99.0])
            );
            assert_eq!(fields[&0xeec1_c004].word(), Some(-3_i32 as u32));
            assert_eq!(fields[&0xeec2_b00d], PropertyValue::Float(24.5));
            assert_eq!(
                fields[&0xeec2_b001],
                PropertyValue::Rect([15.0, 10.0, 30.0, 12.0])
            );
            assert_eq!(fields[&0xeec1_b00a], PropertyValue::Text("Play".into()));
            assert!(!registry.windows[&button].procedures);
            assert!(registry.windows[&anchored].procedures);
        }
        for handle in [button, anchored] {
            let mut registry = lock(&windows);
            let window = registry.windows.get_mut(&handle).unwrap();
            window
                .events
                .extend([ATTACHED_FOLLOW_UP_MESSAGE, STATE_MESSAGE, VISIBLE_MESSAGE]);
        }
        posted.borrow_mut().clear();
        let set =
            |handle, property, value| set_uint32_with(&windows, &events, handle, property, value);

        // Flags change bit by bit, lowest first; flag 1 also sends 0x21.
        assert!(set(button, FLAGS_PROPERTY, 0x2011));
        let changed = |old: u32, new: u32| UiEvent {
            second: old as i32,
            third: new as i32,
            ..window_event(button, ATTACHED_FOLLOW_UP_MESSAGE, 1)
        };
        assert_eq!(
            *posted.borrow(),
            [
                window_event(button, VISIBLE_MESSAGE, 1),
                changed(0x2012, 0x2013),
                changed(0x2013, 0x2011),
            ]
        );
        posted.borrow_mut().clear();

        // A button state change sends 0x12 (new, old). The constructor
        // already marked the button dirty, and the headless host never
        // draws it clean, so flag 8 stays as the layout wrote it.
        assert!(set(button, BUTTON_STATE_PROPERTY, 4));
        assert!(set(button, BUTTON_STATE_PROPERTY, 4));
        assert!(set(button, BUTTON_STATE_PROPERTY, 0));
        let state = |new: i32, old: i32| UiEvent {
            second: old,
            ..window_event(button, STATE_MESSAGE, new)
        };
        assert_eq!(*posted.borrow(), [state(4, 0), state(0, 4)]);
        posted.borrow_mut().clear();

        // Shade colour redraws only; a `Window` field runs the `Window`
        // hook on a button too and sends 0xE (-1).
        assert!(set(button, SHADE_COLOR_PROPERTY, 0x8000_0000));
        assert!(set(button, 0xeec1_b00e, 5));
        assert!(set(button, 0xeec1_b003, 0x101));
        assert_eq!(
            *posted.borrow(),
            [
                window_event(button, ATTACHED_FOLLOW_UP_MESSAGE, -1),
                window_event(button, ATTACHED_FOLLOW_UP_MESSAGE, -1)
            ]
        );
        assert!(!set(anchored, BUTTON_STATE_PROPERTY, 1));
        assert!(!set(button, 0x1234_5678, 1));
        // Scroll bar fields belong to scroll bars only.
        assert!(!set(button, 0xeec1_c004, 5));
        // Grid fields belong to grids only.
        assert!(!set(button, 0xeec2_b000, 1));
        assert!(set(MAIN_WINDOW, FLAGS_PROPERTY, 1));
        assert_eq!(
            uint32_field(&lock(&windows), MAIN_WINDOW, FLAGS_PROPERTY),
            Some(1)
        );

        // The anchored window's area is left to its window procedures.
        let registry = lock(&windows);
        assert_eq!(
            registry.windows[&button].properties[&0xeec1_b00e].word(),
            Some(5)
        );
        assert_eq!(
            registry.windows[&button].properties[&0xeec1_b003],
            PropertyValue::Signed(0x101)
        );
        assert!(registry.windows[&anchored].procedures);
        Ok(())
    }

    #[test]
    fn area_caption_and_grid_fields_change_as_ts3w_does() {
        let mut registry = WindowRegistry::new();
        let parent = registry.add_native(0, 0x10, false).unwrap();
        let (button, _) = registry.create(BUTTON_CLASS).unwrap();
        let (grid, _) = registry.create(GRID_CLASS).unwrap();
        let (anchored, _) = registry.create(WINDOW_CLASS).unwrap();
        registry.windows.get_mut(&anchored).unwrap().procedures = true;
        for handle in [button, grid, anchored] {
            registry
                .windows
                .get_mut(&handle)
                .unwrap()
                .events
                .extend([ATTACHED_FOLLOW_UP_MESSAGE, VISIBLE_MESSAGE]);
        }
        // The requested area of a window with procedures is readable.
        registry
            .windows
            .get_mut(&anchored)
            .unwrap()
            .properties
            .insert(AREA_PROPERTY, PropertyValue::Rect([-24.0, 11.0, 4.0, 39.0]));
        assert_eq!(
            registry.rect_field(anchored, AREA_PROPERTY),
            Some([-24.0, 11.0, 4.0, 39.0])
        );
        assert_eq!(registry.rect_field(grid, AREA_PROPERTY), None);
        let windows = Mutex::new(registry);
        let posted = RefCell::new(Vec::new());
        let events = |event: UiEvent| posted.borrow_mut().push(event);
        let area =
            |handle, rect| set_rect_float_with(&windows, &events, handle, AREA_PROPERTY, rect);
        let text = |handle, property, value: &str| {
            set_string_with(&windows, &events, handle, property, value.to_owned())
        };

        // Detached: the area is stored; the first move of a button sets
        // flag 8 without a message.
        assert!(area(button, [1.0, 2.0, 3.0, 4.0]));
        assert!(area(button, [1.0, 2.0, 3.0, 4.0]));
        assert!(text(button, CAPTION_PROPERTY, ""));
        assert!(text(button, CAPTION_PROPERTY, "Play"));
        assert!(posted.borrow().is_empty());
        assert_eq!(lock(&windows).windows[&button].flags, NEW_WINDOW_FLAGS | 8);

        // Attached: a caption change sends 0xE (2), the tooltip 0xE (-1);
        // the same caption sends nothing.
        add_child(&windows, &events, parent, button);
        posted.borrow_mut().clear();
        assert!(text(button, CAPTION_PROPERTY, "Play"));
        assert!(text(button, CAPTION_PROPERTY, "Stop"));
        assert!(text(button, TOOLTIP_PROPERTY, "Tip"));
        assert_eq!(
            *posted.borrow(),
            [
                window_event(button, ATTACHED_FOLLOW_UP_MESSAGE, CAPTION_CHANGE),
                window_event(button, ATTACHED_FOLLOW_UP_MESSAGE, -1)
            ]
        );
        posted.borrow_mut().clear();

        // A grid starts dirty with flag 8. After a draw pass cleared both,
        // as in TS3W, the first field change sets flag 8, then refreshes.
        {
            let mut registry = lock(&windows);
            let window = registry.windows.get_mut(&grid).unwrap();
            assert!(window.loaded_state);
            assert_eq!(window.flags, NEW_WINDOW_FLAGS | 8);
            window.loaded_state = false;
            window.flags = NEW_WINDOW_FLAGS;
        }
        add_child(&windows, &events, parent, grid);
        posted.borrow_mut().clear();
        assert!(set_uint32_with(&windows, &events, grid, 0xeec2_b000, 3));
        assert!(set_uint32_with(&windows, &events, grid, 0xeec2_b00e, 1));
        let refresh = window_event(grid, ATTACHED_FOLLOW_UP_MESSAGE, -1);
        assert_eq!(
            *posted.borrow(),
            [
                UiEvent {
                    second: NEW_WINDOW_FLAGS as i32,
                    third: (NEW_WINDOW_FLAGS | 8) as i32,
                    ..window_event(grid, ATTACHED_FOLLOW_UP_MESSAGE, 1)
                },
                refresh,
                refresh
            ]
        );

        // A grid refreshes its extents. A detached window only copies the
        // area, and an attached window whose child has procedures that
        // OpenHood does not model lays it out again.
        assert!(area(grid, [0.0; 4]));
        assert!(area(anchored, [0.0; 4]));
        add_child(&windows, &events, button, anchored);
        assert!(!area(button, [0.0; 4]));
        assert!(!text(grid, 0xeec1_b002, "x"));
        assert!(!area(MAIN_WINDOW, [0.0; 4]));
        let registry = lock(&windows);
        assert_eq!(
            registry.windows[&button].properties[&AREA_PROPERTY],
            PropertyValue::Rect([1.0, 2.0, 3.0, 4.0])
        );
        assert_eq!(
            registry.windows[&button].properties[&CAPTION_PROPERTY],
            PropertyValue::Text("Stop".into())
        );
    }

    #[test]
    fn scroll_bar_fields_clamp_the_target_as_ts3w_does() {
        let mut registry = WindowRegistry::new();
        let (bar, _) = registry.create(SCROLLBAR_CLASS).unwrap();
        let windows = Mutex::new(registry);
        let events = |_: UiEvent| {};
        let set = |property, value| set_uint32_with(&windows, &events, bar, property, value);
        let field = |property| scrollbar_field(&lock(&windows).windows[&bar], property);
        assert_eq!(field(SCROLLBAR_TOP), 0x100);
        assert_eq!(field(SCROLLBAR_VISIBLE), 0x10);
        // Fields that leave the target alone only refresh.
        assert!(set(SCROLLBAR_TOP, 0));
        assert!(set(SCROLLBAR_VISIBLE, 0));
        assert!(set(SCROLLBAR_VALUE, 0));
        assert!(set(SCROLLBAR_TARGET, 0));
        // The target clamps to TopBoundValue - VisibleRange and MinValue;
        // when it then equals Value no scroll starts.
        assert!(set(SCROLLBAR_TOP, 40));
        assert!(set(SCROLLBAR_VISIBLE, 10));
        assert!(set(SCROLLBAR_VALUE, 30));
        assert!(set(SCROLLBAR_TARGET, 99));
        assert_eq!(field(SCROLLBAR_TARGET), 30);
        assert_eq!(lock(&windows).windows[&bar].scroll_target, 30);
        // Snapping rounds half up to the arrow step: 28 -> 30 with step 5.
        assert!(set(SCROLLBAR_FLAGS, SCROLLBAR_SNAP));
        assert!(set(SCROLLBAR_ARROW, 5));
        assert!(set(SCROLLBAR_TARGET, 28));
        assert_eq!(field(SCROLLBAR_TARGET), 30);
        // A target away from Value starts the timed scroll.
        assert!(set(SCROLLBAR_TARGET, 10));
        assert_eq!(field(SCROLLBAR_TARGET), 10);
        assert_eq!(field(SCROLLBAR_VALUE), 30);
        assert!(lock(&windows).windows[&bar].scroll_motion.is_some());
        // A step of 0 would divide by zero in TS3W.
        assert!(set(SCROLLBAR_TARGET, 30));
        assert!(set(SCROLLBAR_ARROW, 0));
        assert!(!set(SCROLLBAR_TARGET, 31));
    }

    #[test]
    fn scene_presentation_changes_at_the_frame_boundary_without_hiding_the_hud() {
        let mut registry = WindowRegistry::new();
        let scene = &mut registry.scene_draw;
        assert!(scene.begin());
        scene.next = Some(false);
        assert!(scene.visible);
        assert!(!scene.begin());
        assert!(!scene.begin());
        scene.next = Some(true);
        assert!(!scene.visible);
        assert!(scene.begin());
        scene.next = Some(false);
        scene.next = Some(true);
        assert!(scene.begin());
        assert!(registry.windows[&MAIN_WINDOW].attached);
    }

    #[test]
    fn the_scene_window_fills_the_display_as_ts3w_does() {
        let registry = hierarchy();
        let top = registry.windows[&MAIN_WINDOW].children[0];
        let windows = Mutex::new(registry);
        let posted = RefCell::new(Vec::new());
        let events = |event: UiEvent| posted.borrow_mut().push(event);
        let scene = init_scene_with(&windows, &events, 1024, 768).unwrap();
        assert_eq!(*posted.borrow(), [load_event(LOAD_EVENT, scene)]);
        let registry = lock(&windows);
        assert_eq!(registry.windows[&MAIN_WINDOW].children, [top, scene]);
        let window = &registry.windows[&scene];
        assert_eq!(window.id, SCENE_WINDOW_ID);
        assert_eq!(window.custom, SCENE_CUSTOM_CONTROL);
        assert_eq!(window.class, 0x03aa_4128);
        assert!(window.attached);
        assert_eq!(
            window.properties[&AREA_PROPERTY],
            PropertyValue::Rect([0.0, 0.0, 1024.0, 768.0])
        );
        assert_eq!(
            registry.child(MAIN_WINDOW, SCENE_WINDOW_ID, false),
            Some(scene)
        );
        assert_eq!(
            display_size("[Options]\r\nresolution = 1024 768 0\r\nfullscreen = 0\r\n"),
            Some((1024, 768))
        );
        assert_eq!(display_size("[Options]\nresolution = 1024\n"), None);
        assert_eq!(display_size("[other]\nresolution = 1 2 3\n"), None);
    }

    #[test]
    fn moving_back_keeps_leading_children_first() {
        let mut registry = WindowRegistry::new();
        let lead = registry.add_native(0, 0x10, true).unwrap();
        let first = registry.add_native(0, 0x11, false).unwrap();
        let second = registry.add_native(0, 0x12, false).unwrap();
        let order = |registry: &WindowRegistry| registry.windows[&MAIN_WINDOW].children.clone();
        let before = order(&registry);
        registry.move_draw_order(first, false).unwrap();
        assert_eq!(*order(&registry).last().unwrap(), first);
        registry.move_draw_order(lead, false).unwrap();
        assert_eq!(order(&registry)[0], lead);
        assert!(before.contains(&second));
    }

    #[test]
    fn layout_strings_decode_once_and_script_values_are_literal() -> Result<()> {
        let graph = parse_layout(
            br#"<graph class="Layout" type="Layout">
          <object clsid="0x6f15f51b">
            <prop propid="0xeec1b00a" type="string" value="&#x416;&amp;lt;&#10;&quot;"/>
            <prop propid="0x61230000" type="string" count="3">
              <value>&lt;x&gt;&#169;</value><value><![CDATA[&amp;]]></value><value/>
            </prop>
          </object>
        </graph>"#,
        )?;
        let windows = Mutex::new(WindowRegistry::new());
        build_layout(&windows, &|_| {}, &graph, None).unwrap();
        {
            let registry = lock(&windows);
            let window = &registry.windows[&2];
            assert_eq!(window.string_field(CAPTION_PROPERTY), Some("Ж&lt;\n\""));
            assert_eq!(window.string_field(TOOLTIP_PROPERTY), Some(""));
            assert_eq!(window.string_field(FLAGS_PROPERTY), None);
            assert_eq!(
                window.properties[&0x6123_0000],
                PropertyValue::TextList(vec!["<x>©".to_owned(), "&amp;".to_owned(), String::new()])
            );
        }
        let value = "Ж &amp; 42";
        assert!(set_string_with(
            &windows,
            &|_| {},
            2,
            TOOLTIP_PROPERTY,
            value.to_owned()
        ));
        assert_eq!(
            lock(&windows).windows[&2].string_field(TOOLTIP_PROPERTY),
            Some(value)
        );
        assert!(string_property(0, CAPTION_PROPERTY).is_null());
        Ok(())
    }

    #[test]
    fn shutdown_unlinks_before_delivery_and_releases_only_unowned_windows() -> Result<()> {
        let windows = Mutex::new(WindowRegistry::new());
        let layout =
            build_layout(&windows, &|_| {}, &parse_layout(LAYOUT)?, Some(MAIN_WINDOW)).unwrap();
        let (outer, child, other, second) = (2, 3, 4, 5);
        {
            let mut registry = lock(&windows);
            for handle in [outer, child, other, second] {
                registry
                    .windows
                    .get_mut(&handle)
                    .unwrap()
                    .events
                    .insert(0x11);
            }
            let by_index = registry.child_at(outer, 0);
            let by_id = registry.child(outer, 0x10, true);
            assert_eq!(registry.retain_result(by_index), child);
            assert_eq!(registry.retain_result(by_id), child);
            triggers::register(&mut registry, child, 0, 0, false, Some(Vec::new())).unwrap();
        }
        let sent = RefCell::new(Vec::new());
        shutdown_with(
            &windows,
            &|event| {
                let registry = lock(&windows);
                assert!(registry.windows[&event.source].attached);
                assert_eq!(registry.exported_window(layout, 1), Some(outer));
                assert!(!registry.windows[&MAIN_WINDOW].children.contains(&outer));
                sent.borrow_mut().push(event);
            },
            layout,
        );
        assert_eq!(
            *sent.borrow(),
            [outer, child, other, second].map(|handle| window_event(handle, 0x11, 0))
        );
        shutdown_with(&windows, &|_| panic!("duplicate detach"), layout);
        let mut registry = lock(&windows);
        assert!(registry.windows[&MAIN_WINDOW].children.is_empty());
        assert!(registry.triggers.is_empty());
        assert_eq!(registry.exported_window(layout, 1), None);
        assert!(registry.destroy_layout(layout));
        assert!(!registry.destroy_layout(layout));
        assert!(!registry.windows[&child].attached);
        assert_eq!(registry.windows[&child].parent, None);
        assert_eq!(registry.windows.len(), 2);
        registry.release_result(child);
        assert!(registry.windows.contains_key(&child));
        registry.release_result(child);
        registry.release_result(child);
        assert_eq!(registry.windows.len(), 1);
        Ok(())
    }

    #[test]
    fn shutdown_keeps_windows_added_manually_and_script_exports() -> Result<()> {
        let windows = Mutex::new(WindowRegistry::new());
        let layout = build_layout(&windows, &|_| {}, &parse_layout(LAYOUT)?, None).unwrap();
        let (manual, retained) = {
            let mut registry = lock(&windows);
            let result = registry.exported_window(layout, 2);
            (
                registry.exported_window(layout, 1).unwrap(),
                registry.retain_result(result),
            )
        };
        add_child(&windows, &|_| {}, MAIN_WINDOW, manual);
        shutdown_with(&windows, &|_| panic!("manual link removed"), layout);
        let mut registry = lock(&windows);
        assert!(registry.windows[&manual].attached);
        assert_eq!(registry.windows[&manual].parent, Some(MAIN_WINDOW));
        assert!(registry.windows.contains_key(&retained));
        registry.release_result(retained);
        assert!(!registry.windows.contains_key(&retained));
        assert!(registry.destroy_layout(layout));
        Ok(())
    }

    /// `CatalogProductFilter` keeps its cells in a list until all are made.
    /// The collector may finalize their layouts before the first one gets
    /// into the grid.
    #[test]
    fn a_control_held_only_by_its_script_outlives_its_layout() -> Result<()> {
        let windows = Mutex::new(WindowRegistry::new());
        // The script keeps the reference of its first wrapper of a window and
        // returns those of all later lookups.
        let wrapped = RefCell::new(BTreeSet::new());
        let wrap = |handle| {
            if handle != 0 && !wrapped.borrow_mut().insert(handle) {
                lock(&windows).release_result(handle);
            }
        };
        let script = |event: UiEvent| {
            post(&windows, event, |event| {
                wrap(event.source);
                wrap(event.destination);
                lock(&windows).release_result(event.window);
            });
        };
        let layout = build_layout(&windows, &script, &parse_layout(LAYOUT)?, None).unwrap();
        let cell = {
            let mut registry = lock(&windows);
            let result = registry.exported_window(layout, 1);
            registry.retain_result(result)
        };
        wrap(cell);
        assert!(lock(&windows).destroy_layout(layout));
        assert!(lock(&windows).windows.contains_key(&cell));
        add_child(&windows, &script, MAIN_WINDOW, cell);
        assert!(lock(&windows).windows[&cell].attached);
        grid::remove_child(&windows, &script, MAIN_WINDOW, cell);
        assert_eq!(lock(&windows).windows[&cell].script_refs, 1);
        lock(&windows).release_result(cell);
        assert!(!lock(&windows).windows.contains_key(&cell));
        Ok(())
    }

    #[test]
    fn layouts_parents_and_children_follow_ts3w() -> Result<()> {
        let registry = hierarchy();
        let layer = registry.child(MAIN_WINDOW, 0x0372_D50D, true).unwrap();
        let windows = Mutex::new(registry);
        let events = |_: UiEvent| {};
        let graph = parse_layout(FIELD_LAYOUT)?;
        let layout = build_layout(&windows, &events, &graph, None).unwrap();
        let (button, anchored) = (21, 22);
        let mut registry = lock(&windows);
        assert_eq!(registry.windows[&button].parent, None);
        assert!(registry.insert_child(layer, button).is_some());
        assert_eq!(registry.windows[&button].parent, Some(layer));
        // The layout's last reference takes its unparented top windows.
        assert!(registry.destroy_layout(layout));
        assert!(!registry.destroy_layout(layout));
        assert!(registry.windows.contains_key(&button));
        assert!(!registry.windows.contains_key(&anchored));
        Ok(())
    }

    #[test]
    fn a_layout_posts_custom_control_events_as_ts3w_does() -> Result<()> {
        let mut registry = hierarchy();
        registry.factories.insert(0xabe1_d879);
        let layer = registry.child(MAIN_WINDOW, 0x0372_D50D, true).unwrap();
        let windows = Mutex::new(registry);
        let posted = RefCell::new(Vec::new());
        let events = |event: UiEvent| {
            posted.borrow_mut().push(event);
            // `OnCustomControlLoad` adds an attach handler to the proxy.
            if event.kind == LOAD_EVENT {
                lock(&windows)
                    .windows
                    .get_mut(&event.source)
                    .unwrap()
                    .events
                    .insert(ATTACH_MESSAGE);
            }
        };
        let graph = parse_layout(LAYOUT)?;
        let layout = build_layout(&windows, &events, &graph, Some(layer)).unwrap();
        let (proxy, tab, inner, plain) = (21, 22, 23, 24);
        assert_eq!(layout, 25);
        let load = |kind, source| load_event(kind, source);
        let attach = |handle| window_event(handle, ATTACH_MESSAGE, 0);
        assert_eq!(
            *posted.borrow(),
            [
                load(PRELOAD_EVENT, tab),
                load(LOAD_EVENT, inner),
                load(LOAD_EVENT, proxy),
                load(LOAD_EVENT, tab),
                attach(tab),
                attach(inner),
                attach(proxy),
                load(LOAD_EVENT, proxy),
            ]
        );
        let registry = lock(&windows);
        assert_eq!(registry.windows[&proxy].children, [tab, inner]);
        assert_eq!(registry.windows[&layer].children, [plain, proxy]);
        assert_eq!(registry.windows[&proxy].custom, 0x6c70_e821);
        assert_eq!(registry.windows[&inner].custom, 0x47e9_7a4d);
        assert_eq!(registry.windows[&tab].custom, 0xabe1_d879);
        assert_eq!(registry.windows[&tab].class, 0xabe1_d879);
        assert_eq!(registry.windows[&plain].custom, 0);
        assert_eq!(registry.child(MAIN_WINDOW, 0x10, true), Some(tab));
        assert!([proxy, tab, inner, plain]
            .iter()
            .all(|handle| registry.windows[handle].attached));
        assert_eq!(registry.exported_window(layout, 1), Some(proxy));
        assert_eq!(registry.exported_window(layout, 2), Some(plain));
        assert_eq!(registry.exported_window(layout, 3), None);
        Ok(())
    }

    #[test]
    fn a_factory_window_attached_again_posts_preload_first() {
        let mut registry = WindowRegistry::new();
        registry.factories.insert(0xabe1_d879);
        let (tab, factory) = registry.create(0xabe1_d879).unwrap();
        assert!(factory);
        registry.windows.get_mut(&tab).unwrap().loaded = true;
        let windows = Mutex::new(registry);
        let posted = RefCell::new(Vec::new());
        attach(&windows, &|event| posted.borrow_mut().push(event), tab);
        assert_eq!(
            *posted.borrow(),
            [load_event(PRELOAD_EVENT, tab), load_event(LOAD_EVENT, tab)]
        );
    }
}
