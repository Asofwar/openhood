//! Road and walkway centrelines with their surface textures, as stored in version-7 worlds.

use oh_dbpf::Tgi;

use super::{Error, Reader};

const VERSION: u32 = 7;
const NODE_PREFIX_BYTES: usize = 22;
const CURVE_PREFIX_BYTES: usize = 40;
const LINK_BYTES: usize = 4;
const MATERIAL_BYTES: usize = 2 + 16 + 16 + 8;
const EMPTY: Tgi = Tgi {
    type_id: 0,
    group: 0,
    instance: 0,
};

/// The road network of one world in world XZ metres.
#[derive(Debug)]
pub struct Roads {
    /// Junction and end points, road nodes first.
    pub nodes: Vec<Node>,
    /// Number of leading `nodes` that belong to the road network.
    pub road_nodes: usize,
    /// Road centrelines, in stored order.
    pub roads: Vec<Curve>,
    /// Walkway centrelines, in stored order.
    pub walkways: Vec<Curve>,
    /// Surface textures in stored order.
    pub materials: Vec<Material>,
}

/// One stored network point.
#[derive(Debug, Clone, Copy)]
pub struct Node {
    pub position: [f32; 2],
    /// Number of stored links; their targets are not interpreted.
    pub links: usize,
}

/// One cubic Bezier centreline span: start, two handles, end.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Curve {
    pub points: [[f32; 2]; 4],
}

impl Curve {
    /// Position at `t` in `[0, 1]`.
    pub fn point(&self, t: f32) -> [f32; 2] {
        let u = 1. - t;
        let weights = [u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t];
        std::array::from_fn(|axis| {
            self.points
                .iter()
                .zip(weights)
                .map(|(point, weight)| point[axis] * weight)
                .sum()
        })
    }

    /// Unnormalized derivative at `t` in `[0, 1]`.
    pub fn tangent(&self, t: f32) -> [f32; 2] {
        let u = 1. - t;
        let [p0, p1, p2, p3] = self.points;
        std::array::from_fn(|axis| {
            3. * u * u * (p1[axis] - p0[axis])
                + 6. * u * t * (p2[axis] - p1[axis])
                + 3. * t * t * (p3[axis] - p2[axis])
        })
    }
}

/// One stored surface texture slot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Material {
    pub flags: u16,
    pub texture: Tgi,
    /// Lower-detail variant, if stored.
    pub low_detail: Option<Tgi>,
    /// Stored texture repeat values.
    pub repeat: [f32; 2],
}

/// Decodes a version-7 world roads resource, consuming it entirely.
pub fn parse(bytes: &[u8]) -> Result<Roads, Error> {
    let mut reader = Reader::new(bytes, "world roads header");
    let version = reader.word()?;
    if version != VERSION {
        return Err(Error::Version {
            kind: "world roads",
            version,
        });
    }
    let mut count =
        || -> Result<usize, Error> { Ok(usize::from(u16::from_le_bytes(reader.array()?))) };
    let (road_nodes, other_nodes, roads, walkways) = (count()?, count()?, count()?, count()?);

    let mut records = Reader::new(reader.remaining(), "world roads records");
    let nodes = (0..road_nodes + other_nodes)
        .map(|_| read_node(&mut records))
        .collect::<Result<Vec<_>, _>>()?;
    let mut curves = (0..roads + walkways)
        .map(|_| read_curve(&mut records))
        .collect::<Result<Vec<_>, _>>()?;
    let walkways = curves.split_off(roads);

    let tail = records.remaining();
    // Each slot is a u16 in a leading array plus a 40-byte texture row.
    if tail.len() % MATERIAL_BYTES != 0 {
        return Err(Error::Invalid("world roads material table"));
    }
    let count = tail.len() / MATERIAL_BYTES;
    let mut table = Reader::new(tail, "world roads material table");
    let flags = (0..count)
        .map(|_| table.array().map(u16::from_le_bytes))
        .collect::<Result<Vec<_>, _>>()?;
    let materials = flags
        .into_iter()
        .map(|flags| {
            let texture = read_tgi(&mut table)?;
            let low_detail = read_tgi(&mut table)?;
            let repeat = [finite(&mut table)?, finite(&mut table)?];
            Ok(Material {
                flags,
                texture,
                low_detail: (low_detail != EMPTY).then_some(low_detail),
                repeat,
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;

    Ok(Roads {
        nodes,
        road_nodes,
        roads: curves,
        walkways,
        materials,
    })
}

fn read_node(reader: &mut Reader<'_>) -> Result<Node, Error> {
    let position = [finite(reader)?, finite(reader)?];
    reader.skip(NODE_PREFIX_BYTES - 8)?;
    let links = usize::from(reader.array::<1>()?[0]);
    reader.skip_items(links, LINK_BYTES)?;
    Ok(Node { position, links })
}

fn read_curve(reader: &mut Reader<'_>) -> Result<Curve, Error> {
    let mut points = [[0.; 2]; 4];
    for point in &mut points {
        *point = [finite(reader)?, finite(reader)?];
    }
    reader.skip(CURVE_PREFIX_BYTES - 32)?;
    let links = usize::from(reader.array::<1>()?[0]);
    reader.skip_items(links, LINK_BYTES)?;
    Ok(Curve { points })
}

fn read_tgi(reader: &mut Reader<'_>) -> Result<Tgi, Error> {
    Ok(Tgi {
        type_id: reader.word()?,
        group: reader.word()?,
        instance: u64::from_le_bytes(reader.array()?),
    })
}

fn finite(reader: &mut Reader<'_>) -> Result<f32, Error> {
    let value = f32::from_le_bytes(reader.array()?);
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::Invalid("world roads coordinate"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_f32s(bytes: &mut Vec<u8>, values: &[f32]) {
        for value in values {
            bytes.extend(value.to_le_bytes());
        }
    }

    fn push_tgi(bytes: &mut Vec<u8>, key: Tgi) {
        bytes.extend(key.type_id.to_le_bytes());
        bytes.extend(key.group.to_le_bytes());
        bytes.extend(key.instance.to_le_bytes());
    }

    fn sample() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(7u32.to_le_bytes());
        for count in [1u16, 1, 1, 1] {
            bytes.extend(count.to_le_bytes());
        }
        for (position, links) in [([10., 20.], 2u8), ([30., 40.], 0)] {
            push_f32s(&mut bytes, &position);
            bytes.extend([0; 14]);
            bytes.push(links);
            bytes.extend(vec![0; 4 * usize::from(links)]);
        }
        for (start, links) in [(0., 1u8), (100., 0)] {
            push_f32s(
                &mut bytes,
                &[start, 0., start + 1., 0., start + 2., 0., start + 3., 0.],
            );
            bytes.extend([0; 8]);
            bytes.push(links);
            bytes.extend(vec![0; 4 * usize::from(links)]);
        }
        bytes.extend([1, 0, 0, 0]);
        let texture = Tgi {
            type_id: 0x00B2_D882,
            group: 0,
            instance: 7,
        };
        push_tgi(&mut bytes, texture);
        push_tgi(&mut bytes, EMPTY);
        push_f32s(&mut bytes, &[2., 2.]);
        push_tgi(&mut bytes, texture);
        push_tgi(
            &mut bytes,
            Tgi {
                instance: 8,
                ..texture
            },
        );
        push_f32s(&mut bytes, &[8., 0.625]);
        bytes
    }

    #[test]
    fn splits_roads_from_walkways_and_reads_the_material_table() -> Result<(), Error> {
        let roads = parse(&sample())?;
        assert_eq!(roads.road_nodes, 1);
        assert_eq!(roads.nodes.len(), 2);
        assert_eq!(roads.nodes[0].position, [10., 20.]);
        assert_eq!(roads.nodes[0].links, 2);
        assert_eq!(roads.roads.len(), 1);
        assert_eq!(roads.walkways[0].points[0], [100., 0.]);
        assert_eq!(roads.materials.len(), 2);
        assert_eq!(roads.materials[0].flags, 1);
        assert_eq!(roads.materials[0].low_detail, None);
        assert_eq!(
            roads.materials[1].low_detail.map(|key| key.instance),
            Some(8)
        );
        assert_eq!(roads.materials[1].repeat, [8., 0.625]);
        Ok(())
    }

    #[test]
    fn rejects_other_versions_and_partial_material_rows() {
        let mut bytes = sample();
        bytes[0] = 13;
        assert!(matches!(
            parse(&bytes),
            Err(Error::Version { version: 13, .. })
        ));
        let mut bytes = sample();
        bytes.pop();
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn evaluates_cubic_spans() {
        let curve = Curve {
            points: [[0., 0.], [0., 1.], [1., 1.], [1., 0.]],
        };
        assert_eq!(curve.point(0.), [0., 0.]);
        assert_eq!(curve.point(1.), [1., 0.]);
        assert_eq!(curve.point(0.5), [0.5, 0.75]);
        assert_eq!(curve.tangent(0.), [0., 3.]);
        assert_eq!(curve.tangent(1.), [0., -3.]);
    }
}
