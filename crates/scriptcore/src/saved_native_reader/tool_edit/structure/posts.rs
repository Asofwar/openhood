//! Fence posts after an edit of the walls. They stand on grid points in a table
//! of their own, so the edges alone do not say where a post is.

use std::sync::Once;

use super::{bytes, ensure, lot, BTreeMap, BTreeSet, Context, Result, Tgi, Workspace};
use oh_formats::{
    lot::fence_posts::{self, Post},
    objd::build,
};

type Point = (i32, [i32; 2]);

/// What meets in a grid point: the way to the other end and the fence preset
/// of each edge, or none for a wall.
type Joint = Vec<([i32; 2], Option<u16>)>;

fn joints(graph: &lot::Walls, preset: impl Fn(u32) -> Option<u16>) -> BTreeMap<Point, Joint> {
    let mut joints: BTreeMap<_, Joint> = BTreeMap::new();
    for edge in &graph.edges {
        let ends = edge.vertices.map(|id| &graph.vertices[&id]);
        let [a, b] = ends.map(|vertex| vertex.position.map(|n| n.round() as i32));
        let fence = preset(edge.id);
        for (floor, from, to) in [(ends[0].floor, a, b), (ends[1].floor, b, a)] {
            let way = [to[0] - from[0], to[1] - from[1]];
            joints.entry((floor, from)).or_default().push((way, fence));
        }
    }
    joints
}

/// The preset whose post a joint needs. A fence has posts at its ends, corners
/// and junctions, and `every` says whether it has them along a straight run too.
fn needed(joint: &Joint, every: &mut impl FnMut(u16) -> Result<bool>) -> Result<Option<u16>> {
    let Some(preset) = joint.iter().find_map(|(_, fence)| *fence) else {
        return Ok(None);
    };
    let straight = matches!(&joint[..], [(a, first), (b, second)]
        if first == second && *a == b.map(|n| -n));
    Ok((!straight || every(preset)?).then_some(preset))
}

/// Takes the posts away from the `touched` points that no fence reaches any
/// more and adds the missing ones. Other posts stay where the lot has them.
fn update(
    posts: &mut Vec<Post>,
    joints: &BTreeMap<Point, Joint>,
    touched: &BTreeSet<Point>,
    placed: &BTreeMap<Point, u16>,
    mut every: impl FnMut(u16) -> Result<bool>,
) -> Result<()> {
    let point = |post: &Post| (post.floor, post.position.map(|n| n.round() as i32));
    let fenced = |at: &Point| {
        let joint = joints.get(at);
        joint.is_some_and(|joint| joint.iter().any(|(_, fence)| fence.is_some()))
    };
    posts.retain(|post| {
        let at = point(post);
        !placed.contains_key(&at) && (!touched.contains(&at) || fenced(&at))
    });
    let standing: BTreeSet<_> = posts.iter().map(point).collect();
    let mut add = placed.clone();
    for at in touched.iter().filter(|at| !standing.contains(at)) {
        if let Some(joint) = joints.get(at) {
            if let Some(preset) = needed(joint, &mut every)? {
                add.entry(*at).or_insert(preset);
            }
        }
    }
    posts.extend(add.into_iter().map(|((floor, position), preset)| Post {
        floor,
        position: position.map(|n| n as f32),
        preset,
        // The materials of the model itself.
        finish: 0,
    }));
    Ok(())
}

/// The saved posts, or none when the table cannot be read. Such a table stays as
/// it is, and the edit of the walls goes on without it.
fn stored(raw: Option<&[u8]>) -> Option<Vec<Post>> {
    static REPORT: Once = Once::new();
    let Some(raw) = raw else {
        return Some(Vec::new());
    };
    fence_posts::parse(raw)
        .map_err(|error| {
            REPORT.call_once(|| {
                eprintln!("FENCE_POSTS_UNREADABLE The posts of an edited lot stay. {error}");
            });
        })
        .ok()
}

impl Workspace {
    pub(super) fn finish_posts(
        &mut self,
        graph: &lot::Walls,
        attributes: &BTreeMap<u32, lot::WallEdgeAttributes>,
    ) -> Result<()> {
        let key = self.key(fence_posts::TYPE, 0);
        let raw = bytes(&self.package, key)?;
        let placed_posts = std::mem::take(&mut self.posts);
        let Some(mut posts) = stored(raw.as_deref()) else {
            return Ok(());
        };
        let before = posts.clone();
        let mut placed = BTreeMap::new();
        for (floor, at, product) in placed_posts {
            ensure!(product.type_id == build::FENCE, "a post of no fence");
            placed.insert((floor, at), self.ordinal(product)?);
        }
        let products: BTreeMap<_, _> = self.keys.iter().map(|(key, id)| (*id, *key)).collect();
        let joints = joints(graph, |edge| {
            let preset = attributes.get(&edge)?.metadata;
            (products.get(&preset)?.type_id == build::FENCE).then_some(preset)
        });
        let touched = self.walls.iter().flat_map(|wall| {
            let ends = if wall.a == wall.b {
                None
            } else {
                Some([wall.a, wall.b])
            };
            ends.into_iter().flatten().map(|at| (wall.floor, at))
        });
        let touched = touched.collect();
        // Stock fences have posts on every point or on no point of a straight run.
        update(&mut posts, &joints, &touched, &placed, |preset| {
            let product: &Tgi = products.get(&preset).context("missing fence preset")?;
            let data = crate::object_factory::catalog_resource(*product)?;
            let data = data.context("missing fence preset")?;
            Ok(build::fence_models(&data)?.0.post_spacing != 0)
        })?;
        if posts != before {
            self.streams.insert(key, fence_posts::encode(&posts));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DENSE: u16 = 7;
    const SPARSE: u16 = 8;
    const WALL: u16 = 9;

    fn graph(edges: &[([i32; 2], [i32; 2], u16)]) -> BTreeMap<Point, Joint> {
        let mut graph = lot::Walls {
            grid_size: [20, 20],
            kind: 0,
            vertices: BTreeMap::new(),
            labels: vec![0],
            edges: Vec::new(),
        };
        let mut kinds = BTreeMap::new();
        let vertex = |[x, z]: [i32; 2]| (x * 100 + z) as u32;
        for (index, &(a, b, kind)) in edges.iter().enumerate() {
            for at in [a, b] {
                let position = at.map(|n| n as f32);
                (graph.vertices).insert(vertex(at), lot::WallVertex { position, floor: 0 });
            }
            kinds.insert(index as u32, kind);
            graph.edges.push(lot::WallEdge {
                id: index as u32,
                vertices: [vertex(a), vertex(b)],
                labels: [0; 2],
            });
        }
        joints(&graph, |edge| {
            Some(kinds[&edge]).filter(|&kind| kind != WALL)
        })
    }

    fn after(
        posts: &[[i32; 2]],
        joints: &BTreeMap<Point, Joint>,
        touched: &[[i32; 2]],
    ) -> Vec<Post> {
        let mut posts: Vec<_> = posts
            .iter()
            .map(|at| Post {
                floor: 0,
                position: at.map(|n| n as f32),
                preset: DENSE,
                finish: 3,
            })
            .collect();
        let touched = touched.iter().map(|&at| (0, at)).collect();
        update(&mut posts, joints, &touched, &BTreeMap::new(), |preset| {
            Ok(preset == DENSE)
        })
        .unwrap();
        posts
    }

    fn points(posts: &[Post]) -> Vec<[f32; 2]> {
        posts.iter().map(|post| post.position).collect()
    }

    #[test]
    fn a_new_fence_gets_posts_at_its_ends_and_corners_and_some_all_along() {
        let run = |kind| {
            graph(&[
                ([1, 1], [2, 1], kind),
                ([2, 1], [3, 1], kind),
                ([3, 1], [3, 2], kind),
            ])
        };
        let all = [[1, 1], [2, 1], [3, 1], [3, 2]];
        assert_eq!(
            points(&after(&[], &run(DENSE), &all)),
            [[1., 1.], [2., 1.], [3., 1.], [3., 2.]]
        );
        let sparse = after(&[], &run(SPARSE), &all);
        assert_eq!(points(&sparse), [[1., 1.], [3., 1.], [3., 2.]]);
        assert!(sparse.iter().all(|p| (p.preset, p.finish) == (SPARSE, 0)));
        // A wall that meets the middle of a fence gets a post there.
        let met = graph(&[
            ([1, 1], [2, 1], SPARSE),
            ([2, 1], [3, 1], SPARSE),
            ([2, 1], [2, 2], WALL),
        ]);
        assert_eq!(points(&after(&[], &met, &[[2, 1], [2, 2]])), [[2., 1.]]);
    }

    #[test]
    fn a_removed_fence_takes_only_its_own_posts_along() {
        // The edge from (1, 1) to (2, 1) is gone; (9, 9) is a column on its own.
        let left = graph(&[([2, 1], [3, 1], DENSE)]);
        let posts = after(&[[1, 1], [2, 1], [3, 1], [9, 9]], &left, &[[1, 1], [2, 1]]);
        assert_eq!(points(&posts), [[2., 1.], [3., 1.], [9., 9.]]);
        assert!(posts.iter().all(|post| post.finish == 3));
    }

    #[test]
    fn an_unreadable_table_leaves_the_posts_alone() {
        assert_eq!(stored(None), Some(Vec::new()));
        let one = after(&[[1, 1]], &BTreeMap::new(), &[]);
        assert_eq!(stored(Some(&fence_posts::encode(&one))), Some(one));
        let version_three = [3_u32, 0].map(u32::to_le_bytes).concat();
        for damaged in [&version_three[..], &[2, 0, 0], &[]] {
            assert_eq!(stored(Some(damaged)), None, "{damaged:?}");
        }
    }

    #[test]
    fn a_post_placed_on_its_own_replaces_the_one_there() {
        let mut posts = vec![Post {
            floor: 0,
            position: [4., 4.],
            preset: DENSE,
            finish: 3,
        }];
        let placed = BTreeMap::from([((0, [4, 4]), SPARSE), ((1, [4, 4]), SPARSE)]);
        let touched = BTreeSet::new();
        update(&mut posts, &BTreeMap::new(), &touched, &placed, |_| {
            Ok(false)
        })
        .unwrap();
        let found: Vec<_> = posts
            .iter()
            .map(|p| (p.floor, p.preset, p.finish))
            .collect();
        assert_eq!(found, [(0, SPARSE, 0), (1, SPARSE, 0)]);
        assert_eq!(
            fence_posts::parse(&fence_posts::encode(&posts)).unwrap(),
            posts
        );
    }
}
