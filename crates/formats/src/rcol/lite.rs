use super::{reader::Reader, Error};

/// Game resource type of an authored light rig.
pub const TYPE_ID: u32 = 0x03b4_c61d;

/// Emitters and occluding surfaces in object-local coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct LightRig {
    /// Emitters in authored order.
    pub lights: Vec<Light>,
    /// Occluding surfaces in authored order.
    pub occluders: Vec<Occluder>,
}

/// One 128-byte light in a version 4 LITE block.
#[derive(Debug, Clone, PartialEq)]
pub struct Light {
    /// Source kind at offset 0 (3 for point, 4 for spot).
    pub kind: u32,
    /// Object-local origin at offset 4.
    pub position: [f32; 3],
    /// Diffuse RGB at offset 16.
    pub color: [f32; 3],
    /// Source intensity at offset 28.
    pub intensity: f32,
    /// Kind-specific payload at offset 32 in file order.
    pub parameters: [f32; 24],
}

/// One 56-byte occluder in a version 4 LITE block.
#[derive(Debug, Clone, PartialEq)]
pub struct Occluder {
    /// Occluder shape at offset 0.
    pub kind: u32,
    /// Local origin at offset 4.
    pub origin: [f32; 3],
    /// Plane normal at offset 16.
    pub normal: [f32; 3],
    /// First in-plane axis at offset 28.
    pub x_axis: [f32; 3],
    /// Second in-plane axis at offset 40.
    pub y_axis: [f32; 3],
    /// Offset of the paired plane at offset 52.
    pub pair_offset: f32,
}

/// Decodes the public LITE chunk of an RCOL resource.
pub fn parse_resource(data: &[u8]) -> Result<LightRig, Error> {
    let container = super::parse(data)?;
    let mut chunks = container.chunks[..container.public]
        .iter()
        .filter(|chunk| chunk.tgi.type_id == TYPE_ID);
    let chunk = chunks.next().ok_or(Error::Reference("public LITE chunk"))?;
    if chunks.next().is_some() {
        return Err(Error::Invalid("ambiguous public LITE chunk"));
    }
    parse_chunk(chunk.data)
}

fn floats<const N: usize>(reader: &mut Reader<'_>) -> Result<[f32; N], Error> {
    let mut values = [0.0; N];
    for value in &mut values {
        *value = f32::from_bits(reader.word()?);
    }
    Ok(values)
}

fn parse_chunk(data: &[u8]) -> Result<LightRig, Error> {
    let mut reader = Reader::tagged(data, b"LITE", "LITE header")?;
    if reader.word()? != 4 {
        return Err(Error::Invalid("LITE version"));
    }
    // The word at offset 8 can retain an earlier authoring size even in an
    // empty rig. The two record counts describe the actual block.
    reader.skip(4)?;
    let [emitters, planes, _, _] = reader.array()?;
    let emitters = usize::from(emitters);
    let planes = usize::from(planes);
    let expected = emitters * 128 + planes * 56;
    if reader.remaining().len() != expected {
        return Err(Error::Invalid("LITE record lengths"));
    }
    let mut lights = Vec::with_capacity(emitters);
    for _ in 0..emitters {
        lights.push(Light {
            kind: reader.word()?,
            position: floats(&mut reader)?,
            color: floats(&mut reader)?,
            intensity: f32::from_bits(reader.word()?),
            parameters: floats(&mut reader)?,
        });
    }
    let mut occluders = Vec::with_capacity(planes);
    for _ in 0..planes {
        occluders.push(Occluder {
            kind: reader.word()?,
            origin: floats(&mut reader)?,
            normal: floats(&mut reader)?,
            x_axis: floats(&mut reader)?,
            y_axis: floats(&mut reader)?,
            pair_offset: f32::from_bits(reader.word()?),
        });
    }
    Ok(LightRig { lights, occluders })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn reads_distinct_lights_and_occluders_in_record_order() {
        let mut data = Vec::from(*b"LITE");
        data.extend(4u32.to_le_bytes());
        data.extend(146u32.to_le_bytes());
        data.extend([1, 1, 0, 0]);
        data.extend(4u32.to_le_bytes());
        for i in 1..32 {
            data.extend((i as f32).to_le_bytes());
        }
        data.extend(2u32.to_le_bytes());
        for i in 32..45 {
            data.extend((i as f32).to_le_bytes());
        }
        let rig = parse_chunk(&data).unwrap();
        assert_eq!(rig.lights[0].position, [1., 2., 3.]);
        assert_eq!(rig.lights[0].color, [4., 5., 6.]);
        assert_eq!(rig.lights[0].intensity, 7.);
        assert_eq!(rig.lights[0].parameters[23], 31.);
        assert_eq!(rig.occluders[0].origin, [32., 33., 34.]);
        assert_eq!(rig.occluders[0].pair_offset, 44.);
        for len in 0..data.len() {
            assert!(parse_chunk(&data[..len]).is_err());
        }
        data[12] = 2;
        assert!(parse_chunk(&data).is_err());
    }

    proptest! {
        #[test]
        fn arbitrary_lite_never_panics(data in prop::collection::vec(any::<u8>(), 0..500)) {
            let _ = parse_chunk(&data);
            let _ = parse_resource(&data);
        }
    }

    #[test]
    #[ignore = "requires the installed base game"]
    fn parses_the_base_game_and_patch_light_rigs() {
        let root = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").unwrap())
            .join("GameData/Shared/Packages");
        for name in ["FullBuild0.package", "DeltaBuild0.package"] {
            let package = oh_dbpf::Package::open(root.join(name)).unwrap();
            let mut sources = 0;
            let mut occluders = 0;
            for entry in package
                .entries()
                .iter()
                .filter(|e| e.tgi.type_id == TYPE_ID)
            {
                let raw = package.read(entry).unwrap();
                let rig = parse_resource(&raw).unwrap_or_else(|err| panic!("{}: {err}", entry.tgi));
                sources += rig.lights.len();
                occluders += rig.occluders.len();
            }
            assert!(sources > 0 && occluders > 0);
        }
    }

    #[test]
    #[ignore = "requires the installed base game"]
    fn reads_the_installed_ceiling_light_referenced_by_the_aurora_save() {
        let root = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").unwrap());
        let package =
            oh_dbpf::Package::open(root.join("GameData/Shared/Packages/FullBuild0.package"))
                .unwrap();
        let key = oh_dbpf::Tgi {
            type_id: TYPE_ID,
            group: 0,
            instance: 0xc858_85c7_9605_0a0a,
        };
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .unwrap();
        let rig = parse_resource(&package.read(entry).unwrap()).unwrap();
        assert!(rig.occluders.is_empty());
        assert_eq!(rig.lights.len(), 1);
        let light = &rig.lights[0];
        assert_eq!(light.kind, 3);
        assert_eq!(light.position, [0.0, 2.2, 0.0]);
        assert_eq!(light.color, [1.0, 0.9390434, 0.7899648]);
        assert_eq!(light.intensity, 80.0);
    }
}
