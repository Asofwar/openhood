//! Apply the road profile after the world planner has joined the lots.

use std::ops::Range;

use crate::{road_network::Roads, route_plan::Unsupported};

use super::super::path::{PathPlan, PlanNode};
use super::{add, cross, distance, dot, scale, sub, unit, Point};

const ROAD: u32 = 13;
const DRIVE: u32 = 8;
const WALK: u32 = 9;
const TRANSFER: u32 = 16;
const SPECIAL: u32 = 18;
const START_ON_ROAD: u32 = 0x80;
const END_ON_ROAD: u32 = 0x200;
const SPECIAL_LANE: u32 = 0x40_0000;

/// The planner settings for a single street pass.
pub(super) struct Profile<'a> {
    pub(super) roads: &'a Roads,
    pub(super) flags: u32,
    pub(super) mode: u32,
    pub(super) car_distance: f32,
    pub(super) mark_crossings: bool,
}

#[derive(Clone, Copy)]
struct Mark {
    source: usize,
    centre: Point,
    offset: Point,
    line: u32,
    crossing: bool,
}

impl Mark {
    fn point(&self) -> Point {
        add(self.centre, self.offset)
    }

    fn node(&self, mut original: PlanNode) -> PlanNode {
        let [x, z] = self.point();
        original.position[0] = x;
        original.position[2] = z;
        original.data = self.line;
        match self.line {
            DRIVE => (original.kind, original.tag) = (1, 0x3B83),
            WALK => (original.kind, original.tag) = (10, 0xB828),
            SPECIAL => (original.kind, original.tag) = (11, 0xB828),
            _ => {}
        }
        original
    }
}

/// A turn divides a run into sections which may choose different sides.
struct Section {
    range: Range<usize>,
    line: u32,
}

#[derive(Clone, Copy, Default)]
struct Corner {
    normal: Point,
    factor: f32,
    sharp: bool,
}

fn normal([x, z]: Point) -> Point {
    [-z, x]
}

fn corner(before: Point, here: Point, after: Point) -> Corner {
    let incoming = unit(sub(here, before));
    let outgoing = unit(sub(after, here));
    match (incoming, outgoing) {
        (Some(a), Some(b)) => {
            let cosine = dot(a, b);
            let summed = normal(add(a, b));
            let length = distance(summed, [0.; 2]);
            let direction = if summed.iter().all(|x| x.abs() <= f32::EPSILON) {
                [0.; 2]
            } else {
                summed.map(|x| (f64::from(x) / length) as f32)
            };
            let factor = if cosine < -0.95 {
                1.4
            } else {
                ((1.0 + cosine) * 0.5).sqrt().recip()
            };
            Corner {
                normal: direction,
                factor,
                sharp: cosine < 0.05,
            }
        }
        (Some(d), None) | (None, Some(d)) => Corner {
            normal: normal(d),
            factor: 1.,
            sharp: false,
        },
        (None, None) => Corner::default(),
    }
}

impl Profile<'_> {
    fn centreline(&self, nodes: &[PlanNode]) -> Vec<Mark> {
        let mut marks = Vec::with_capacity(nodes.len());
        let mut i = 0;
        while i < nodes.len() {
            if self.flags & START_ON_ROAD != 0
                && i > 0
                && nodes[i].kind == 0
                && marks
                    .last()
                    .is_some_and(|m: &Mark| nodes[m.source].kind == 1)
            {
                if let Some(steps) =
                    (1..=3).find(|&n| nodes.get(i + n).is_some_and(|p| p.kind == 1))
                {
                    i += steps;
                }
            }
            let node = nodes[i];
            marks.push(Mark {
                source: i,
                centre: [node.position[0], node.position[2]],
                offset: [0.; 2],
                line: node.data,
                crossing: false,
            });
            i += 1;
        }
        marks
    }

    /// Project an approach point onto the road, allowing a projection beyond
    /// a centreline endpoint but never reversing the direction of the run.
    fn project(
        &self,
        approach: Point,
        end: Point,
        inside: Point,
        clear: &impl Fn(Point, Point) -> Result<bool, Unsupported>,
    ) -> Result<Point, Unsupported> {
        let axis = sub(inside, end);
        let Some(d) = unit(axis) else { return Ok(end) };
        let t = (dot(approach, axis) - dot(end, axis)) / dot(axis, axis);
        let p = add(end, scale(axis, t));
        if self.roads.on_road(p) && clear(approach, p)? {
            let remaining = sub(inside, p);
            if dot(remaining, remaining) >= 0.5
                && unit(remaining).is_some_and(|new| dot(d, new) >= 0.75)
            {
                return Ok(p);
            }
        }
        Ok(end)
    }

    fn runs(
        &self,
        marks: &mut [Mark],
        clear: &impl Fn(Point, Point) -> Result<bool, Unsupported>,
    ) -> Result<(Vec<Mark>, Vec<Section>), Unsupported> {
        let mut output = Vec::with_capacity(marks.len());
        let mut runs = Vec::new();
        let mut driving = self.flags & START_ON_ROAD != 0;
        output.push(marks[0]);
        let mut i = 1;
        while i < marks.len() {
            if marks[i].line != ROAD || i + 1 == marks.len() {
                output.push(marks[i]);
                i += 1;
                continue;
            }
            let first = i;
            while i < marks.len() && marks[i].line == ROAD {
                i += 1;
            }
            let last = i - 1;
            if last > first && self.flags & START_ON_ROAD == 0 {
                marks[first].centre = self.project(
                    marks[first - 1].centre,
                    marks[first].centre,
                    marks[first + 1].centre,
                    clear,
                )?;
            }
            let mut length = marks[first..i].windows(2).fold(0f32, |sum, pair| {
                (f64::from(sum) + distance(pair[0].centre, pair[1].centre)) as f32
            });
            if last > first && i < marks.len() {
                let old = marks[last].centre;
                let prev = marks[last - 1].centre;
                let end = self.project(marks[i].centre, old, prev, clear)?;
                if end != old {
                    length = (f64::from(length) - distance(sub(prev, old), [0.; 2])
                        + distance(sub(prev, end), [0.; 2])) as f32;
                    marks[last].centre = end;
                }
            }
            let starts_driving = first == 1 && self.flags & START_ON_ROAD != 0;
            let duplicate = self.flags & END_ON_ROAD == 0
                && if self.flags & START_ON_ROAD != 0 {
                    first != 1 || last > first
                } else {
                    length >= self.car_distance
                };
            let mut emit = |slice: &[Mark], length: f32| {
                let start = output.len();
                let line = if self.flags & SPECIAL_LANE != 0 {
                    SPECIAL
                } else if driving {
                    DRIVE
                } else if self.mode & 2 != 0 && length >= self.car_distance {
                    if slice.len() == 1 {
                        TRANSFER
                    } else {
                        DRIVE
                    }
                } else {
                    WALK
                };
                output.extend_from_slice(slice);
                runs.push(Section {
                    range: start..output.len(),
                    line,
                });
                driving = false;
            };
            if duplicate && !starts_driving {
                emit(&marks[first..=first], 0.);
            }
            emit(&marks[first..i], length);
            if duplicate {
                emit(&marks[last..=last], 0.);
            }
        }
        Ok((output, runs))
    }

    fn directions(&self, marks: &mut [Mark], runs: Vec<Section>) -> (Vec<Corner>, Vec<Section>) {
        let mut corners = vec![Corner::default(); marks.len()];
        let mut sections = Vec::with_capacity(runs.len());
        for Section { range, line } in runs {
            let mut start = range.start;
            for index in range.clone() {
                marks[index].line = line;
                let mut prev = index.saturating_sub(1).max(range.start);
                let mut next = (index + 1).min(range.end - 1);
                if prev == next {
                    let expected =
                        if self.mode & 2 != 0 || (self.flags & START_ON_ROAD != 0 && index == 1) {
                            DRIVE
                        } else {
                            WALK
                        };
                    if index > 2 && marks[index - 2].line == expected {
                        prev = index - 2;
                    } else if marks.get(index + 2).is_some_and(|m| m.line == ROAD) {
                        next = index + 2;
                    }
                }
                let c = corner(marks[prev].centre, marks[index].centre, marks[next].centre);
                corners[index] = c;
                if c.sharp {
                    sections.push(Section {
                        range: start..index + 1,
                        line,
                    });
                    start = index + 1;
                }
            }
            if start < range.end {
                sections.push(Section {
                    range: start..range.end,
                    line,
                });
            }
        }
        (corners, sections)
    }

    fn side(marks: &[Mark], index: usize, range: &Range<usize>, c: Corner) -> f32 {
        let approach = marks[range.start - 1].point();
        let far = marks[range.end - 1].centre;
        let departure = marks[range.end.min(marks.len() - 1)].point();
        let delta = scale(scale(c.normal, c.factor), 5.);
        let path = |offset: Point| {
            let near = add(marks[index].centre, offset);
            distance(near, approach) + distance(sub(add(far, offset), departure), [0.; 2])
        };
        if path(delta) > path(scale(delta, -1.)) {
            -4.5
        } else {
            5.25
        }
    }

    fn shift(
        &self,
        marks: &mut [Mark],
        corners: &[Corner],
        sections: &[Section],
        open: impl Fn(Point) -> Result<bool, Unsupported>,
    ) -> Result<(), Unsupported> {
        let mut side = 0.;
        for Section { range, line } in sections {
            if range.start <= 1 || !corners[range.start - 1].sharp {
                side = 0.;
            }
            for index in range.clone() {
                let corner = corners[index];
                if corner.normal == [0.; 2] {
                    continue;
                }
                let first = index == range.start;
                let last = index + 1 == range.end;
                let width = match *line {
                    SPECIAL => 3.6,
                    WALK => {
                        if first || corner.sharp || side == 0. {
                            let old = side;
                            side = Self::side(marks, index, range, corner);
                            if self.mark_crossings && old != 0. && old != side * corner.factor {
                                marks[index].crossing = true;
                                if !first {
                                    marks[index - 1].crossing = true;
                                }
                            }
                        }
                        side
                    }
                    _ => 2.,
                };
                let mut offset = width * corner.factor;
                marks[index].offset = scale(corner.normal, offset);
                if *line != WALK {
                    continue;
                }
                let step = 0.125_f32.copysign(offset);
                for trial in 0..11 {
                    offset += trial as f32 * step;
                    if offset.abs() > 6. {
                        break;
                    }
                    let shift = scale(corner.normal, offset);
                    if open(add(marks[index].centre, shift))? {
                        marks[index].offset = shift;
                        break;
                    }
                }
                if self.mark_crossings && (first || last) {
                    let neighbour = if last { index + 1 } else { index - 1 };
                    if let Some(other) = marks.get(neighbour) {
                        let p = marks[index].point();
                        let delta = sub(other.point(), p);
                        let squared = dot(delta, delta);
                        if squared >= 36. {
                            let sample = scale(scale(delta, squared.sqrt().recip()), 6.);
                            marks[index].crossing |= self.roads.on_road(add(p, sample));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn turns(&self, marks: &mut Vec<Mark>) {
        if self.flags & START_ON_ROAD != 0 {
            marks[1].offset = [0.; 2];
            if marks.len() > 4 && marks[2].line == DRIVE && marks[3].line == DRIVE {
                let axis = sub(marks[2].centre, marks[3].centre);
                if cross(sub(marks[1].centre, marks[2].centre), axis) <= 0. {
                    if let Some(d) = unit(axis) {
                        marks.insert(1, marks[1]);
                        marks[1].centre = marks[0].point();
                        marks[2].centre = add(marks[1].centre, scale(d, 3.));
                        marks[3].centre = marks[2].centre;
                        marks[3].offset = scale(normal(d), -4.);
                    }
                }
            }
        }
        let n = marks.len();
        if self.flags & END_ON_ROAD == 0
            || n <= 4
            || marks[n - 3].line != DRIVE
            || marks[n - 2].line != DRIVE
        {
            return;
        }
        let end = marks[n - 1].centre;
        let mut mark = marks[n - 3];
        let axis = sub(marks[n - 2].centre, mark.centre);
        if cross(sub(end, mark.centre), axis) < 0. {
            return;
        }
        let Some(d) = unit(axis) else { return };
        let lateral = scale(normal(d), 4.);
        mark.centre = end;
        let prepare = |length| {
            let offset = scale(d, length);
            (
                Mark {
                    offset: add(offset, lateral),
                    ..mark
                },
                Mark { offset, ..mark },
            )
        };
        let mut turn = prepare(15.);
        if !self.roads.on_road(turn.1.point()) || !self.roads.on_road(turn.0.point()) {
            turn = prepare(7.);
        }
        marks[n - 2] = turn.0;
        marks.insert(n - 1, turn.1);
    }

    /// Only publish the new nodes once every required world query has succeeded.
    pub(super) fn align(
        &self,
        plan: &mut PathPlan,
        clear: impl Fn(Point, Point) -> Result<bool, Unsupported>,
        open: impl Fn(Point) -> Result<bool, Unsupported>,
    ) -> Result<(), Unsupported> {
        if plan.nodes.len() < 2
            || self.flags & START_ON_ROAD == 0
                && !plan
                    .nodes
                    .iter()
                    .any(|n| matches!(n.data, ROAD | DRIVE | WALK | SPECIAL))
        {
            return Ok(());
        }
        let mut centres = self.centreline(&plan.nodes);
        let (mut marks, runs) = self.runs(&mut centres, &clear)?;
        let (corners, sections) = self.directions(&mut marks, runs);
        self.shift(&mut marks, &corners, &sections, open)?;
        self.turns(&mut marks);
        if self.mark_crossings {
            for marked in marks.iter().filter(|m| m.crossing) {
                plan.nodes[marked.source].flags |= 0x20;
            }
        }
        plan.nodes = marks.iter().map(|m| m.node(plan.nodes[m.source])).collect();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use oh_formats::world_roads::{Spline, WorldRoads};

    use super::*;

    fn straight_road() -> Roads {
        Roads::new(WorldRoads {
            roads: vec![Spline {
                points: [[0., 0.], [20., 0.], [40., 0.], [60., 0.]],
                texture_set: 0,
                flag: false,
                flag_b: false,
                flag_c: false,
                links: vec![],
            }],
            ..WorldRoads::default()
        })
    }

    fn walking(roads: &Roads) -> Profile<'_> {
        Profile {
            roads,
            flags: 0,
            mode: 1,
            car_distance: 50.,
            mark_crossings: false,
        }
    }

    fn route(xz: &[[f32; 2]]) -> PathPlan {
        let last = xz.len() - 1;
        PathPlan {
            nodes: xz
                .iter()
                .enumerate()
                .map(|(i, &[x, z])| PlanNode {
                    position: [x, i as f32, z],
                    kind: if i == 0 {
                        6
                    } else if i == last {
                        7
                    } else {
                        0
                    },
                    data: if i == 0 || i == last { 0 } else { 13 },
                    object: i as u64,
                    ..PlanNode::default()
                })
                .collect(),
        }
    }

    #[test]
    fn car_distance_includes_equality_and_preserves_transfer_nodes() {
        let mut plan = route(&[[6., 7.], [10., 0.], [25., 0.], [40., 0.], [44., 7.]]);
        let roads = Roads::default();
        let profile = Profile {
            roads: &roads,
            flags: 0,
            mode: 2,
            car_distance: 30.,
            mark_crossings: false,
        };
        profile
            .align(&mut plan, |_, _| Ok(false), |_| Ok(true))
            .unwrap();
        assert_eq!(
            plan.nodes.iter().map(|n| n.kind).collect::<Vec<_>>(),
            [6, 10, 1, 1, 1, 10, 7]
        );
        assert_eq!(plan.nodes[2].position, [10., 1., 2.]);
        assert_eq!(plan.nodes[2].tag, 0x3B83);
        assert_eq!(plan.nodes[5].position, [40., 3., 5.25]);
    }

    #[test]
    fn projection_and_sidewalk_prefer_the_nearer_approach_and_keep_the_far_end_clear() {
        let roads = straight_road();
        let mut plan = route(&[[6., -9.], [10., 0.], [25., 0.], [40., 0.], [44., -7.]]);
        walking(&roads)
            .align(&mut plan, |from, _| Ok(from[0] < 20.), |_| Ok(true))
            .unwrap();
        assert_eq!(plan.nodes.len(), 5);
        assert_eq!(plan.nodes[1].position, [6., 1., -4.5]);
        assert_eq!(plan.nodes[2].position, [25., 2., -4.5]);
        assert_eq!(plan.nodes[3].position, [40., 3., -4.5]);
        assert_eq!(plan.nodes[3].kind, 10);
        assert_eq!(plan.nodes[3].data, 9);
        assert_eq!(plan.nodes[4].position, [44., 4., -7.]);
    }

    #[test]
    fn rejected_sidewalk_samples_use_cumulative_steps_without_leaving_the_road() {
        let roads = straight_road();
        let start = route(&[[6., 7.], [10., 0.], [20., 0.], [24., 7.]]);
        let mut plan = start.clone();
        walking(&roads)
            .align(
                &mut plan,
                |_, _| Ok(false),
                |p| {
                    assert!(p[1] <= 6.);
                    Ok(p[0] == 10. && p[1] > 5.5)
                },
            )
            .unwrap();
        assert_eq!(plan.nodes[1].position, [10., 1., 5.625]);
        assert_eq!(plan.nodes[2].position, [20., 2., 5.25]);
        let mut failed = start.clone();
        assert_eq!(
            walking(&roads).align(&mut failed, |_, _| Ok(true), |_| Err(Unsupported)),
            Err(Unsupported)
        );
        assert_eq!(failed, start);
    }

    #[test]
    fn special_lane_miters_turns_and_preserves_horizontal_reversals() {
        let roads = Roads::default();
        let profile = Profile {
            flags: SPECIAL_LANE,
            ..walking(&roads)
        };
        let mut plan = route(&[
            [0., 0.],
            [10., 0.],
            [15., 0.],
            [15., 5.],
            [15., 0.],
            [16., 0.],
        ]);
        profile
            .align(&mut plan, |_, _| Err(Unsupported), |_| Err(Unsupported))
            .unwrap();
        assert_eq!(plan.nodes[1].kind, 11);
        assert_eq!(plan.nodes[1].data, 18);
        assert!((plan.nodes[2].position[0] - 11.4).abs() < 1e-5);
        assert!((plan.nodes[2].position[2] - 3.6).abs() < 1e-5);
        assert_eq!(plan.nodes[3].position, [15., 3., 5.]);
    }

    #[test]
    fn while_driving_short_gaps_disappear_and_both_turns_gain_approach_points() {
        let roads = straight_road();
        let profile = Profile {
            flags: START_ON_ROAD | END_ON_ROAD,
            ..walking(&roads)
        };
        let mut plan = route(&[
            [0., 0.],
            [5., 0.],
            [6., 0.],
            [8., 0.],
            [10., 0.],
            [15., 0.],
            [55., 0.],
        ]);
        plan.nodes[1].kind = 1;
        plan.nodes[4].kind = 1;
        profile
            .align(&mut plan, |_, _| Ok(false), |_| Err(Unsupported))
            .unwrap();
        assert_eq!(plan.nodes.len(), 7);
        assert_eq!(plan.nodes[1].position, [0., 1., 0.]);
        assert_eq!(plan.nodes[2].position, [-3., 1., 0.]);
        assert_eq!(plan.nodes[3].position, [-3., 4., 4.]);
        assert_eq!(plan.nodes[4].position, [62., 4., 4.]);
        assert_eq!(plan.nodes[5].position, [62., 4., 0.]);
        assert_eq!(plan.nodes[6].position, [55., 6., 0.]);
    }

    #[test]
    fn a_neighbouring_road_can_mark_a_pedestrian_crossing() {
        let roads = straight_road();
        let profile = Profile {
            mark_crossings: true,
            ..walking(&roads)
        };
        let mut plan = route(&[[10., -5.], [10., 0.], [20., 0.], [20., 8.]]);
        profile
            .align(&mut plan, |_, _| Ok(false), |_| Ok(true))
            .unwrap();
        assert_eq!(plan.nodes[1].flags, 0x20);
        assert_eq!(plan.nodes[2].flags, 0);
    }
}
