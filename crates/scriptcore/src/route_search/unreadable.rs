//! Diagnostics: the object whose unreadable shape made a search refuse.
//!
//! [`Unsupported`] carries no cause, and a search passes it through many
//! layers. The place where a shape turns out unreadable leaves its owner
//! here, and the entry point that reports the refusal names it.

use std::cell::Cell;

use crate::route_plan::Unsupported;

thread_local! {
    static OWNER: Cell<Option<u64>> = const { Cell::new(None) };
}

/// The refusal of a query that met the unreadable shape of `owner`.
pub(crate) fn refuse(owner: u64) -> Unsupported {
    OWNER.set(Some(owner));
    Unsupported
}

pub(crate) fn clear() {
    OWNER.set(None);
}

/// The trace field with the last such owner since [`clear`], if any.
pub(crate) fn suffix() -> String {
    OWNER.get().map_or_else(String::new, |owner| {
        format!(" unreadable_shape={owner:016X}")
    })
}
