//! Answers of the managed bridge for script functions that native code calls.

/// The callback ran and its script threw. The bridge has already counted the
/// error as a script failure and written it to the log. As in the original,
/// the caller goes on as after any other return.
pub(crate) const SCRIPT_FAULT: i32 = -2;

/// Whether the callback ran, for a bridge that answers 1 after a normal
/// return. Otherwise the callback was never reached, which is an unsupported
/// call.
pub(crate) fn ran(status: i32) -> bool {
    matches!(status, 1 | SCRIPT_FAULT)
}
