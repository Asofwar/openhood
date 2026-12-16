//! The tool owns the held reference and the preview. Hiding a preview never
//! alters the object's own visibility or its routing footprint.
use super::super::READERS;

#[derive(Default)]
pub(in crate::saved_native_reader) struct Hand {
    owner: u64,
    drop_on_mouse_up: bool,
    hidden: bool,
}

impl Hand {
    fn attach(&mut self, guid: u64, drop_on_mouse_up: bool) {
        self.owner = guid;
        self.drop_on_mouse_up = guid != 0 && drop_on_mouse_up;
    }

    fn detach(&mut self) -> u64 {
        let held = self.owner;
        self.attach(0, false);
        held
    }

    pub(in crate::saved_native_reader) fn hides(&self, guid: u64) -> bool {
        self.hidden && guid != 0 && guid == self.owner
    }

    pub(in crate::saved_native_reader) fn forget(&mut self, guid: u64) {
        if self.owner == guid {
            self.detach();
        }
    }

    fn replace(&mut self, old: u64, new: u64) {
        if old != 0 && old == self.owner {
            self.attach(new, self.drop_on_mouse_up);
        }
    }
}

fn current<T: Default>(read: impl FnOnce(&Hand) -> T) -> T {
    if !crate::user_tools::has_hand() {
        return T::default();
    }
    READERS
        .lock()
        .ok()
        .and_then(|r| r.active.as_ref().map(|world| read(&world.hand)))
        .unwrap_or_default()
}

// The boolean reports delivery to the message dispatcher. An inactive
// hand has no receiver and must not retain an attachment for a future tool.
fn send(apply: impl FnOnce(&mut Hand)) -> bool {
    let active = crate::user_tools::has_hand();
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    if let Some(reader) = readers.active.as_mut().filter(|_| active) {
        apply(&mut reader.hand);
    }
    true
}

pub(crate) fn hand_attach(guid: u64, drop_on_mouse_up: bool) -> bool {
    send(|hand| hand.attach(guid, drop_on_mouse_up))
}

pub(crate) fn hand_detach() -> u64 {
    let mut owner = 0;
    send(|hand| owner = hand.detach());
    owner
}

pub(crate) fn hand_object() -> u64 {
    current(|hand| hand.owner)
}

pub(crate) fn hand_visible() -> bool {
    current(|hand| !hand.hidden)
}

pub(crate) fn drop_on_mouse_up() -> bool {
    current(|hand| hand.drop_on_mouse_up)
}

pub(crate) fn show(visible: bool) -> bool {
    send(|hand| hand.hidden = !visible)
}

/// Tool shutdown has already cleared the active slot.
pub(crate) fn release() -> u64 {
    READERS
        .lock()
        .ok()
        .and_then(|mut readers| Some(std::mem::take(&mut readers.active.as_mut()?.hand).owner))
        .unwrap_or_default()
}

pub(crate) fn replace(old: u64, new: u64) {
    send(|hand| hand.replace(old, new));
    crate::user_tools::replace_undoable(old, new);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_visibility_is_independent_of_attachment_and_undo_changes_its_owner() {
        let mut hand = Hand::default();
        hand.attach(8, true);
        hand.hidden = true;
        hand.replace(10, 11);
        assert!(hand.hides(8));
        hand.replace(8, 9);
        assert!(!hand.hides(8));
        assert!(hand.hides(9));
        assert!(hand.drop_on_mouse_up);
        assert_eq!(hand.detach(), 9);
        assert_eq!(hand.detach(), 0);
        assert!(!hand.drop_on_mouse_up);
        hand.attach(17, false);
        assert!(hand.hides(17));
        hand.forget(17);
        hand.replace(0, 22);
        assert_eq!(hand.owner, 0);
    }
}
