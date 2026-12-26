//! What the placement test takes from the catalog about the kind of an
//! object, and which pairs of kinds never meet. See
//! docs/scriptcore/WorldPlacement.md.

use crate::special_lot_placement::CatalogPlacement;
use oh_formats::objd;

const GARAGE_DOOR: u32 = 0x10_0000;
const UNDER_CEILING: u32 = 0x400;
/// The object is on a wall or on the floor, as its Location says.
const WITH_MODE: u32 = 0x100_0000;
const WHOLE_TILES: u32 = 0x200;
/// It keeps its model on a diagonal.
const KEEPS_MODEL: u32 = 0x100;
/// Doors, arches and garage doors.
const PASSAGES: u32 = 0x4000_010a;
const WINDOW: u32 = 0x4;
const GATE: u32 = 0x8;
const COLUMN: u32 = 0x10;
const HEARTH: u32 = 0x40;
const CHIMNEY: u32 = 0x80;
/// Ground cover, shrubs and trees.
const PLANTS: u32 = 0xe00;
const FINISH: u32 = 0x1_0000;
const ON_WALL: u32 = 0x4000;
const HANGS: u32 = 0x403f;
const MOUNTED: u32 = 0xc000;

/// The catalog words that say what kind of object it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Product {
    pub(super) object: u32,
    pub(super) secondary: u32,
    pub(super) wall: u32,
    pub(super) categories: u32,
    pub(super) subcategories: u64,
    /// It cuts openings out of walls.
    pub(super) cuts: bool,
    /// Another product stands for it on a diagonal wall.
    pub(super) twin: bool,
    /// Storeys that it takes.
    pub(super) levels: u32,
}

impl Product {
    pub(super) fn of(object: &objd::Object) -> Self {
        Self {
            subcategories: object.first_subcategories,
            cuts: !object.wall_cutouts.is_empty(),
            twin: object.diagonal_product.is_some(),
            levels: object.levels,
            ..Self::words(&object.routing())
        }
    }

    /// The words that every query keeps; the rest stays empty.
    pub(super) fn words(object: &objd::Routing) -> Self {
        let categories = CatalogPlacement {
            object_flags: object.object_flags,
            build_categories: object.build_categories,
            ..Default::default()
        }
        .categories();
        Self {
            object: object.object_flags,
            secondary: object.secondary_flags,
            wall: object.wall_placement,
            categories,
            ..Self::default()
        }
    }

    /// Doors, arches and garage doors.
    pub(super) fn passage(&self) -> bool {
        self.object & GARAGE_DOOR != 0 || self.categories & PASSAGES != 0
    }

    pub(super) fn window(&self) -> bool {
        self.categories & WINDOW != 0
    }

    pub(super) fn opening(&self) -> bool {
        self.passage() || self.window()
    }

    pub(super) fn gate(&self) -> bool {
        self.categories & GATE != 0
    }

    pub(super) fn chimney(&self) -> bool {
        self.categories & CHIMNEY != 0
    }

    pub(super) fn hearth(&self) -> bool {
        self.categories & HEARTH != 0
    }

    pub(super) fn finish(&self) -> bool {
        self.categories & FINISH != 0
    }

    /// Whether it goes on a wall.
    pub(super) fn hangs(&self) -> bool {
        self.wall & HANGS != 0
    }

    pub(super) fn on_wall(&self) -> bool {
        self.wall & ON_WALL != 0
    }

    /// Whether it can stand on the floor instead. The placement test always
    /// takes it so and asks for no wall.
    pub(super) fn either(&self) -> bool {
        self.on_wall() && self.object & WITH_MODE != 0
    }

    fn mounted(&self) -> bool {
        !self.passage() && !self.gate() && self.wall & MOUNTED == MOUNTED
    }

    pub(super) fn under_ceiling(&self) -> bool {
        self.object & UNDER_CEILING != 0
    }

    /// Whether it stands in the middle of a tile, not on the grid of half
    /// tiles.
    pub(super) fn whole_tiles(&self) -> bool {
        self.cuts || self.object & WHOLE_TILES != 0
    }

    /// Whether a diagonal wall takes another product in place of this one.
    pub(super) fn needs_twin(&self) -> bool {
        self.opening() && self.twin && self.object & KEEPS_MODEL == 0
    }

    /// Whether an area for the open takes a room that counts as outside.
    pub(super) fn outdoor(&self) -> bool {
        self.subcategories & 0x8000_0000 != 0 || self.categories & PLANTS != 0
    }

    /// Whether it stands on the floor of its level, so that a platform
    /// raises it. `hung` is an object at a height of its own on a wall.
    pub(super) fn stands(&self, hung: bool) -> bool {
        const LEVELLED: u32 = 0x400_0000 | UNDER_CEILING | 0x2000_0000;
        self.object & LEVELLED == 0 && self.categories & COLUMN == 0 && !hung && !self.opening()
    }
}

/// One object of a pair and how it is placed.
#[derive(Clone, Copy, Debug)]
pub(super) struct Placed {
    pub(super) product: Product,
    /// It stands on the floor although it can go on a wall.
    pub(super) off_wall: bool,
    /// Its turn in eighths. An object without a Location has none.
    pub(super) octant: Option<i32>,
}

impl Placed {
    fn mounted(&self) -> bool {
        self.product.mounted() && !self.off_wall
    }

    fn hangs(&self) -> bool {
        self.product.hangs() && !self.off_wall
    }
}

/// How two kinds meet before their boxes and areas are asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Meeting {
    /// Their areas do not count.
    Never,
    Counts {
        /// Objects on one level can be apart by their boxes.
        boxes: bool,
        /// Their heights alone are enough for that.
        heights: bool,
        /// They also meet when they need the same side of a wall.
        sides: bool,
    },
}

/// Whether the areas of the tested `subject` and of an `other` object count.
/// `stood` is the turn that the subject has now, in eighths.
pub(super) fn meeting(subject: &Placed, other: &Placed, stood: Option<i32>) -> Meeting {
    let (s, o) = (&subject.product, &other.product);
    let mounted = [subject.mounted(), other.mounted()];
    let both = mounted == [true; 2];
    let windows = s.window() && o.window();
    let opens = |p: &Product| p.opening() || p.gate();
    let beside = both && ((s.on_wall() && opens(o)) || (o.on_wall() && opens(s)));
    let turns = subject.octant.zip(other.octant);
    if beside || (both && windows) {
        if turns.is_some_and(|(own, other)| (own - other).rem_euclid(4) != 0) {
            return Meeting::Never;
        }
    } else if !(s.passage() || o.passage() || windows || s.finish() || o.finish()) {
        // One on a wall does not meet one on the floor.
        let on_wall = |p: &Product| p.on_wall() || p.hearth() || p.chimney();
        let partner = match mounted {
            [_, true] => Some(s),
            [true, false] => Some(o),
            [false, false] => None,
        };
        if let Some(partner) = partner {
            let turned = stood
                .zip(other.octant)
                .is_some_and(|(stood, other)| stood != other);
            if !on_wall(partner) || (partner.mounted() && turned) {
                return Meeting::Never;
            }
        }
    }
    let mixed = (s.passage() && o.window()) || (s.window() && o.passage());
    let boxes = !mixed && !(both && windows);
    Meeting::Counts {
        boxes,
        heights: boxes && (subject.hangs() || other.hangs()),
        sides: beside || (s.on_wall() && o.finish()) || (o.on_wall() && s.opening()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PICTURE: Product = Product {
        object: 0,
        secondary: 0,
        wall: 0xcc02,
        categories: 0x8000_0000,
        subcategories: 0,
        cuts: false,
        twin: false,
        levels: 1,
    };
    const CHAIR: Product = Product { wall: 0, ..PICTURE };
    const DOOR: Product = Product {
        wall: 2,
        categories: 2,
        cuts: true,
        ..PICTURE
    };
    const WINDOW: Product = Product {
        categories: 4,
        cuts: true,
        ..PICTURE
    };

    fn placed(product: Product, octant: i32) -> Placed {
        Placed {
            product,
            off_wall: false,
            octant: Some(octant),
        }
    }

    fn meet(subject: Placed, other: Placed) -> Meeting {
        meeting(&subject, &other, subject.octant)
    }

    #[test]
    fn a_picture_does_not_meet_furniture() {
        let (picture, chair) = (placed(PICTURE, 0), placed(CHAIR, 0));
        assert_eq!(meet(picture, chair), Meeting::Never);
        assert_eq!(meet(chair, picture), Meeting::Never);
        // A chimney breast is a wall for a picture.
        let breast = Product {
            categories: 0x40,
            ..CHAIR
        };
        let meets = Meeting::Counts {
            boxes: true,
            heights: true,
            sides: false,
        };
        assert_eq!(meet(picture, placed(breast, 0)), meets);
    }

    #[test]
    fn a_picture_taken_off_its_wall_meets_furniture() {
        let stood = Placed {
            off_wall: true,
            ..placed(PICTURE, 0)
        };
        let meets = Meeting::Counts {
            boxes: true,
            heights: false,
            sides: false,
        };
        assert_eq!(meet(stood, placed(CHAIR, 0)), meets);
    }

    #[test]
    fn pictures_meet_only_when_they_face_the_same_way() {
        let meets = Meeting::Counts {
            boxes: true,
            heights: true,
            sides: false,
        };
        assert_eq!(meet(placed(PICTURE, 2), placed(PICTURE, 2)), meets);
        for turn in [0, 4, 6] {
            let other = placed(PICTURE, turn);
            assert_eq!(meet(placed(PICTURE, 2), other), Meeting::Never, "{turn}");
        }
    }

    #[test]
    fn the_present_turn_of_a_picture_decides_and_not_the_tested_one() {
        let meets = Meeting::Counts {
            boxes: true,
            heights: true,
            sides: false,
        };
        let other = placed(PICTURE, 2);
        // It is tested in the turn of the other one but stands in another.
        for stood in [0, 4, 6] {
            let got = meeting(&placed(PICTURE, 2), &other, Some(stood));
            assert_eq!(got, Meeting::Never, "{stood}");
        }
        for tested in [0, 4, 6] {
            let got = meeting(&placed(PICTURE, tested), &other, Some(2));
            assert_eq!(got, meets, "{tested}");
        }
        // One that is on no lot yet has no present turn.
        assert_eq!(meeting(&placed(PICTURE, 0), &other, None), meets);
    }

    #[test]
    fn a_picture_and_a_window_meet_on_both_sides_of_one_wall() {
        let meets = Meeting::Counts {
            boxes: true,
            heights: true,
            sides: true,
        };
        for turn in [2, 6] {
            assert_eq!(meet(placed(PICTURE, 2), placed(WINDOW, turn)), meets);
        }
        assert_eq!(meet(placed(PICTURE, 2), placed(WINDOW, 0)), Meeting::Never);
    }

    #[test]
    fn a_door_and_a_window_meet_at_any_height() {
        let meets = |sides| Meeting::Counts {
            boxes: false,
            heights: false,
            sides,
        };
        assert_eq!(meet(placed(DOOR, 0), placed(WINDOW, 2)), meets(true));
        assert_eq!(meet(placed(WINDOW, 0), placed(DOOR, 2)), meets(false));
        assert_eq!(meet(placed(WINDOW, 0), placed(WINDOW, 4)), meets(true));
    }

    #[test]
    fn only_what_stands_on_the_floor_goes_up_with_a_platform() {
        assert!(CHAIR.stands(false) && !CHAIR.stands(true));
        assert!(!DOOR.stands(false) && !WINDOW.stands(false));
        let lamp = Product {
            object: 0x402,
            ..CHAIR
        };
        let column = Product {
            categories: 0x10,
            ..CHAIR
        };
        assert!(!lamp.stands(false) && !column.stands(false));
    }
}
