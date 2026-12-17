//! Diagnostic controls live with the routing manager. The masks are
//! commands on write and selectors on read, with distinct priorities.

use super::super::READERS;

#[derive(Default)]
pub(super) struct Options {
    toggles: u32,
    value: u32,
    selected: Option<u32>,
}

impl Options {
    const FLAGS: u32 = 0x21f;
    fn set(&mut self, mask: u32, value: u32) {
        let flags = mask & Self::FLAGS;
        if value == 0 {
            self.toggles &= !flags;
        } else {
            self.toggles |= flags;
        }
        if mask & 0x20 != 0 {
            self.value = value;
        }
        if mask & 0x40 != 0 {
            self.selected = Some(value);
        }
        if mask & 0x80 != 0 {
            self.selected = None;
        }
        // 0x400 and 0x800 address the disabled debug line renderer in 1.67.2.
    }

    fn get(&self, mask: u32) -> u32 {
        if mask & 0x200 != 0 {
            return u32::from(self.toggles & 0x200 != 0);
        }
        if mask & 0x100 != 0 {
            return self.selected.unwrap_or(0);
        }
        if mask & 0x20 != 0 {
            return self.value;
        }
        let requested = mask & 0x1f;
        if requested == 0 {
            return 0;
        }
        let last = 1_u32 << (31 - requested.leading_zeros());
        u32::from(self.toggles & last != 0)
    }
}

pub(crate) fn set(mask: u32, value: u32) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.routes.display.set(mask, value);
        }
    }
}

pub(crate) fn get(mask: u32) -> u32 {
    READERS
        .lock()
        .ok()
        .and_then(|readers| {
            readers
                .active
                .as_ref()
                .map(|reader| reader.routes.display.get(mask))
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::Options;

    #[test]
    fn the_last_readable_selector_wins_and_clear_follows_select() {
        let mut value = Options::default();
        value.set(0x5f, 17);
        value.set(0x20, u32::MAX);
        value.set(0x08, 0);
        assert_eq!(value.get(0x07), 1);
        assert_eq!(value.get(0x0f), 0);
        assert_eq!(value.get(0x1f), 1);
        assert_eq!(value.get(0xff), u32::MAX);
        assert_eq!(value.get(0xc0), 0);
        assert_eq!(value.get(0x1ff), 17);
        assert_eq!(value.get(0x3ff), 0);
        value.set(0x2c0, 23);
        assert_eq!(value.get(0x100), 0);
        assert_eq!(value.get(0x200), 1);
        assert_eq!(value.get(0xffff_fc00), 0);
    }
}
