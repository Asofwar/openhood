//! The 64-byte route point that starts and destination candidates share.

/// A start or destination candidate as the planner stores it (64-byte stride,
/// `0x34` bytes used).
///
/// The same record carries the route start (`0x74BE50`), the candidates a
/// destination generates (`0x75B610`, `0x75AFA0`) and the rejected ones.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct RoutePoint {
    /// `+0x00`: world position; `w` is carried along unchanged.
    pub(crate) position: [f32; 4],
    /// `+0x10`: facing, zero when the destination has no preference.
    pub(crate) facing: [f32; 4],
    /// `+0x20`: candidate weight (destination weight times score).
    pub(crate) weight: f32,
    /// `+0x24`: lot level, `0` outside lots and on the terrain.
    pub(crate) level: i32,
    /// `+0x28`: slot name hash; the chosen start's value becomes the
    /// result's start slot hash, the chosen goal's its destination slot hash.
    pub(crate) slot_hash: u32,
    /// `+0x2C`: becomes the result's destination tag.
    pub(crate) tag: u32,
    /// `+0x30`: rejection reason; `1` on the first rejected goal turns an
    /// empty goal set into `FailedBecauseDestinationPortalLocked`.
    pub(crate) reason: u32,
    // `+0x34..+0x40` is padding of the 64-byte stride; nothing copies it.
}

impl RoutePoint {
    pub(crate) fn at(position: [f32; 3], level: i32) -> Self {
        Self {
            position: [position[0], position[1], position[2], 0.0],
            level,
            ..Self::default()
        }
    }

    pub(crate) fn xyz(&self) -> [f32; 3] {
        [self.position[0], self.position[1], self.position[2]]
    }
}
