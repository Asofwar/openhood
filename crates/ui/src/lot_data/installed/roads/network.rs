//! Street data used by the lot viewer. Version 13 assigns a numbered texture
//! set to each object. Set 0 is the road of the base game, which the game knows
//! by itself, and the only one of version 7.

use std::f32::consts::FRAC_PI_2;

use anyhow::{bail, ensure, Context, Result};
use glam::Vec2;
use oh_dbpf::Tgi;
use oh_formats::{lot::world_roads::Curve, world_roads};

use super::{direction, JUNCTION_REACH};

/// An unlinked road whose centreline stays this close to linked roads lies on
/// them. The only one in the installed worlds (Sunset Valley) is 1 m aside.
/// Any limit from 1.1 m to 4 m gives the same roads.
const COVERED: f32 = 2.;
/// Sine of the largest angle between two roads that run along each other.
const ALONG: f32 = 0.35;
/// Metres between the points of a centreline that are compared.
const COVER_STEP: f32 = 1.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Textures {
    pub asphalt: Tgi,
    pub sidewalk: Tgi,
    pub corner: Tgi,
    pub crossing: Tgi,
    pub markings: Tgi,
}

const BASE_GAME: Textures = {
    const fn image(instance: u64) -> Tgi {
        Tgi {
            type_id: oh_formats::types::DDS,
            group: 0,
            instance,
        }
    }
    Textures {
        asphalt: image(0x78A5_C93F_C007_FCD8),
        sidewalk: image(0x737D_FF3D_A3AD_FE19),
        corner: image(0xC7F0_F2E7_BA6C_9FA8),
        crossing: image(0x12FD_C40E_2798_C4A9),
        markings: image(0x1A13_BEF8_8A9F_C51B),
    }
};

/// A road intersection: a square whose four sides may each take a road.
#[derive(Clone, Copy, Debug)]
pub(super) struct Node {
    pub centre: Vec2,
    pub set: u16,
    /// Turns the square clockwise as seen on the X/Z plane, in radians.
    pub angle: f32,
    /// The sides that a road is linked to, a quarter turn apart.
    pub linked: [bool; 4],
}

impl Node {
    /// Direction from the centre to a side.
    pub fn side(&self, side: usize) -> Vec2 {
        Vec2::from_angle(side as f32 * FRAC_PI_2 - self.angle)
    }
}

pub(super) struct Network {
    pub roads: Vec<(Curve, u16)>,
    pub nodes: Vec<Node>,
    pub sets: Vec<Textures>,
}

impl Network {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let &version = bytes
            .first_chunk()
            .context("truncated world roads header")?;
        match u16::from_le_bytes(version) {
            7 | 13 => Self::new(world_roads::parse(bytes)?),
            version => bail!("unsupported world roads version {version}"),
        }
    }

    fn new(network: world_roads::WorldRoads) -> Result<Self> {
        // The sets of the file come with version 12.
        let set = |id| if network.version < 12 { 0 } else { id };
        let mut roads = Vec::with_capacity(network.roads.len());
        let mut linked = Vec::with_capacity(network.roads.len());
        for spline in network.roads {
            ensure!(
                spline.points.iter().flatten().all(|v| v.is_finite()),
                "invalid world road coordinate"
            );
            roads.push((
                Curve {
                    points: spline.points,
                },
                set(spline.texture_set),
            ));
            linked.push(!spline.links.is_empty());
        }
        let mut nodes = Vec::with_capacity(network.road_intersections.len());
        for node in network.road_intersections {
            let centre = Vec2::from_array(node.position);
            ensure!(centre.is_finite(), "invalid world road intersection");
            let linked = std::array::from_fn(|side| {
                node.angle.is_finite()
                    && node.links.iter().any(|link| usize::from(link.slot) == side)
            });
            nodes.push(Node {
                centre,
                set: set(node.texture_set),
                angle: if node.angle.is_finite() {
                    node.angle
                } else {
                    0.
                },
                linked,
            });
        }
        let primary = |layer: &world_roads::TextureLayer| {
            let (type_id, group, instance) = layer.textures[0];
            Tgi {
                type_id,
                group,
                instance,
            }
        };
        let mut sets = vec![BASE_GAME];
        for set in network.texture_sets {
            let [asphalt, sidewalk, corner, crossing, markings, ..] = set.layers.as_slice() else {
                bail!("world road texture set lacks surface layers");
            };
            sets.push(Textures {
                asphalt: primary(asphalt),
                sidewalk: primary(sidewalk),
                corner: primary(corner),
                crossing: primary(crossing),
                markings: primary(markings),
            });
        }
        let roads = without_strays(roads, &linked, &nodes);
        // A node without roads must not stop the streets when its set does not exist.
        nodes.retain(|node| node.linked.contains(&true) || usize::from(node.set) < sets.len());
        Ok(Self { roads, nodes, sets })
    }

    /// The sets of the file are numbered from one. Do not borrow a neighbouring
    /// set for a missing one on a visible street.
    pub fn textures(&self, id: u16) -> Result<Textures> {
        self.sets
            .get(usize::from(id))
            .copied()
            .with_context(|| format!("missing world road texture set {id}"))
    }
}

/// Leaves out the unlinked roads that lie on linked ones over their whole
/// length: the world's own painted map does not show them, and two surfaces at
/// one height tear each other's markings. Other unlinked roads are streets.
fn without_strays(roads: Vec<(Curve, u16)>, linked: &[bool], nodes: &[Node]) -> Vec<(Curve, u16)> {
    let network: Vec<Vec<Vec2>> = (roads.iter().zip(linked))
        .filter(|(_, linked)| **linked)
        .map(|((curve, _), _)| centreline(curve).map(|(point, _)| point).collect())
        .collect();
    let stray = |curve: &Curve| {
        let mut on_a_road = false;
        centreline(curve).all(|(point, along)| {
            let covered = network.iter().any(|road| runs_along(road, point, along));
            on_a_road |= covered;
            covered || (nodes.iter()).any(|node| node.centre.distance(point) < JUNCTION_REACH)
        }) && on_a_road
    };
    let keep: Vec<bool> = (roads.iter().zip(linked))
        .map(|((curve, _), linked)| *linked || !stray(curve))
        .collect();
    (roads.into_iter().zip(keep))
        .filter_map(|(road, keep)| keep.then_some(road))
        .collect()
}

/// Points of the centreline with its direction there, both ends included.
fn centreline(curve: &Curve) -> impl Iterator<Item = (Vec2, Vec2)> + '_ {
    let control: f32 = (curve.points.windows(2))
        .map(|pair| Vec2::from_array(pair[0]).distance(Vec2::from_array(pair[1])))
        .sum();
    let steps = (control / COVER_STEP).ceil().max(1.) as usize;
    (0..=steps).map(move |step| {
        let t = step as f32 / steps as f32;
        (Vec2::from_array(curve.point(t)), direction(curve, t))
    })
}

/// Whether the road passes `point` within [`COVERED`] in the direction `along` or back.
fn runs_along(road: &[Vec2], point: Vec2, along: Vec2) -> bool {
    road.windows(2).any(|pair| {
        let [from, to] = [pair[0], pair[1]];
        let run = to - from;
        let length = run.length();
        if length <= 1e-3 || run.perp_dot(along).abs() > ALONG * length {
            return false;
        }
        let t = ((point - from).dot(run) / (length * length)).clamp(0., 1.);
        point.distance(from + run * t) <= COVERED
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let mut bytes = Vec::new();
        for count in [13u16, 0, 1, 0, 1, 0, 0] {
            bytes.extend(count.to_le_bytes());
        }
        bytes.extend([0; 12]);
        bytes.extend(1u16.to_le_bytes());
        bytes.extend([0; 3]);
        for v in [6f32, 0., 8., 0., 10., 0., 12., 0.] {
            bytes.extend(v.to_le_bytes());
        }
        bytes.extend(2u16.to_le_bytes());
        bytes.extend([0; 4]);
        bytes.extend(2u16.to_le_bytes());
        for id in [1u64, 2] {
            bytes.extend(0u32.to_le_bytes());
            for layer in 0..7 {
                bytes.extend(oh_formats::types::DDS.to_le_bytes());
                bytes.extend(7u32.to_le_bytes());
                bytes.extend((id << 32 | layer).to_le_bytes());
                bytes.extend([0; 16]);
                bytes.extend([0; 8]);
                bytes.extend([0; 8]);
            }
        }
        bytes
    }

    #[test]
    fn v13_preserves_object_sets_and_primary_texture_keys() -> Result<()> {
        let net = Network::read(&sample())?;
        let nodes: Vec<_> = (net.nodes.iter())
            .map(|node| (node.centre, node.set))
            .collect();
        assert_eq!(nodes, [(Vec2::ZERO, 1)]);
        assert_eq!(net.roads[0].1, 2);
        assert_eq!(net.roads[0].0.points[3], [12., 0.]);
        assert_eq!(net.textures(1)?.asphalt.instance, 1 << 32);
        let second = net.textures(2)?;
        assert_eq!(second.sidewalk.group, 7);
        assert_eq!(second.sidewalk.instance, (2 << 32) | 1);
        assert_eq!(second.corner.instance, (2 << 32) | 2);
        assert_eq!(second.markings.instance, (2 << 32) | 4);
        // Barnacle Bay has no sets at all, and Bridgeport roads of set 0.
        assert_eq!(net.textures(0)?, BASE_GAME);
        assert!(net.textures(3).is_err());
        Ok(())
    }

    #[test]
    fn a_node_without_roads_and_without_a_set_is_left_out() -> Result<()> {
        let mut bytes = sample();
        bytes[26..28].copy_from_slice(&3u16.to_le_bytes());
        let net = Network::read(&bytes)?;
        assert!(net.nodes.is_empty());
        assert_eq!(net.roads.len(), 1);
        Ok(())
    }

    #[test]
    fn rejects_bad_header_coordinate_and_truncated_set() {
        let mut bytes = sample();
        assert!(Network::read(&bytes[..1]).is_err());
        assert!(Network::read(&bytes[..bytes.len() - 1]).is_err());
        bytes[14..18].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(Network::read(&bytes).is_err());
        bytes[14..18].fill(0);
        bytes[31..35].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(Network::read(&bytes).is_err());
    }

    fn straight(from: [f32; 2], to: [f32; 2], links: usize) -> world_roads::Spline {
        let [a, b] = [Vec2::from_array(from), Vec2::from_array(to)];
        let link = world_roads::Link {
            slot: 0,
            object: 1,
            other_slot: 0,
        };
        world_roads::Spline {
            points: [a, a.lerp(b, 1. / 3.), a.lerp(b, 2. / 3.), b].map(|point| point.to_array()),
            texture_set: 0,
            flag: false,
            flag_b: false,
            flag_c: false,
            links: vec![link; links],
        }
    }

    /// The first points of the roads that are drawn beside two linked roads
    /// that meet at a node at (50, 0).
    fn drawn(unlinked: world_roads::Spline) -> Result<Vec<[f32; 2]>> {
        let node = world_roads::Intersection {
            position: [50., 0.],
            angle: 0.,
            texture_set: 0,
            flag: false,
            flag_b: false,
            links: Vec::new(),
        };
        let network = Network::new(world_roads::WorldRoads {
            version: 7,
            road_intersections: vec![node],
            roads: vec![
                unlinked,
                straight([0., 0.], [44., 0.], 1),
                straight([56., 0.], [100., 0.], 1),
            ],
            ..Default::default()
        })?;
        Ok((network.roads.iter())
            .map(|(road, _)| road.points[0])
            .collect())
    }

    #[test]
    fn an_unlinked_road_on_top_of_the_linked_ones_is_not_drawn() -> Result<()> {
        // One metre aside and over the node, as in Sunset Valley.
        let network = [[0., 0.], [56., 0.]];
        assert_eq!(drawn(straight([1., 1.], [99., 1.], 0))?, network);
        assert_eq!(drawn(straight([99., 1.], [1., 1.], 0))?, network);
        Ok(())
    }

    #[test]
    fn unlinked_streets_and_linked_roads_stay() -> Result<()> {
        for road in [
            // Beside the others, longer than they are, across them, linked.
            straight([1., 9.], [99., 9.], 0),
            straight([1., 1.], [130., 1.], 0),
            straight([20., -1.5], [20., 1.5], 0),
            straight([1., 1.], [99., 1.], 1),
        ] {
            let first = road.points[0];
            assert_eq!(drawn(road)?, [first, [0., 0.], [56., 0.]]);
        }
        Ok(())
    }

    /// The numbers of the unlinked roads that are not drawn, in all installed worlds.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR"]
    fn installed_worlds_have_one_stray_road() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let root = std::path::PathBuf::from(root);
        let mut strays = Vec::new();
        let mut worlds = 0;
        let packs = (1..=11).map(|pack| root.join(format!("EP{pack}")));
        for pack in packs.chain([root.clone()]) {
            let Ok(files) = std::fs::read_dir(pack.join("GameData/Shared/NonPackaged/Worlds"))
            else {
                continue;
            };
            for file in files {
                let path = file?.path();
                if path.extension() != Some("world".as_ref()) {
                    continue;
                }
                let package = oh_dbpf::Package::open(&path)?;
                let key = Tgi {
                    type_id: oh_formats::types::WORLD_ROADS,
                    group: 0,
                    instance: 1,
                };
                let Some(entry) = package.entries().iter().find(|entry| entry.tgi == key) else {
                    continue;
                };
                let bytes = package.read(entry)?;
                let all = world_roads::parse(&bytes)?.roads;
                let drawn = Network::read(&bytes)?.roads;
                worlds += 1;
                let name = path.file_stem().context("world name")?.to_owned();
                // One spline of Moonlight Falls has no length and draws nothing.
                let long = |road: &world_roads::Spline| {
                    let [from, .., to] = road.points.map(Vec2::from_array);
                    from.distance(to) > 1e-2
                };
                for road in all.into_iter().filter(long) {
                    if !drawn.iter().any(|(curve, _)| curve.points == road.points) {
                        strays.push((name.clone(), road.points[0].map(f32::round)));
                    }
                }
            }
        }
        println!("{worlds} worlds with roads");
        assert_eq!(strays, [("Sunset Valley".into(), [1197., 1647.])]);
        Ok(())
    }
}
