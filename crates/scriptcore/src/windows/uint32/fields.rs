//! Integer fields by declaring class. Layout overrides take precedence over
//! the constructor values, including explicit zeros and negative counts.
use super::*;

const CUSTOM_DIALOG: u32 = 0x03aa_4148;
const CUSTOM_BUTTON: u32 = 0x03aa_4138;
const CUSTOM_WINDOW: u32 = 0x03aa_4128;
const MODAL: u32 = 0xeec2_c012;

/// Negative answers require a complete class table. A loaded field or
/// registered script accessor is evidence against treating a miss as benign.
pub(super) fn absent(w: &Window, id: u32) -> bool {
    if w.properties.contains_key(&id)
        || w.custom_properties.contains_key(&id)
        || matches!(id, 0xeec1_b000..=0xeec1_b010)
        || (CUSTOM_PROXY_CLASSES.contains(&w.class)
            && matches!(
                id,
                CUSTOM_CONTROL_ID_PROPERTY | CUSTOM_CONTROL_FLAGS_PROPERTY
            ))
    {
        return false;
    }
    if w.factory {
        return false;
    }
    !match w.class {
        WINDOW_CLASS | CUSTOM_WINDOW => false,
        BUTTON_CLASS | CUSTOM_BUTTON => {
            matches!(id, 0xeec1_d001..=0xeec1_d006 | 0xeec1_d00a..=0xeec1_d00f)
        }
        GRID_CLASS => {
            matches!(id, 0xeec2_b000 | 0xeec2_b001 | 0xeec2_b005 | 0xeec2_b009..=0xeec2_b011 | 0xaf58_f7d1..=0xaf58_f7d3)
        }
        TEXT_CLASS => matches!(id, 0x6f43_fccd..=0x6f43_fcd2),
        TEXT_EDIT_CLASS => matches!(id, 0x0ff1_1730..=0x0ff1_173f),
        COMBO_BOX_CLASS => matches!(id, 0xaf58_f7d1 | 0xaf58_f7d3..=0xaf58_f7de),
        SCROLLBAR_CLASS => matches!(id, 0xeec1_c001..=0xeec1_c00a),
        SLIDER => matches!(id, 0xeec1_e001..=0xeec1_e004),
        SPINNER => matches!(id, 0xeec1_f001..=0xeec1_f006),
        DIALOG_CLASS | CUSTOM_DIALOG | MESSAGE_DIALOG => {
            matches!(id, 0xeec2_a001..=0xeec2_a00c)
                || (w.class == MESSAGE_DIALOG
                    && matches!(id, 0xeec2_c000..=0xeec2_c004 | 0xeec2_c007 | 0xeec2_c00b..=0xeec2_c012))
        }
        _ => return false,
    }
}

pub(super) struct Field {
    pub owner: Owner,
    pub initial: u32,
    kind: FieldKind,
    array: bool,
}

impl Field {
    pub fn write(&self, w: &mut Window, id: u32, value: u32) {
        // A one-element source has the wrong count for a palette. Native
        // property dispatch still runs the declaring class's change hook.
        if self.array {
            return;
        }
        match id {
            ID_PROPERTY => w.id = value,
            CUSTOM_CONTROL_ID_PROPERTY => w.custom = value,
            DRAW_STATE_PROPERTY => w.store_state(value),
            _ => {}
        }
        let stored = match self.kind {
            _ if id == MODAL => PropertyValue::Bool(value as u8 != 0),
            FieldKind::Word => PropertyValue::Unsigned(value),
            FieldKind::Signed => PropertyValue::Signed(value as i32),
        };
        w.properties.insert(id, stored);
    }
}

pub(super) fn describe(w: &Window, id: u32) -> Option<Field> {
    use FieldKind::{Signed, Word};
    use Owner::{DirtyLayout, Window};
    if let Some((owner, kind)) = plain_field(w, id) {
        let initial = match id {
            0xeec1_b00e | CUSTOM_CONTROL_FLAGS_PROPERTY | combo::ALIGNMENT | combo::FLAGS => 1,
            0x6f43_fccd
            | combo::VISIBLE_COUNT
            | grid::GRID_COLUMN_COUNT_PROPERTY
            | grid::GRID_ROW_COUNT_PROPERTY => u32::MAX,
            grid::GRID_FLAGS_PROPERTY => grid::GRID_DEFAULT_FLAGS,
            SCROLLBAR_ORIENTATION => 2,
            _ if w.class == SCROLLBAR_CLASS => SCROLLBAR_DEFAULTS
                .iter()
                .find(|(key, _)| *key == id)
                .map_or(0, |(_, value)| *value as u32),
            _ => 0,
        };
        return Some(Field {
            owner,
            kind,
            initial,
            array: false,
        });
    }
    if w.factory {
        return None;
    }
    // Properties with enum accessors use a single unsigned word. The
    // accessor copies its bits without clamping to the managed enum.
    let (owner, kind, initial) = match (w.class, id) {
        (CUSTOM_WINDOW, CUSTOM_CONTROL_ID_PROPERTY) => (Window, Word, 0),
        (CUSTOM_BUTTON | CUSTOM_DIALOG, CUSTOM_CONTROL_ID_PROPERTY) => (DirtyLayout, Word, 0),
        (BUTTON_CLASS | CUSTOM_BUTTON, 0xeec1_d002..=0xeec1_d005 | 0xeec1_d00b..=0xeec1_d00f) => {
            let initial = match id {
                0xeec1_d003 | 0xeec1_d004 => 1,
                0xeec1_d00c => 4,
                0xeec1_d00d => 3,
                _ => 0,
            };
            (DirtyLayout, Word, initial)
        }
        (TEXT_CLASS, 0x6f43_fccf..=0x6f43_fcd2) => {
            let initial = match id {
                0x6f43_fccf => 4,
                0x6f43_fcd0 => 3,
                0x6f43_fcd1 => 5,
                _ => 0,
            };
            (Window, Word, initial)
        }
        (
            TEXT_EDIT_CLASS,
            0x0ff1_1730 | EDIT_COLORS | 0x0ff1_1734..=0x0ff1_173a | 0x0ff1_173d | 0x0ff1_173e,
        ) => {
            let initial = match id {
                0x0ff1_1730 => 0x154,
                EDIT_COLORS => DEFAULT_EDIT_COLORS[0],
                0x0ff1_1735 => u32::MAX,
                0x0ff1_1738 => 10,
                0x0ff1_173d => 4,
                0x0ff1_173e => 3,
                _ => 0,
            };
            (Window, Word, initial)
        }
        (COMBO_BOX_CLASS, combo::COLORS) => (DirtyLayout, Word, w.combo_colors()[0]),
        (COMBO_BOX_CLASS, 0xaf58_f7dd) => (DirtyLayout, Word, 0xff71_8aad),
        (DIALOG_CLASS | CUSTOM_DIALOG | MESSAGE_DIALOG, 0xeec2_a002) => (DirtyLayout, Word, 0x3f),
        (DIALOG_CLASS | CUSTOM_DIALOG | MESSAGE_DIALOG, 0xeec2_a006) => (DirtyLayout, Word, 0),
        (DIALOG_CLASS | CUSTOM_DIALOG | MESSAGE_DIALOG, 0xeec2_a007) => {
            (DirtyLayout, Word, u32::MAX)
        }
        (MESSAGE_DIALOG, 0xeec2_c000 | MODAL) => (DirtyLayout, Word, 1),
        (MESSAGE_DIALOG, 0xeec2_c002 | 0xeec2_c00b) => (DirtyLayout, Word, 0),
        (MESSAGE_DIALOG, 0xeec2_c004) => (DirtyLayout, Word, 0xff00_0000),
        (MESSAGE_DIALOG, 0xeec2_c00f) => (DirtyLayout, Word, 3),
        (SLIDER, 0xeec1_e001 | 0xeec1_e002) => (DirtyLayout, Signed, 0),
        (SLIDER, 0xeec1_e003) => (DirtyLayout, Signed, 256),
        (SLIDER, 0xeec1_e004) => (DirtyLayout, Word, 2),
        (SPINNER, 0xeec1_f001 | 0xeec1_f004) => (Window, Signed, 0),
        (SPINNER, 0xeec1_f002) => (Window, Signed, 1),
        (SPINNER, 0xeec1_f003) => (Window, Word, 100),
        (SPINNER, 0xeec1_f005) => (Window, Signed, 256),
        (SPINNER, 0xeec1_f006) => (Window, Word, 2),
        _ => return None,
    };
    Some(Field {
        owner,
        kind,
        initial,
        array: palette(id),
    })
}
