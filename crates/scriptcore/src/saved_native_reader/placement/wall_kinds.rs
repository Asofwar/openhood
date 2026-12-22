//! Whether the wall on an edge holds an object, or takes the edge from an
//! object that needs it free. See docs/scriptcore/WorldPlacement.md.

use oh_dbpf::Tgi;
use oh_formats::{
    catalog_wall::{self, CatalogWall},
    objd::build,
};

/// The object goes into fences only, as a gate.
const INTO_FENCE: u32 = 0x1000;
/// Wall flags: objects may use it, and it takes its edge.
const HOLDS: u32 = 2;
const STANDS: u32 = 0x100;
/// Wall product of a gable, which ends at the roof.
const ATTIC: u32 = 2;

/// The product on one edge of the wall graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::saved_native_reader) enum Standing {
    Wall {
        kind: u32,
        /// It counts as a fence.
        fence: bool,
        flags: u32,
        /// Its sides are the water of a pool or a fountain.
        basin: bool,
    },
    Fence {
        /// It has a low wall of its own.
        half_wall: bool,
    },
}

/// The answer for one edge that needs a wall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::saved_native_reader) enum Fit {
    Holds,
    Fails,
    /// It holds the object if the gable is a whole storey high here.
    IfWholeStorey,
    /// The rule asks for facts that are not read. The text names them.
    Unknown(&'static str),
}

impl Standing {
    /// `data` is the product's own record. `None` when it is neither a wall
    /// nor a fence, or cannot be read.
    pub(in crate::saved_native_reader) fn read(key: Tgi, data: &[u8]) -> Option<Self> {
        match key.type_id {
            build::FENCE => {
                let (models, _) = build::fence_models(data).ok()?;
                Some(Self::Fence {
                    half_wall: models.half_wall,
                })
            }
            catalog_wall::TYPE => {
                let wall = catalog_wall::parse(data).ok()?;
                Some(Self::wall(key.instance, &wall))
            }
            _ => None,
        }
    }

    fn wall(instance: u64, wall: &CatalogWall) -> Self {
        Self::Wall {
            kind: wall.kind,
            fence: wall.field_8c == 1,
            flags: wall.flags,
            basin: matches!(instance, catalog_wall::POOL | catalog_wall::FOUNTAIN),
        }
    }

    /// It takes the edge from an object that needs it free.
    pub(in crate::saved_native_reader) fn stands(self) -> bool {
        match self {
            Self::Wall { flags, .. } => flags & STANDS != 0,
            Self::Fence { .. } => true,
        }
    }

    /// Whether an object with this wall word can use it.
    pub(in crate::saved_native_reader) fn fits(self, wall_placement: u32) -> Fit {
        let gate = wall_placement & INTO_FENCE != 0;
        match self {
            Self::Fence { half_wall } if gate && !half_wall => Fit::Holds,
            Self::Fence { .. } => Fit::Fails,
            Self::Wall {
                kind,
                fence,
                flags,
                basin,
            } => {
                if gate != fence || !self.stands() || flags & HOLDS == 0 {
                    Fit::Fails
                } else if basin {
                    Fit::Unknown("wall_of_basin")
                } else if kind == ATTIC {
                    Fit::IfWholeStorey
                } else {
                    Fit::Holds
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PICTURE: u32 = 2;
    const GATE: u32 = 0x1002;

    fn wall(kind: u32, flags: u32) -> Standing {
        Standing::Wall {
            kind,
            fence: false,
            flags,
            basin: false,
        }
    }

    #[test]
    fn a_plain_wall_holds_a_picture_but_no_gate() {
        assert_eq!(wall(1, 0x102).fits(PICTURE), Fit::Holds);
        assert_eq!(wall(1, 0x102).fits(GATE), Fit::Fails);
    }

    #[test]
    fn only_a_fence_without_a_low_wall_takes_a_gate() {
        for half_wall in [false, true] {
            let fence = Standing::Fence { half_wall };
            let gate = if half_wall { Fit::Fails } else { Fit::Holds };
            assert_eq!(fence.fits(GATE), gate);
            assert_eq!(fence.fits(PICTURE), Fit::Fails);
            assert!(fence.stands());
        }
    }

    #[test]
    fn a_wall_without_the_flags_holds_nothing() {
        // The side of a foundation takes its edge all the same.
        assert_eq!(wall(6, 0x100).fits(PICTURE), Fit::Fails);
        assert!(wall(6, 0x100).stands());
        // The rim of a platform does not.
        assert_eq!(wall(9, 2).fits(PICTURE), Fit::Fails);
        assert!(!wall(9, 2).stands());
    }

    #[test]
    fn gables_and_pools_ask_for_more() {
        assert_eq!(wall(ATTIC, 0x102).fits(PICTURE), Fit::IfWholeStorey);
        let pool = Standing::Wall {
            kind: 7,
            fence: false,
            flags: 0x102,
            basin: true,
        };
        assert_eq!(pool.fits(PICTURE), Fit::Unknown("wall_of_basin"));
    }
}
