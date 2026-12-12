//! The routing point classification of a lot: `0x6320D0` (the level space
//! `LotRouting+0x74[level − +0x40]`), `0x664B10` (the cell of the level
//! mask tree under the point, through `0x663900` and the cell cache
//! `0x6645D0`/`0x61C2C0`) and `0x66B600`/`0x66B090` (the class of the point
//! from the geometry shapes of the cell, by shape type through
//! `0x667DB0`/`0x6681E0`/`0x668C40` and the shape vtables).
//!
//! Not ported yet: every query answers [`Unsupported`]. The callers
//! (`0x633750`, `0x6338A0`, `0x6339F0`) go through [`point_class`] so the
//! port lands in one place. The Russian specification is the
//! "Классификация точки" section of `docs/scriptcore/RouteSearch.md`.

use super::world_portals::LotPortals;
use crate::route_plan::Unsupported;

/// `0x6320D0` then `0x66B600` with the query object of `0x633750`: the
/// class byte (`+0x20` of the query) of a lot-local point on `level`;
/// `None` when the lot has no level space or cell there.
pub(crate) fn point_class(
    _lot: &LotPortals,
    _x: f32,
    _z: f32,
    _level: i32,
) -> Result<Option<i8>, Unsupported> {
    Err(Unsupported)
}

/// `0x633750`: the point is open when its class, compared unsigned, is
/// below 2 or equals 13; without a level space or cell it is closed.
pub(crate) fn point_open(
    lot: &LotPortals,
    x: f32,
    z: f32,
    level: i32,
) -> Result<bool, Unsupported> {
    Ok(point_class(lot, x, z, level)?.is_some_and(|class| matches!(class, 0 | 1 | 13)))
}
