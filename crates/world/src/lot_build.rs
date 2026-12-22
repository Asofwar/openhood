//! Runtime openings overlay the authored lot geometry. A clear operation
//! applies to the owner's original mask even when the object has since moved.

use oh_dbpf::Tgi;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Opening {
    pub owner: u64,
    pub texture: u64,
    pub texture_type: u32,
    pub texture_group: u32,
    pub kind: u32,
    /// Signed building level.
    pub level: i32,
    /// Wall segment start or floor rectangle centre.
    pub a: [f32; 2],
    /// Wall segment end or floor rectangle size.
    pub b: [f32; 2],
    /// Clockwise heading of a floor rectangle in the local lot frame.
    pub yaw: f32,
}

impl Opening {
    pub const CLEAR_WALL: u32 = 1;
    pub const WALL: u32 = 2;
    pub const CLEAR_FLOOR: u32 = 3;
    pub const FLOOR: u32 = 4;
    /// A wall opening of a window.
    pub const WINDOW: u32 = 5;

    pub fn cuts_wall(&self) -> bool {
        matches!(self.kind, Self::WALL | Self::WINDOW)
    }

    pub fn with_mask(mut self, key: Tgi) -> Self {
        self.texture_type = key.type_id;
        self.texture_group = key.group;
        self.texture = key.instance;
        self
    }

    pub fn mask(&self) -> Option<Tgi> {
        (self.texture_type != 0).then_some(Tgi {
            type_id: self.texture_type,
            group: self.texture_group,
            instance: self.texture,
        })
    }
}

#[derive(Default, Debug)]
pub struct Snapshot {
    pub revision: u64,
    pub cleared: bool,
    pub openings: Vec<Opening>,
}
