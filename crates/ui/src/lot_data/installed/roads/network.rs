//! Street data used by the lot viewer. Version 7 carries one flat material
//! table, while version 13 assigns a numbered texture set to each object.

use anyhow::{bail, ensure, Context, Result};
use glam::Vec2;
use oh_dbpf::Tgi;
use oh_formats::{
    lot::world_roads::{self as legacy, Curve},
    world_roads,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Textures {
    pub asphalt: Tgi,
    pub sidewalk: Tgi,
    pub markings: Tgi,
}

pub(super) struct Network {
    pub roads: Vec<(Curve, u16)>,
    pub nodes: Vec<(Vec2, u16)>,
    pub sets: Vec<Textures>,
}

impl Network {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let &version = bytes
            .first_chunk()
            .context("truncated world roads header")?;
        match u16::from_le_bytes(version) {
            7 => Self::legacy(legacy::parse(bytes)?),
            13 => Self::current(world_roads::parse(bytes)?),
            version => bail!("unsupported world roads version {version}"),
        }
    }

    fn legacy(network: legacy::Roads) -> Result<Self> {
        let [asphalt, sidewalk, _, _, markings, ..] = network.materials.as_slice() else {
            bail!("world roads lack the asphalt, sidewalk and marking textures");
        };
        Ok(Self {
            roads: network.roads.into_iter().map(|curve| (curve, 1)).collect(),
            nodes: network.nodes[..network.road_nodes]
                .iter()
                .map(|node| (Vec2::from_array(node.position), 1))
                .collect(),
            sets: vec![Textures {
                asphalt: asphalt.texture,
                sidewalk: sidewalk.texture,
                markings: markings.texture,
            }],
        })
    }

    fn current(network: world_roads::WorldRoads) -> Result<Self> {
        let mut roads = Vec::with_capacity(network.roads.len());
        for spline in network.roads {
            ensure!(
                spline.points.iter().flatten().all(|v| v.is_finite()),
                "invalid world road coordinate"
            );
            roads.push((
                Curve {
                    points: spline.points,
                },
                spline.texture_set,
            ));
        }
        let mut nodes = Vec::with_capacity(network.road_intersections.len());
        for node in network.road_intersections {
            let position = Vec2::from_array(node.position);
            ensure!(position.is_finite(), "invalid world road intersection");
            nodes.push((position, node.texture_set));
        }
        let primary = |layer: &world_roads::TextureLayer| {
            let (type_id, group, instance) = layer.textures[0];
            Tgi {
                type_id,
                group,
                instance,
            }
        };
        let mut sets = Vec::with_capacity(network.texture_sets.len());
        for set in network.texture_sets {
            let [asphalt, sidewalk, _, _, markings, ..] = set.layers.as_slice() else {
                bail!("world road texture set lacks surface layers");
            };
            sets.push(Textures {
                asphalt: primary(asphalt),
                sidewalk: primary(sidewalk),
                markings: primary(markings),
            });
        }
        Ok(Self { roads, nodes, sets })
    }

    /// Numbered sets start at one. Do not borrow a neighbouring set for a
    /// missing or unnumbered material on a visible street.
    pub fn textures(&self, id: u16) -> Result<Textures> {
        id.checked_sub(1)
            .and_then(|index| self.sets.get(usize::from(index)))
            .copied()
            .with_context(|| format!("missing world road texture set {id}"))
    }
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
        assert_eq!(net.nodes, [(Vec2::ZERO, 1)]);
        assert_eq!(net.roads[0].1, 2);
        assert_eq!(net.roads[0].0.points[3], [12., 0.]);
        assert_eq!(net.textures(1)?.asphalt.instance, 1 << 32);
        let second = net.textures(2)?;
        assert_eq!(second.sidewalk.group, 7);
        assert_eq!(second.sidewalk.instance, (2 << 32) | 1);
        assert_eq!(second.markings.instance, (2 << 32) | 4);
        assert!(net.textures(0).is_err());
        assert!(net.textures(3).is_err());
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
}
