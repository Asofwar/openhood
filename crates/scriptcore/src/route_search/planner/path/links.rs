//! Movement-specific costs on the tiled world graph.

use std::{cell::Cell, collections::BTreeSet};

use oh_formats::world_routing::Node;

use crate::route_search::candidate::is_water_path;

use super::super::{lot_entry::waypoint_xz, settings};
use super::{Height, Lot, PathWorld, PlanParams, PlanPoint, Unsupported, Waypoint};

pub(super) const UNREACHABLE: f32 = 100_000_000.;
const REVISIT: f32 = 5_000_000.;
type Xz = [f32; 2];

pub(super) fn squared(from: Xz, to: Xz) -> f32 {
    let x = to[0] - from[0];
    let z = to[1] - from[1];
    x * x + z * z
}

pub(super) fn vertex(world: &impl PathWorld, key: Waypoint) -> Result<&Node, Unsupported> {
    let index = world.components()?.dense(key)?;
    world.graph()?.nodes.get(index).ok_or(Unsupported)
}

pub(super) fn kind(node: &Node) -> u16 {
    node.usage & 31
}

pub(crate) fn waypoint_lot(
    world: &impl PathWorld,
    key: Waypoint,
) -> Result<Option<Lot>, Unsupported> {
    let node = vertex(world, key)?;
    let centre = match kind(node) {
        1 => node,
        2 | 21 => {
            let Some(edge) = node.edges.first() else {
                return Ok(None);
            };
            let centre = world.graph()?.nodes.get(edge.target).ok_or(Unsupported)?;
            if kind(centre) != 1 {
                return Ok(None);
            }
            centre
        }
        _ => return Ok(None),
    };
    let [x, z] = waypoint_xz(centre);
    let [x0, z0, _, _] = world.grid()?.ok_or(Unsupported)?.bounds;
    world.lot(PlanPoint {
        x: x + x0,
        z: z + z0,
        level: 0,
    })
}

// The door restriction compares the original relative reference. Dense
// indices would accidentally compare absolute tile addresses instead.
fn first_reference(world: &impl PathWorld, node: &Node) -> Result<[i64; 3], Unsupported> {
    let graph = world.graph()?;
    let index = node.edges.first().ok_or(Unsupported)?.target;
    let dest = graph.nodes.get(index).ok_or(Unsupported)?;
    let slot = world.components()?.key(graph, index)?[1];
    Ok([
        i64::from(dest.tile[0]) - i64::from(node.tile[0]),
        i64::from(dest.tile[1]) - i64::from(node.tile[1]),
        i64::from(slot),
    ])
}

#[derive(Default, Debug)]
pub(super) struct Gate {
    pub(super) key: Option<Waypoint>,
    pub(super) preferred: Option<Waypoint>,
    pub(super) point: Xz,
    pub(super) roots: BTreeSet<u32>,
}

#[derive(Default, Clone, Copy, Debug)]
pub(super) struct Prices {
    pub(super) trespass: f32,
    keep: f32,
    sidewalk: f32,
    riding: f32,
    street: f32,
    water_lot: f32,
}

const SECTION: &str = "Routing: World Routing Tuning";

impl Prices {
    fn load(long: bool) -> Result<Self, Unsupported> {
        let read = |name: &str, fallback: f32, short: f32| {
            let group = if long { "LONG" } else { "SHORT" };
            settings::number(
                SECTION,
                &format!("WR {group} {name} cost"),
                if long { fallback } else { short },
            )
        };
        let scale = |v: f32| if v == 0.0 { 0.0 } else { 1.0 / v };
        Ok(Self {
            keep: read("Keep type", 1.3, 1.3)?,
            trespass: read("Tresspassing", 2., 2.)?,
            sidewalk: scale(read("Sidewalk", 4., 2.)?),
            riding: scale(read("Riding", 10., 2.)?),
            street: scale(read("Street", 10., 2.)?),
            water_lot: read("Water Lot", 10., 2.)?,
        })
    }

    fn road(self, from: &Node, to: &Node) -> f32 {
        if kind(from) == 13 || kind(to) == 13 {
            self.street
        } else {
            self.riding
        }
    }
}

/// What the world answered about single waypoints during one search, by
/// dense index. A search reaches a waypoint from every neighbour, and the
/// world stays as it is meanwhile. Empty outside a search.
#[derive(Default, Debug)]
pub(super) struct Answers {
    roots: Vec<Cell<Option<u32>>>,
    allowed: Vec<Cell<Option<bool>>>,
}

impl Answers {
    pub(super) fn for_search(nodes: usize) -> Self {
        Self {
            roots: vec![Cell::new(None); nodes],
            allowed: vec![Cell::new(None); nodes],
        }
    }
}

/// The kept answer for `key`, or that of `ask`. An error is not kept: it
/// ends the search.
fn known<T: Copy>(
    kept: &[Cell<Option<T>>],
    world: &impl PathWorld,
    key: Waypoint,
    ask: impl FnOnce() -> Result<T, Unsupported>,
) -> Result<T, Unsupported> {
    if kept.is_empty() {
        return ask();
    }
    let Some(slot) = kept.get(world.components()?.dense(key)?) else {
        return ask();
    };
    if let Some(answer) = slot.get() {
        return Ok(answer);
    }
    let answer = ask()?;
    slot.set(Some(answer));
    Ok(answer)
}

#[derive(Default, Debug)]
pub(super) struct Travel {
    pub(super) params: PlanParams,
    pub(super) mode: u32,
    pub(super) flags: u32,
    pub(super) ends: [Gate; 2],
    pub(super) anchors: [Waypoint; 2],
    pub(super) original: [Xz; 2],
    pub(super) circle: Option<(Xz, f32)>,
    pub(super) prices: Prices,
    pub(super) answers: Answers,
}

impl Travel {
    fn exit_root(&self, world: &impl PathWorld, key: Waypoint) -> Result<u32, Unsupported> {
        known(&self.answers.roots, world, key, || world.exit_root(key))
    }

    pub(super) fn configure(&mut self, world: &impl PathWorld) -> Result<f32, Unsupported> {
        self.prices = Prices::load(true)?;
        let estimate = self.estimate(world, self.anchors[0])?;
        if estimate <= settings::number(SECTION, "WR Long Distance Threshold", 50.)? {
            self.prices = Prices::load(false)?;
        }
        if self.flags & 0x40 != 0 {
            self.prices.trespass = f32::MAX;
        }
        Ok(estimate)
    }

    pub(super) fn deep(&self) -> bool {
        self.flags & 0x100 != 0 && is_water_path(self.params.path_type & 0xcf00)
    }

    pub(super) fn step(
        &self,
        world: &impl PathWorld,
        from: Waypoint,
        to: Waypoint,
        edge: u8,
        parent: Option<Waypoint>,
    ) -> Result<f32, Unsupported> {
        self.price(world, from, to, Some(edge), parent)
    }

    pub(super) fn estimate(
        &self,
        world: &impl PathWorld,
        from: Waypoint,
    ) -> Result<f32, Unsupported> {
        self.price(world, from, self.anchors[1], None, None)
    }

    fn water(
        &self,
        world: &impl PathWorld,
        from: Waypoint,
        to: Waypoint,
    ) -> Result<f32, Unsupported> {
        if self.mode == 2 || self.flags & 0x80 == 0 {
            return Ok(UNREACHABLE);
        }
        if from[0] == to[0] {
            return Ok(if from == to { 1. } else { UNREACHABLE });
        }
        let Some(grid) = world.grid()? else {
            return Ok(100.);
        };
        let (side, water, land) = if from[0] == u16::MAX {
            (0, from, to)
        } else {
            (1, to, from)
        };
        let size = grid.cells.region_size(water[1] as u8);
        if self.mode == 4 {
            return Ok(if side == 0 && size > 0 {
                size as f32
            } else {
                100.
            });
        }
        let node = vertex(world, land)?;
        if self.mode == 3 && kind(node) == 21 && self.submerged(world, land, side)? {
            return Ok(self.prices.water_lot);
        }
        if water == self.anchors[side] {
            return Ok(10. * squared(self.original[side], waypoint_xz(node)).sqrt());
        }
        if self.mode == 1 && kind(node) == 21 {
            return Ok(self.prices.water_lot);
        }
        Ok(((f64::from(size) * 10.) as f32).max(1.))
    }

    fn submerged(
        &self,
        world: &impl PathWorld,
        land: Waypoint,
        water_side: usize,
    ) -> Result<bool, Unsupported> {
        let [x, z] = self.original[1 - water_side];
        let at = PlanPoint { x, z, level: 0 };
        let Some(lot) = world.lot(at)?.filter(|lot| lot.submerged) else {
            return Ok(false);
        };
        if super::waypoint_lot(world, land)?.map(|owner| owner.id) != Some(lot.id) {
            return Ok(false);
        }
        let deep = if water_side == 0 {
            self.deep()
        } else {
            self.flags & 0x100 != 0
        };
        let surface = world.height(at, Height::Ground)?;
        Ok(surface < world.sea_level() - if deep { 0.75 } else { 0.0 })
    }

    fn permitted(
        &self,
        world: &impl PathWorld,
        a: &Node,
        b: &Node,
        to: Waypoint,
    ) -> Result<bool, Unsupported> {
        if (self.flags & 0x200 != 0 && kind(b) == 2) || (self.flags & 0x180 == 0 && kind(b) == 21) {
            return Ok(false);
        }
        if !world.waypoint_blocked(to)? {
            return Ok(true);
        }
        Ok(matches!(kind(a), 2 | 21)
            && matches!(kind(b), 2 | 21)
            && first_reference(world, a)? == first_reference(world, b)?)
    }

    fn through(
        &self,
        world: &impl PathWorld,
        a: Waypoint,
        b: Waypoint,
    ) -> Result<f32, Unsupported> {
        if self.mode == 4 && self.prices.trespass == f32::MAX {
            return Ok(f32::INFINITY);
        }
        let base = if self.exit_root(world, a)? == self.exit_root(world, b)? {
            10.
        } else {
            1000.
        };
        Ok(if self.mode == 4 {
            base
        } else {
            base * self.prices.trespass
        })
    }

    fn entrance(
        &self,
        world: &impl PathWorld,
        key: Waypoint,
        side: usize,
    ) -> Result<Option<f32>, Unsupported> {
        let end = &self.ends[side];
        if !end.roots.contains(&self.exit_root(world, key)?) {
            return Ok(None);
        }
        Ok(Some(
            if self.flags & (4 << side) != 0 || end.preferred == Some(key) {
                10.
            } else {
                30.
            },
        ))
    }

    fn price(
        &self,
        world: &impl PathWorld,
        from: Waypoint,
        to: Waypoint,
        edge: Option<u8>,
        parent: Option<Waypoint>,
    ) -> Result<f32, Unsupported> {
        if !matches!(self.mode, 1..=4) {
            return Ok(if edge.is_some() { UNREACHABLE } else { 1. });
        }
        if from[0] == u16::MAX || to[0] == u16::MAX {
            return self.water(world, from, to);
        }
        let source = vertex(world, from)?;
        let target = vertex(world, to)?;
        let mut a = source;
        let mut scale = 1.;
        if let Some(k) = edge {
            if self.mode == 2 {
                if k != 3 {
                    return Ok(UNREACHABLE);
                }
                scale = self.prices.road(a, target);
            } else {
                if k == 0 || !self.permitted(world, a, target, to)? {
                    return Ok(UNREACHABLE);
                }
                scale = match k {
                    1 if (Some(to) == self.ends[0].key && self.flags & 16 != 0)
                        || (Some(to) == self.ends[1].key && self.flags & 32 != 0) =>
                    {
                        return Ok(REVISIT)
                    }
                    1 if Some(to) == self.ends[1].key => {
                        let Some(v) = self.entrance(world, from, 1)? else {
                            return Ok(UNREACHABLE);
                        };
                        v
                    }
                    1 if kind(target) != 1 => {
                        if let Some(previous) = parent {
                            a = vertex(world, previous)?;
                            self.through(world, previous, to)?
                        } else {
                            let Some(v) = self.entrance(world, to, 0)? else {
                                return Ok(UNREACHABLE);
                            };
                            v
                        }
                    }
                    2 => self.through(world, from, to)?,
                    3 if self.mode == 3 => 10. * self.prices.road(a, target),
                    3..=5 if self.mode != 4 => 10. * self.prices.sidewalk,
                    _ => 10.,
                };
                if self.mode != 4 && kind(a) != kind(target) {
                    scale *= self.prices.keep
                }
                if scale <= 0. {
                    return Ok(0.);
                }
            }
        }
        let mut dest = waypoint_xz(target);
        if self.mode != 2 {
            if self.flags & 2 != 0 && kind(target) == 1 && self.ends[1].key == Some(to) {
                dest = self.ends[1].point;
                scale *= self.prices.keep;
            } else if matches!(kind(target), 2 | 21)
                && !known(&self.answers.allowed, world, to, || {
                    world.waypoint_allowed(dest)
                })?
            {
                return Ok(UNREACHABLE);
            }
        }
        if edge != Some(3)
            && self
                .circle
                .is_some_and(|(centre, radius2)| squared(centre, dest) > radius2)
        {
            return Ok(UNREACHABLE);
        }
        // A visit across a lot centre measures from the previous gate,
        // keeping the current tile for the two local coordinates.
        let origin = if self.mode != 2
            && self.flags & 1 != 0
            && kind(a) == 1
            && self.ends[0].key == Some(from)
        {
            scale *= self.prices.keep;
            self.ends[0].point
        } else {
            std::array::from_fn(|i| source.tile[i] as f32 * 32. + f32::from(a.point[i]) * 0.125)
        };
        if matches!(edge, Some(2 | 7))
            && world.segment_blocked(origin, dest, &self.params, false)?
        {
            return Ok(UNREACHABLE);
        }
        Ok(squared(origin, dest).sqrt() * scale)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_world::{network, World};
    use super::super::WorldGrid;
    use super::*;

    const A: Waypoint = [0, 0];
    const B: Waypoint = [0, 1];
    const C: Waypoint = [0, 2];
    const WATER: Waypoint = [u16::MAX, 1];

    fn costs(mode: u32) -> Travel {
        Travel {
            mode,
            anchors: [A, B],
            prices: Prices {
                trespass: 4.0,
                keep: 2.0,
                sidewalk: 0.25,
                street: 0.0625,
                riding: 0.125,
                water_lot: 76.0,
            },
            ..Default::default()
        }
    }

    fn step(world: &World, travel: &Travel, kind: u8) -> f32 {
        travel.step(world, A, B, kind, None).unwrap()
    }

    #[test]
    fn road_only_and_mixed_prices_differ_on_the_same_edge() {
        let world = network(&[([0, 0], 13, &[]), ([24, 32], 4, &[])]);
        let mut travel = costs(2);
        assert_eq!(travel.estimate(&world, A).unwrap(), 5.0);
        assert_eq!(step(&world, &travel, 3), 5.0 / 16.0);
        assert_eq!(step(&world, &travel, 4), UNREACHABLE);
        travel.mode = 3;
        assert_eq!(step(&world, &travel, 3), 100.0 / 16.0);
        assert_eq!(step(&world, &travel, 4), 25.0);
        travel.mode = 1;
        assert_eq!(step(&world, &travel, 3), 25.0);
        travel.mode = 4;
        assert_eq!(step(&world, &travel, 3), 50.0);
        assert_eq!(step(&world, &travel, 0), UNREACHABLE);
    }

    #[test]
    fn a_live_lock_disallows_an_edge_whose_saved_target_was_open() {
        let mut world = network(&[([0, 0], 4, &[]), ([8, 0], 2, &[(0, 1)])]);
        let travel = costs(1);
        assert_eq!(step(&world, &travel, 5), 5.);
        world.locked.insert(B);
        assert_eq!(step(&world, &travel, 5), UNREACHABLE);
    }

    #[test]
    fn a_closed_gate_needs_both_a_matching_reference_and_a_legal_position() {
        let mut world = network(&[
            ([0, 0], 2, &[(2, 1)]),
            ([8, 0], 0x82, &[(0, 1)]),
            ([24, 0], 1, &[]),
        ]);
        let mut travel = costs(1);
        assert_eq!(step(&world, &travel, 5), UNREACHABLE);
        world.graph.as_mut().unwrap().nodes[1].edges[0].target = 2;
        assert_eq!(step(&world, &travel, 5), 2.5);
        travel.flags = 0x200;
        assert_eq!(step(&world, &travel, 5), UNREACHABLE);
        travel.flags = 0;
        world.forbidden.push([1.0, 0.0]);
        assert_eq!(step(&world, &travel, 5), UNREACHABLE);
        assert_eq!(travel.estimate(&world, A).unwrap(), UNREACHABLE);
        world.bounds = [8.0, 0.0, 32.0, 32.0];
        world.grid = Some(WorldGrid::default());
        assert_eq!(waypoint_lot(&world, A).unwrap().unwrap().id, 2);
    }

    #[test]
    fn entrances_charge_for_preference_and_test_the_root_before_pricing() {
        let mut world = network(&[([0, 0], 1, &[]), ([16, 0], 2, &[(0, 1)])]);
        let mut travel = costs(1);
        travel.ends[0].key = Some(A);
        travel.ends[0].point = [1., 0.];
        world.roots.insert(B, 93);
        assert_eq!(step(&world, &travel, 1), UNREACHABLE);
        travel.ends[0].roots.insert(93);
        assert_eq!(step(&world, &travel, 1), 120.);
        travel.ends[0].preferred = Some(B);
        assert_eq!(step(&world, &travel, 1), 40.);
        travel.flags = 1;
        assert_eq!(step(&world, &travel, 1), 40.);
        assert_eq!(travel.estimate(&world, A).unwrap(), 2.);
        travel.flags = 0x10;
        assert_eq!(travel.step(&world, B, A, 1, None).unwrap(), 5_000_000.);
        travel.ends[1].key = Some(A);
        travel.flags = 0;
        assert_eq!(travel.step(&world, B, A, 1, None).unwrap(), UNREACHABLE);
        travel.ends[1].roots.insert(93);
        assert_eq!(travel.step(&world, B, A, 1, None).unwrap(), 120.);
        travel.flags = 8;
        assert_eq!(travel.step(&world, B, A, 1, None).unwrap(), 40.);
    }

    #[test]
    fn crossing_a_centre_uses_the_previous_exit_and_its_coordinates() {
        let mut world = network(&[
            ([24, 0], 1, &[]),
            ([40, 0], 2, &[(0, 1)]),
            ([8, 0], 2, &[(0, 1)]),
        ]);
        world.roots.insert(B, 1);
        world.roots.insert(C, 2);
        let mut travel = costs(3);
        assert_eq!(travel.step(&world, A, B, 1, Some(C)).unwrap(), 16_000.);
        travel.mode = 4;
        assert_eq!(travel.step(&world, A, B, 1, Some(C)).unwrap(), 4_000.);
        world.roots.insert(C, 1);
        assert_eq!(travel.step(&world, A, B, 1, Some(C)).unwrap(), 40.);
        travel.prices.trespass = f32::MAX;
        assert!(travel.step(&world, A, B, 1, Some(C)).unwrap().is_infinite());
    }

    #[test]
    fn the_circle_and_dynamic_segments_have_distinct_exceptions() {
        let mut world = network(&[([0, 0], 4, &[]), ([16, 0], 4, &[])]);
        let mut travel = costs(1);
        travel.circle = Some(([0., 0.], 1.));
        assert_eq!(step(&world, &travel, 3), 5.);
        assert_eq!(step(&world, &travel, 4), UNREACHABLE);
        travel.circle = Some(([0., 0.], 4.));
        assert_eq!(step(&world, &travel, 2), 80.);
        assert_eq!(
            world.segments.borrow().as_slice(),
            &[([0., 0.], [2., 0.], false)]
        );
        world.blocked = Some(true);
        assert_eq!(step(&world, &travel, 7), UNREACHABLE);
        world.blocked = None;
        assert!(travel.step(&world, A, B, 7, None).is_err());
    }

    #[test]
    fn water_is_a_region_and_its_cost_is_directional() {
        let mut world = network(&[([24, 32], 19, &[])]);
        world.grid = Some(WorldGrid {
            cells: vec![[1, 0]; 3],
            sizes: vec![0, 3],
            ..Default::default()
        });
        let mut travel = costs(1);
        assert_eq!(travel.step(&world, A, WATER, 8, None).unwrap(), UNREACHABLE);
        travel.flags = 0x80;
        assert_eq!(travel.step(&world, WATER, WATER, 8, None).unwrap(), 1.);
        assert_eq!(
            travel.step(&world, WATER, [u16::MAX, 2], 8, None).unwrap(),
            UNREACHABLE
        );
        assert_eq!(travel.step(&world, A, WATER, 8, None).unwrap(), 30.);
        travel.anchors[1] = WATER;
        assert_eq!(travel.step(&world, A, WATER, 8, None).unwrap(), 50.);
        travel.mode = 4;
        assert_eq!(travel.step(&world, A, WATER, 8, None).unwrap(), 100.);
        assert_eq!(travel.step(&world, WATER, A, 8, None).unwrap(), 3.);
        travel.mode = 2;
        assert_eq!(travel.step(&world, WATER, A, 8, None).unwrap(), UNREACHABLE);
    }

    #[test]
    fn a_water_lot_checks_ownership_before_depth_in_mixed_mode() {
        let mut world = network(&[([24, 32], 21, &[(1, 1)]), ([8, 8], 1, &[])]);
        world.grid = Some(WorldGrid::default());
        world.sea = 0.5;
        world.submerged = true;
        let mut travel = costs(3);
        travel.flags = 0x80;
        travel.anchors[1] = WATER;
        assert_eq!(travel.step(&world, A, WATER, 8, None).unwrap(), 76.);
        travel.flags |= 0x100;
        assert_eq!(travel.step(&world, A, WATER, 8, None).unwrap(), 50.);
        travel.mode = 1;
        travel.anchors[1] = B;
        assert_eq!(travel.step(&world, A, WATER, 8, None).unwrap(), 76.);
    }
}
