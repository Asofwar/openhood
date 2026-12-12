//! The user tool manager and the tool switches of `ScriptCore.UserToolUtils`.
//!
//! See `docs/scriptcore/UserToolUtils.md`.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

const GENERIC: &str = "UserToolUtils_UserToolGenericImpl";

/// `[0x11ED780]`, the user tool manager `0xCF1800` builds and keeps.
static MANAGER: AtomicBool = AtomicBool::new(false);
/// `[0x1182C20]`, the view mode the lot renderer reads; 400 in the image.
static VIEW_MODE: AtomicU32 = AtomicU32::new(400);

/// `UserToolUtils_InitUserToolManagerImpl` (`0xCE6F30`): a new manager
/// replaces the previous one; its tunables and multipliers start at their
/// defaults and it listens for five tool messages (`0xCEF5C0`).
pub(crate) fn init_manager() {
    MANAGER.store(true, Ordering::Release);
}

/// `UserToolUtils_UserToolGenericImpl` (`0xCEBCE0`) for the tool switches:
/// operations 300–302 set the world's tool (`0xC62C80`), 400 and 401 post
/// the view mode message `0x69DB35E` (`0xC62CF0`). Nothing happens without a
/// manager.
pub(crate) fn generic(operation: u32) {
    if !MANAGER.load(Ordering::Acquire) {
        return;
    }
    match tool_switch(operation) {
        Some(Switch::Tool(tool)) => crate::saved_native_reader::set_world_tool(tool),
        // Only the lot renderer reads the mode (`0xAA2B30`); a headless world has none.
        Some(Switch::View(mode)) => {
            if crate::saved_native_reader::world_mounted() {
                VIEW_MODE.store(mode, Ordering::Release);
            }
        }
        None => crate::saved_native_reader::record_unimplemented(GENERIC),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Switch {
    Tool(u32),
    View(u32),
}

/// The jump table at `0xCEBFF8` sends 300–302 to the tool setter and
/// 400–401 to the view message; every other operation has its own branch.
fn tool_switch(operation: u32) -> Option<Switch> {
    match operation {
        300..=302 => Some(Switch::Tool(operation)),
        400 | 401 => Some(Switch::View(operation)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_tool_and_view_switches_are_modelled() {
        assert_eq!(tool_switch(300), Some(Switch::Tool(300)));
        assert_eq!(tool_switch(302), Some(Switch::Tool(302)));
        assert_eq!(tool_switch(303), None);
        assert_eq!(tool_switch(401), Some(Switch::View(401)));
        assert_eq!(tool_switch(402), None);
        assert_eq!(tool_switch(100), None);
    }
}
