//! Half-meter margins on either side of a pond crossing.

use super::water::{along, boundary, place, point, pond_kind, squared, xz, WaterWorld, POND};
use super::{PlanNode, Unsupported};

const SHORE: u16 = 0x400;
const MARGIN: f32 = 0.5;

fn surface(
    world: &impl WaterWorld,
    node: PlanNode,
    pos: [f32; 2],
) -> Result<PlanNode, Unsupported> {
    let (height, _) = world.water_surface(point(pos, 0), false, true)?;
    Ok(place(node, pos, height))
}

fn mark_shore(node: &mut PlanNode) {
    node.flags = (node.flags & !POND) | SHORE;
}

fn leave(
    world: &impl WaterWorld,
    path: &mut Vec<PlanNode>,
    mut from: [f32; 2],
) -> Result<f32, Unsupported> {
    let mut remaining = MARGIN;
    for i in (0..path.len()).rev() {
        let node = &mut path[i];
        if node.flags & POND == 0 {
            return Ok(0.0);
        }
        let to = xz(*node);
        let distance = squared(from, to).sqrt();
        if remaining <= distance {
            let mut inserted = surface(world, *node, along(from, to, remaining / distance))?;
            mark_shore(&mut inserted);
            path.insert(i + 1, inserted);
            return Ok(0.0);
        }
        mark_shore(node);
        remaining -= distance;
        from = to;
    }
    Ok(remaining)
}

pub(super) fn process(
    world: &impl WaterWorld,
    nodes: &mut Vec<PlanNode>,
) -> Result<bool, Unsupported> {
    let mut path = Vec::with_capacity(nodes.len());
    let mut previous = 0;
    let mut remaining = 0.0;
    for (i, mut node) in nodes.iter().copied().enumerate() {
        node.flags |= pond_kind(world, point(xz(node), node.level))?;
        if i != 0 && (node.flags ^ previous) & POND != 0 {
            // Original endpoints supply metadata even when an earlier pass
            // has marked the preceding output point as part of the shore.
            let source = nodes[i - 1];
            let mut from = xz(source);
            let to = xz(node);
            if previous & POND != 0 || previous == 0 {
                [from, _] = boundary(from, to, |q| {
                    Ok(pond_kind(world, point(q, node.level))? == previous)
                })?;
                let mut edge = surface(world, source, from)?;
                edge.flags |= previous;
                path.push(edge);
                remaining = MARGIN;
            }
            if previous & POND != 0 {
                remaining = leave(world, &mut path, from)?;
            } else {
                let distance = squared(from, to).sqrt();
                if remaining > distance {
                    mark_shore(&mut node);
                    remaining -= distance;
                } else if remaining > 0.0 {
                    path.push(surface(
                        world,
                        source,
                        along(from, to, remaining / distance),
                    )?);
                    node.flags = (node.flags & !SHORE) | POND;
                    remaining = 0.0;
                }
            }
        }
        previous = node.flags & (POND | SHORE);
        path.push(node);
    }
    *nodes = path;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::super::water::cases::{node, Coast};
    use super::*;

    fn coast() -> Coast {
        Coast {
            local: |p| Some(p.x >= 1.0),
            ..Coast::default()
        }
    }

    fn path(nodes: &[PlanNode]) -> Vec<(f32, u16)> {
        nodes.iter().map(|n| (n.position[0], n.flags)).collect()
    }

    #[test]
    fn entering_consumes_the_margin_across_multiple_vertices() {
        let mut nodes = vec![node(0.0, 0), node(1.0, 0), node(1.125, 4), node(2.0, 2)];
        nodes[2].object = 42;
        assert_eq!(process(&coast(), &mut nodes), Ok(true));
        assert_eq!(
            path(&nodes),
            [
                (0.0, 0),
                (0.9921875, 0),
                (1.0, 0x400),
                (1.125, 0x404),
                (1.4921875, 4),
                (2.0, POND | 2)
            ]
        );
        assert_eq!(nodes[4].object, 42);
        assert_eq!(nodes[4].position[1], 7.0);
        assert_eq!(nodes[5].position[1], 9.0);
    }

    #[test]
    fn leaving_walks_the_output_backwards_and_keeps_the_boundary_copy() {
        let mut nodes = vec![node(2.0, 1), node(1.125, 2), node(1.0, 0), node(0.0, 0)];
        assert_eq!(process(&coast(), &mut nodes), Ok(true));
        assert_eq!(
            path(&nodes),
            [
                (2.0, POND | 1),
                (1.5, 0x401),
                (1.125, 0x402),
                (1.0, 0x400),
                (1.0, 0x400),
                (0.0, 0)
            ]
        );
        assert_eq!(nodes[3].position[1], 9.0);
        assert_eq!(nodes[4].position[1], 7.0);
    }

    #[test]
    fn an_exact_margin_inserts_even_at_the_original_position() {
        let mut nodes = vec![node(1.5, 4), node(1.0, 4), node(0.0, 0)];
        process(&coast(), &mut nodes).unwrap();
        assert_eq!(path(&nodes)[..2], [(1.5, 0x204), (1.5, 0x404)]);
    }
}
