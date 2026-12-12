//! Stroller eligibility before and after surface sampling.
//! See docs/scriptcore/RoutePostprocessStroller.md.

use std::cmp::Ordering;

use super::{GoalRecord, PlanNode, Unsupported};
use crate::route_search::{planner::settings, world::SavedSearchWorld};

const WALK: u16 = 0x40;
const BEGIN_AS_STROLLER: u32 = 0x2000;
const END_AS_STROLLER: u32 = 0x4000;
const SHORT_STEP: f32 = 0.4;

pub(crate) trait StrollerWorld {
    fn stroller_restricted(&self, node: &PlanNode) -> Result<bool, Unsupported>;
    fn stroller_height(&self, node: &PlanNode) -> Result<f32, Unsupported>;
    /// Minimum uninterrupted distance and maximum incline.
    fn stroller_limits(&self) -> Result<(f32, f32), Unsupported>;
}

impl StrollerWorld for SavedSearchWorld<'_> {
    fn stroller_restricted(&self, node: &PlanNode) -> Result<bool, Unsupported> {
        let [x, _, z] = node.position;
        let Some(lot) = self.lot_containing(x, z)? else {
            return Ok(false);
        };
        if node.level != 0 {
            return Ok(true);
        }
        let local = lot.local(node.position);
        Ok(self.grids(lot.id)?.region(0, [local.x, local.z], 0)? != 0)
    }

    fn stroller_height(&self, node: &PlanNode) -> Result<f32, Unsupported> {
        let [x, _, z] = node.position;
        let ponds = node.flags & 0x600 != 0;
        self.surface_height_at(x, z, i32::from(node.level), !ponds, ponds)
    }

    fn stroller_limits(&self) -> Result<(f32, f32), Unsupported> {
        Ok((
            settings::number("Config", "Stroller_MinimumPathLength", 5.0)?,
            settings::number("Config", "Stroller_MaxIncline", 0.03)?,
        ))
    }
}

fn delta(a: &PlanNode, b: &PlanNode) -> [f32; 2] {
    [b.position[0] - a.position[0], b.position[2] - a.position[2]]
}

fn horizontal(a: &PlanNode, b: &PlanNode) -> f64 {
    let [x, z] = delta(a, b).map(f64::from);
    (x * x + z * z).sqrt()
}

fn walking(nodes: &mut [PlanNode]) {
    for node in nodes {
        node.flags |= WALK;
    }
}

fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

/// A group ends at a long straight step or the last interior point. Only
/// steps inside groups contribute to the caller's advance, even when a
/// later group replaces an earlier boundary.
fn mark_turn(nodes: &mut [PlanNode], start: usize, facing: [f32; 2], after_heights: bool) -> usize {
    let angle = std::f32::consts::FRAC_1_SQRT_2;
    let (threshold, limit) = if after_heights {
        (angle, 2.)
    } else {
        (-angle, 3.)
    };
    let last = nodes.len() - 1;
    let mut cursor = start + 1;
    let mut advance = 0;
    let mut steps = 0;
    let mut distance = 0.;
    let mut turned = false;
    let mut boundary = None;
    // The original has no initialized tangent before a first nonzero step.
    let mut previous = [0.; 2];
    let mut initial = previous;
    while cursor < last {
        let vector = delta(&nodes[cursor - 1], &nodes[cursor]);
        let squared = dot(vector, vector);
        let (direction, length) = if squared > 0. {
            let inverse = f64::from(squared).sqrt().recip();
            (
                vector.map(|v| v * inverse as f32),
                (f64::from(squared) * inverse) as f32,
            )
        } else {
            (previous, 0.)
        };
        if cursor == start + 1 {
            initial = direction;
            previous = direction;
        }
        turned |= dot(initial, direction) < threshold;
        distance += length;
        let end_group = length > SHORT_STEP && (dot(previous, direction) > 0.95 || length > limit);
        if !end_group {
            previous = direction;
            cursor += 1;
            advance += 1;
            steps += 1;
            if cursor < last {
                continue;
            }
        }
        if turned && (after_heights || steps > 10) {
            boundary = Some(cursor - 1);
            initial = previous;
            steps = 0;
            distance = 0.;
            turned = false;
        } else if cursor < last {
            previous = direction;
            cursor += 1;
            steps += 1;
        }
        if length > limit || distance >= limit {
            break;
        }
    }
    if boundary.is_none()
        && cursor == last
        && (dot(initial, facing) < threshold || dot(previous, facing) < -0.7)
    {
        boundary = Some(last);
    }
    if let Some(end) = boundary {
        walking(&mut nodes[start + 1..end + usize::from(after_heights)]);
    }
    start + advance.max(1)
}

pub(super) fn prepare(
    world: &impl StrollerWorld,
    nodes: &mut [PlanNode],
    goal: &GoalRecord,
) -> Result<bool, Unsupported> {
    let last = nodes.len().checked_sub(1).ok_or(Unsupported)?;
    let mut i = 0;
    while i < last {
        let ordinary = matches!(nodes[i].data, 0 | 7 | 9);
        if nodes[i].kind == 1 || ordinary && matches!(nodes[i].kind, 2 | 4) {
            nodes[i].flags |= WALK;
        } else if ordinary && horizontal(&nodes[i], &nodes[i + 1]) < f64::from(SHORT_STEP) {
            i = mark_turn(nodes, i, goal.facing, false);
            continue;
        }
        i += 1;
    }
    for node in nodes {
        if node.flags & WALK == 0 && world.stroller_restricted(node)? {
            node.flags |= WALK;
        }
    }
    Ok(true)
}

fn check_inclines(
    world: &impl StrollerWorld,
    nodes: &mut [PlanNode],
    maximum: f32,
) -> Result<(), Unsupported> {
    for i in 0..nodes.len() - 1 {
        if nodes[i].flags & WALK != 0 {
            continue;
        }
        let start = world.stroller_height(&nodes[i])?;
        let end = world.stroller_height(&nodes[i + 1])?;
        let distance = horizontal(&nodes[i], &nodes[i + 1]);
        let slope = if distance > 0.0001 {
            ((f64::from(end) - f64::from(start)).abs() / distance) as f32
        } else {
            0.
        };
        if slope > maximum {
            nodes[i].flags |= WALK;
        }
    }
    Ok(())
}

fn check_lengths(nodes: &mut [PlanNode], minimum: f32) {
    let mut start = None;
    let mut length = 0_f32;
    for i in 0..nodes.len() - 1 {
        if start.is_none() && nodes[i].flags & WALK == 0 {
            start = Some(i);
        }
        let next = &nodes[i + 1];
        if next.kind != 7 && next.flags & WALK == 0 {
            length = (f64::from(length) + horizontal(&nodes[i], next)) as f32;
        } else if let Some(first) = start {
            match length.partial_cmp(&minimum) {
                Some(Ordering::Less) => walking(&mut nodes[first..=i + 1]),
                Some(Ordering::Greater) => {}
                // Equal and unordered lengths carry over to the next group.
                _ => continue,
            }
            length = 0.;
            start = None;
        }
    }
}

/// Keep the walking end of an exit at the same position as the first
/// eligible stroller node. Allocate a replacement only if a copy is needed.
fn split_exits(nodes: &mut Vec<PlanNode>) {
    let mut leaving = false;
    let mut copied = 0;
    let mut result = Vec::new();
    for index in 1..nodes.len() {
        let current = &nodes[index - 1];
        let next = &nodes[index];
        leaving &= current.flags & WALK != 0;
        if leaving && next.flags & WALK == 0 {
            if matches!(next.kind, 0 | 10) {
                if copied == 0 {
                    result.reserve(nodes.len() + 1);
                }
                result.extend_from_slice(&nodes[copied..index]);
                result.push(PlanNode {
                    flags: current.flags,
                    ..*next
                });
                copied = index;
            }
            leaving = false;
        }
        leaving |= next.kind == 3;
    }
    if copied != 0 {
        result.extend_from_slice(&nodes[copied..]);
        *nodes = result;
    }
}

fn walking_tail(nodes: &mut Vec<PlanNode>) {
    const TAIL: f32 = 1.25;
    let mut distance = 0.;
    for end in (1..nodes.len()).rev() {
        let next = &nodes[end];
        if next.kind == 3 {
            break;
        }
        let earlier = &nodes[end - 1];
        let vector: [f32; 3] = std::array::from_fn(|i| earlier.position[i] - next.position[i]);
        let [x, y, z] = vector.map(f64::from);
        let length = (x * x + z * z + y * y).sqrt();
        let sum = distance + length as f32;
        if sum.partial_cmp(&TAIL) != Some(Ordering::Greater) {
            distance = sum;
            continue;
        }
        let remaining = TAIL - distance;
        if length as f32 > remaining {
            let mut boundary = *earlier;
            let inverse = length.recip() as f32;
            boundary.position =
                std::array::from_fn(|i| next.position[i] + vector[i] * inverse * remaining);
            if boundary.kind == 3 {
                boundary.kind = next.kind;
            }
            nodes.insert(end, boundary);
        }
        let last = nodes.len() - 1;
        walking(&mut nodes[end..last]);
        break;
    }
}

pub(super) fn finish(
    world: &impl StrollerWorld,
    nodes: &mut Vec<PlanNode>,
    flags: u32,
    goal: &GoalRecord,
) -> Result<bool, Unsupported> {
    let last = nodes.len().checked_sub(1).ok_or(Unsupported)?;
    let (minimum, maximum) = world.stroller_limits()?;
    check_inclines(world, nodes, maximum)?;
    let mut using_stroller = flags & BEGIN_AS_STROLLER != 0;
    let mut i = 0;
    while i < last {
        if nodes[i + 1].flags & WALK != 0 {
            using_stroller = false;
        } else if !using_stroller {
            i = mark_turn(nodes, i, goal.facing, true);
            using_stroller = true;
            continue;
        }
        i += 1;
    }
    check_lengths(nodes, minimum);
    split_exits(nodes);
    if flags & END_AS_STROLLER == 0 {
        walking_tail(nodes);
    }
    Ok(true)
}

#[cfg(test)]
mod tests;
