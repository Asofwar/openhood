use super::*;
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

type Sent = (u32, [i32; 3], String);

struct Field {
    windows: Mutex<WindowRegistry>,
    handle: u32,
    sent: RefCell<Vec<Sent>>,
    accept: Cell<bool>,
}

impl Field {
    fn new(properties: &[(u32, u32)]) -> Self {
        let mut registry = WindowRegistry::new();
        let handle = registry.add_native(0, 7, false).unwrap();
        let window = registry.windows.get_mut(&handle).unwrap();
        window.class = TEXT_EDIT_CLASS;
        window.attached = true;
        window.id = 7;
        window.events.extend([
            TEXT_VALIDATE,
            TEXT_CHANGE,
            VALUE_CHANGE,
            TEXT_ACCEPT,
            TEXT_ERROR,
            TEXT_TAB,
        ]);
        window
            .properties
            .insert(ID_PROPERTY, PropertyValue::Unsigned(7));
        for &(property, value) in properties {
            window
                .properties
                .insert(property, PropertyValue::Unsigned(value));
        }
        Self {
            windows: Mutex::new(registry),
            handle,
            sent: RefCell::default(),
            accept: Cell::new(true),
        }
    }

    /// Runs one input and returns the kinds of the events it sent.
    fn run(&self, input: impl FnOnce(&Mutex<WindowRegistry>, Events, u32)) -> Vec<u32> {
        let events = |event: UiEvent, text: &[u16]| {
            // The script may call the UI while it hears an event.
            let mut registry = self.windows.try_lock().expect("the registry is locked");
            for owner in [event.window, event.source, event.destination] {
                registry.release_result(owner);
            }
            self.sent.borrow_mut().push((
                event.kind,
                [event.argument, event.second, event.third],
                String::from_utf16(text).unwrap(),
            ));
            self.accept.get()
        };
        self.sent.borrow_mut().clear();
        input(&self.windows, &events, self.handle);
        self.sent.borrow().iter().map(|sent| sent.0).collect()
    }

    fn typed(&self, text: &str) -> Vec<u32> {
        self.run(|windows, events, handle| {
            for typed in text.chars() {
                character(windows, events, handle, typed);
            }
        })
    }

    fn key(&self, code: i32, modifiers: i32) -> Vec<u32> {
        self.run(|windows, events, handle| key(windows, events, handle, code, modifiers))
    }

    fn paste(&self, text: &str) -> Vec<u32> {
        self.run(|windows, events, handle| paste(windows, events, handle, text))
    }

    /// The text with `|` at the caret and `^` at another end of a selection.
    fn text(&self) -> String {
        let registry = lock(&self.windows);
        let Content {
            mut text,
            caret,
            anchor,
        } = Content::read(&registry.windows[&self.handle]);
        text.insert(caret, u16::from(b'|'));
        if anchor != caret {
            text.insert(anchor + usize::from(anchor > caret), u16::from(b'^'));
        }
        String::from_utf16(&text).unwrap()
    }
}

const LEFT: i32 = 37;
const RIGHT: i32 = 39;
const HOME: i32 = 36;
const END: i32 = 35;
const CHANGED: [u32; 3] = [TEXT_VALIDATE, TEXT_CHANGE, VALUE_CHANGE];

#[test]
fn characters_enter_at_the_caret_and_replace_the_selection() {
    let field = Field::new(&[]);
    assert_eq!(field.typed("A"), CHANGED);
    field.typed("na");
    assert_eq!(
        field.sent.borrow()[4],
        (TEXT_CHANGE, [7, 3, 0], "Ana".into())
    );
    field.key(LEFT, 0);
    field.typed("n");
    assert_eq!(field.text(), "Ann|a");
    field.key(HOME, SHIFT);
    assert_eq!(field.text(), "|Ann^a");
    field.typed("\u{416}");
    assert_eq!(field.text(), "\u{416}|a");
    // Control characters are no text, and one line takes no line feed.
    assert!(field.typed("\t\n\u{8}").is_empty());
    let lines = Field::new(&[(STATE, INITIAL_STATE | ACCEPTS_RETURN)]);
    lines.typed("a\nb");
    assert_eq!(lines.text(), "a\nb|");
}

#[test]
fn a_refused_character_and_a_full_field_change_nothing() {
    let field = Field::new(&[(MAX_LENGTH, 2)]);
    field.accept.set(false);
    assert_eq!(field.typed("x"), [TEXT_VALIDATE]);
    assert_eq!(field.text(), "|");
    field.accept.set(true);
    field.typed("ab");
    assert_eq!(field.typed("c"), [TEXT_ERROR]);
    assert_eq!(field.sent.borrow()[0].1, [7, CAPACITY_REACHED, 0]);
    // A full field still exchanges what is selected.
    field.key(LEFT, SHIFT);
    assert_eq!(field.typed("c"), CHANGED);
    assert_eq!(field.text(), "ac|");
    let read_only = Field::new(&[(STATE, INITIAL_STATE | READ_ONLY)]);
    assert!(read_only.typed("a").is_empty());
}

#[test]
fn deleting_keys_take_the_selection_or_a_neighbour() {
    let field = Field::new(&[]);
    field.typed("ab\u{1f600}c");
    field.key(LEFT, 0);
    assert_eq!(field.key(8, 0), CHANGED);
    assert_eq!(field.text(), "ab|c");
    assert_eq!(field.key(46, 0), CHANGED);
    assert_eq!(field.key(46, 0), [TEXT_ERROR]);
    assert_eq!(field.sent.borrow()[0].1, [7, CURSOR_LIMIT, 0]);
    field.key(HOME, SHIFT);
    assert_eq!(field.key(8, 0), CHANGED);
    assert_eq!(field.key(8, 0), [TEXT_ERROR]);
    assert_eq!(field.text(), "|");
}

#[test]
fn the_caret_moves_by_characters_words_and_ends() {
    let field = Field::new(&[]);
    field.typed("Bella  Goth");
    field.key(LEFT, CONTROL);
    assert_eq!(field.text(), "Bella  |Goth");
    field.key(LEFT, CONTROL | SHIFT);
    assert_eq!(field.text(), "|Bella  ^Goth");
    field.key(RIGHT, 0);
    assert_eq!(field.text(), "B|ella  Goth");
    field.key(RIGHT, CONTROL);
    assert_eq!(field.text(), "Bella  |Goth");
    field.key(END, 0);
    field.key(RIGHT, 0);
    assert_eq!(field.text(), "Bella  Goth|");
    // One line has nothing above it, and a page is out of reach.
    assert!(field.key(38, 0).is_empty());
    assert_eq!(field.key(34, 0), [TEXT_ERROR]);
}

#[test]
fn enter_and_tab_tell_the_script_and_escape_empties_the_field_silently() {
    let field = Field::new(&[]);
    field.typed("Goth");
    assert_eq!(field.key(13, 0), [TEXT_ACCEPT]);
    assert_eq!(
        *field.sent.borrow(),
        [(TEXT_ACCEPT, [7, 0, 4], "Goth".to_owned())]
    );
    assert_eq!(field.key(9, 0), [TEXT_TAB]);
    assert_eq!(field.key(27, 0), [TEXT_VALIDATE]);
    assert_eq!(field.text(), "|");
    let lines = Field::new(&[(STATE, INITIAL_STATE | ACCEPTS_RETURN)]);
    assert!(lines.key(13, 0).is_empty());
}

#[test]
fn changes_are_taken_back_and_made_again_up_to_the_limit() {
    const Z: i32 = 90;
    const Y: i32 = 89;
    let field = Field::new(&[(UNDO_LIMIT, 2)]);
    field.typed("abc");
    assert_eq!(field.key(Z, CONTROL), [TEXT_CHANGE, VALUE_CHANGE]);
    field.key(Z, CONTROL);
    assert_eq!(field.text(), "a|");
    assert_eq!(field.key(Z, CONTROL), [TEXT_ERROR]);
    assert_eq!(field.sent.borrow()[0].1, [7, UNDO_LIMIT_REACHED, 0]);
    assert_eq!(field.key(Y, CONTROL), [TEXT_CHANGE, VALUE_CHANGE]);
    assert_eq!(field.text(), "ab|");
    // A new change forgets what was taken back.
    field.typed("x");
    assert_eq!(field.key(Y, CONTROL), [TEXT_ERROR]);
    assert_eq!(field.text(), "abx|");
}

#[test]
fn the_clipboard_gives_one_line_and_the_insert_key_overwrites() {
    let field = Field::new(&[]);
    field.typed("ad");
    field.key(LEFT, 0);
    assert_eq!(field.paste("bc\r\nlost"), CHANGED);
    assert_eq!(field.text(), "abc|d");
    field.key(HOME, 0);
    field.key(45, 0);
    field.typed("xy");
    assert_eq!(field.text(), "xy|cd");
    field.key(45, 0);
    field.typed("z");
    assert_eq!(field.text(), "xyz|cd");
}

#[test]
fn overwriting_takes_the_whole_next_character() {
    for (text, marked) in [("\u{1f600}", 1), ("e\u{301}", 2)] {
        let field = Field::new(&[]);
        field.typed(text);
        field.key(HOME, 0);
        field.key(45, 0);
        lock(&field.windows).input.focus_fixture(field.handle);
        let edit = drawn(&lock(&field.windows), field.handle, Instant::now()).unwrap();
        assert_eq!(edit.selection, [0, marked], "{text:?}");
        field.typed("x");
        assert_eq!(field.text(), "x|", "{text:?}");
        field.typed("y");
        assert_eq!(field.text(), "xy|", "{text:?}");
    }
}

#[test]
fn control_does_not_widen_a_deletion_or_select_everything() {
    let field = Field::new(&[]);
    field.typed("Bella Goth");
    field.key(65, CONTROL);
    assert_eq!(field.text(), "Bella Goth|");
    field.key(8, CONTROL);
    assert_eq!(field.text(), "Bella Got|");
    field.key(HOME, 0);
    field.key(46, CONTROL);
    assert_eq!(field.text(), "|ella Got");
}

#[test]
fn the_caret_blinks_with_the_keyboard_and_counts_characters() {
    let field = Field::new(&[]);
    field.typed("\u{1f600}b");
    let start = Instant::now();
    let shown = |after: f32| {
        let now = start + Duration::from_secs_f32(after);
        drawn(&lock(&field.windows), field.handle, now).unwrap()
    };
    assert_eq!(shown(0.).caret, u32::MAX);
    {
        let mut registry = lock(&field.windows);
        registry.input.focus_fixture(field.handle);
        registry.input.caret_since = Some(start);
    }
    assert_eq!([0., 0.3, 0.6].map(|at| shown(at).caret), [2, u32::MAX, 2]);
    field.key(LEFT, SHIFT);
    let edit = shown(0.3);
    assert_eq!((edit.selection, edit.caret), ([1, 2], u32::MAX));
    assert_eq!(edit.selection_color, 0xffc0_c0ff);
}
