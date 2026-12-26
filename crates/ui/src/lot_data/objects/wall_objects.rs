//! Which walls stand behind the objects that go out of sight with lowered walls.
use std::collections::BTreeMap;

use glam::{Mat2, Vec2};
use oh_dbpf::Tgi;
use oh_world::lot::LotSpec;

use crate::lot_data::structures::GableWall;

const GRID_EPSILON: f32 = 0.001;

/// Start and end of a line on the floor plan, in the object's own axes.
pub(in crate::lot_data) type Line = [[f32; 2]; 2];

/// What an object is to the opening it fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::lot_data) enum Fills {
    Door,
    Window,
}

/// How a product that hides with walls touches them.
#[derive(Clone, Debug, Default)]
pub(in crate::lot_data) struct Contact {
    pub lines: Vec<Line>,
    pub fills: Option<Fills>,
}

/// The walls a placement hides with.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::lot_data) struct Behind {
    /// Walls it stands on. Nothing hides it when there are none.
    pub walls: Vec<u32>,
    /// Build mode leaves doors and windows in place.
    pub fills: Option<Fills>,
    /// It is a part of a low wall, which goes only with all walls of its level.
    pub low_wall: bool,
}

#[derive(Clone)]
struct Wall {
    id: u32,
    level: u32,
    ends: [[u32; 2]; 2],
}

/// Where an object stands on the lot.
#[derive(Clone, Copy, Debug)]
pub(in crate::lot_data) struct Stand {
    pub level: u32,
    pub origin: Vec2,
    pub yaw: f32,
    pub scale: f32,
}

/// The walls behind each hanging object, found again for one that moves or appears.
#[derive(Clone, Default)]
pub(in crate::lot_data) struct WallObjects {
    cell: f32,
    walls: Vec<Wall>,
    /// How a product touches its walls, `None` when it stays with walls down.
    contacts: BTreeMap<Tgi, Option<Contact>>,
    /// Walls by placement where the save has it.
    saved: BTreeMap<u32, Behind>,
    /// Walls of created placements and of saved ones away from their saved place.
    placed: BTreeMap<u32, Behind>,
}

impl WallObjects {
    pub fn new(lot: &LotSpec, gables: &[GableWall]) -> Self {
        let walls = lot.walls.iter().map(|w| (w.id, w.level, [w.from, w.to]));
        let gables = gables.iter().map(|w| (w.id, w.level, [w.from, w.to]));
        Self {
            cell: lot.cell_size,
            walls: walls
                .chain(gables)
                .map(|(id, level, ends)| Wall { id, level, ends })
                .collect(),
            ..Self::default()
        }
    }

    /// Takes over the contacts that the walls of the lot learned before a rebuild.
    pub fn remember(&mut self, old: &mut Self) {
        for (product, contact) in std::mem::take(&mut old.contacts) {
            self.contacts.entry(product).or_insert(contact);
        }
    }

    /// Reads the contact of a product the first time it is seen.
    pub fn learn(&mut self, product: Tgi, read: impl FnOnce() -> Option<Contact>) {
        self.contacts.entry(product).or_insert_with(read);
    }

    /// Binds a placement at its saved place to these walls.
    pub fn insert_saved(&mut self, id: u32, behind: Behind) {
        self.saved.insert(id, behind);
    }

    /// The walls behind `product` when it stands at `stand`, if it hides with walls.
    pub fn behind(&self, product: Tgi, stand: Stand) -> Option<Behind> {
        let contact = self.contacts.get(&product)?.as_ref()?;
        let lines: Vec<_> = (contact.lines)
            .iter()
            .filter_map(|line| place_line(stand, *line))
            .collect();
        let walls = self.walls.iter().filter(|wall| {
            wall.level == stand.level
                && (lines.iter()).any(|&(a, b)| stands_on(wall.ends, self.cell, a, b))
        });
        Some(Behind {
            walls: walls.map(|wall| wall.id).collect(),
            fills: contact.fills,
            low_wall: false,
        })
    }

    /// Looks up the walls of a placement at its new place.
    pub fn place(&mut self, id: u32, product: Tgi, stand: Stand) {
        if let Some(behind) = self.behind(product, stand) {
            self.placed.insert(id, behind);
        }
    }

    /// Forgets a created placement, or returns a saved one to its saved walls.
    pub fn unplace(&mut self, id: u32) {
        self.placed.remove(&id);
    }

    pub fn get(&self, id: u32) -> Option<&Behind> {
        self.placed.get(&id).or_else(|| self.saved.get(&id))
    }

    /// Drops the building's walls together with everything bound to them.
    pub fn clear(&mut self) {
        self.walls.clear();
        self.saved.clear();
        self.placed.clear();
    }
}

/// Maps an object's line to the lot, unless it has no length there.
pub(in crate::lot_data) fn place_line(stand: Stand, [a, b]: Line) -> Option<(Vec2, Vec2)> {
    let rotation = Mat2::from_angle(-stand.yaw);
    let [a, b] = [a, b].map(|point| {
        (stand.origin + rotation * Vec2::from_array(point) * stand.scale).map(|value| {
            let snapped = value.round();
            if (value - snapped).abs() <= GRID_EPSILON {
                snapped
            } else {
                value
            }
        })
    });
    (a.is_finite() && b.is_finite() && a.distance_squared(b) > GRID_EPSILON.powi(2))
        .then_some((a, b))
}

/// Whether an object's line lies along a wall. Saved placements are off by up to a
/// few millimeters, so a neighbor that it only touches does not count.
fn stands_on([from, to]: [[u32; 2]; 2], cell: f32, a: Vec2, b: Vec2) -> bool {
    const SLACK: f32 = 0.02;
    let [from, to] = [from, to].map(|p| Vec2::from_array(p.map(|c| c as f32 * cell)));
    let (axis, length) = ((to - from).normalize(), from.distance(to));
    let offsets = [a - from, b - from];
    let [a, b] = offsets.map(|offset| offset.dot(axis));
    offsets
        .iter()
        .all(|offset| offset.perp_dot(axis).abs() < SLACK)
        && a.max(b).min(length) - a.min(b).max(0.) > SLACK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_painting_on_a_diagonal_wall_hides_with_that_wall_only() -> anyhow::Result<()> {
        let mut lot = crate::lot_data::demo::courtyard();
        let mut wall = lot.walls[0].clone();
        wall.room = None;
        // Both diagonals of the cell (4, 4), its sides, and the next diagonals in line.
        let edges = [
            [[4, 4], [5, 5]],
            [[4, 5], [5, 4]],
            [[4, 4], [5, 4]],
            [[4, 4], [4, 5]],
            [[5, 5], [6, 6]],
            [[3, 6], [4, 5]],
        ];
        lot.walls = (0..)
            .zip(edges)
            .map(|(id, [from, to])| oh_world::lot::WallSpec {
                id,
                from,
                to,
                ..wall.clone()
            })
            .collect();
        let mut walls = WallObjects::new(&lot, &[]);
        let painting = lot.objects[0].model.0;
        let contact = Contact {
            lines: vec![[[-0.5, -0.5], [0.5, -0.5]]],
            fills: None,
        };
        walls.learn(painting, || Some(contact));
        // Half a cell in front of the middle of the wall, on either side of it.
        for (eighth, expected) in [(1, 1), (3, 0), (5, 1), (7, 0)] {
            let yaw = std::f32::consts::FRAC_PI_4 * eighth as f32;
            let stand = Stand {
                level: wall.level,
                origin: Vec2::splat(4.5) + Vec2::new(yaw.sin(), yaw.cos()) * 0.5,
                yaw,
                scale: 1.,
            };
            let behind = walls.behind(painting, stand).unwrap();
            assert_eq!(behind.walls, [expected], "turned by {eighth}/8");
        }
        Ok(())
    }

    #[test]
    fn a_wall_object_hides_with_the_walls_behind_it_only() {
        let on = |ends, a: [f32; 2], b: [f32; 2]| stands_on(ends, 1., a.into(), b.into());
        // Saved a millimeter off the wall and along it.
        let (a, b) = ([2.001, 4.003], [3.001, 4.002]);
        assert!(on([[2, 4], [3, 4]], a, b));
        assert!(on([[3, 4], [2, 4]], a, b));
        // The next wall in line, a wall across and one a cell away.
        assert!(!on([[3, 4], [4, 4]], a, b));
        assert!(!on([[3, 4], [3, 5]], a, b));
        assert!(!on([[2, 5], [3, 5]], a, b));
        // A wide window lies on two walls, a painting on a diagonal on one.
        for wall in [[[2, 4], [3, 4]], [[3, 4], [4, 4]]] {
            assert!(on(wall, [2.5, 4.], [3.5, 4.]));
        }
        assert!(on([[2, 5], [3, 4]], [2.85, 4.15], [2.15, 4.85]));
    }
}
