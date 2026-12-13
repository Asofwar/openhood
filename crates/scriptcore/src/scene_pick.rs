//! The visible world view returns one completed sample for the pointer that armed it.

use crate::ui_frame::LivePointerV1;

/// Values of ScenePickObjectType produced by the saved-lot renderer.
pub mod kind {
    pub const NONE: u32 = 0;
    pub const OTHER: u32 = 1;
    pub const OBJECT: u32 = 2;
    pub const WALL: u32 = 3;
    pub const FLOOR: u32 = 5;
    pub const TERRAIN: u32 = 6;
    pub const STREET: u32 = 7;
    pub const SIDEWALK: u32 = 8;
    pub const SIM: u32 = 9;
    pub const SEA: u32 = 11;
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct ScenePickV1 {
    pub pointer: LivePointerV1,
    pub kind: u32,
    pub object: u64,
    pub world: [f32; 3],
    pub cas_id: i32,
}

/// A miss at a real scene coordinate is distinct from an inactive pointer.
impl ScenePickV1 {
    pub fn miss(pointer: LivePointerV1) -> Self {
        Self {
            pointer,
            kind: kind::NONE,
            object: 0,
            world: [0.; 3],
            cas_id: -1,
        }
    }
}

/// Returns one on publication, zero for a stale pointer or window, and
/// minus one for a rejected sample. ScriptCore copies the sample immediately.
pub type SetScenePickV1 = unsafe extern "C" fn(*const ScenePickV1) -> i32;

pub const SET_SCENE_PICK_SYMBOL_V1: &[u8] = b"oh_set_scene_pick_v1\0";
