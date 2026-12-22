//! Skeletons in little-endian 32-bit Granny v6 containers.

use std::{borrow::Cow, collections::HashMap, str};

use super::{oodle1, Bone, Error, Rig};

const HEADER_SIZE: usize = 32;
const FILE_HEADER_V6: usize = 56;
const SECTION_RECORD: usize = 44;
const RELOCATION_RECORD: usize = 12;
const TYPE_RECORD: usize = 32;
const MAX_SECTION_BYTES: usize = 64 * 1024 * 1024;
const MAX_SECTIONS: usize = 256;
const MAX_SCHEMA_DEPTH: usize = 16;
const MAX_SCHEMA_MEMBERS: usize = 512;

const REFERENCE_ARRAY: u32 = 3;
const ARRAY_OF_REFERENCES: u32 = 4;
const STRING: u32 = 8;
const TRANSFORM: u32 = 9;
const REAL32: u32 = 10;
const INT32: u32 = 19;

const IDENTITY_BASIS: [[f32; 3]; 3] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Address {
    section: usize,
    offset: usize,
}

impl Address {
    fn read(bytes: &[u8], offset: usize) -> Result<Self, Error> {
        Ok(Self {
            section: number(bytes, offset)? as usize,
            offset: number(bytes, offset + 4)? as usize,
        })
    }

    fn advance(self, amount: usize) -> Result<Self, Error> {
        let offset = self
            .offset
            .checked_add(amount)
            .ok_or(Error::GrannyData("section address overflow"))?;
        Ok(Self { offset, ..self })
    }
}

struct Section<'a> {
    bytes: Cow<'a, [u8]>,
    relocations: HashMap<usize, Address>,
}

struct Container<'a> {
    sections: Vec<Section<'a>>,
    root_type: Address,
    root: Address,
}

impl<'a> Container<'a> {
    fn read(data: &'a [u8]) -> Result<Self, Error> {
        if data.len() < HEADER_SIZE || number(data, HEADER_SIZE).ok() != Some(6) {
            return Err(Error::LegacyGranny);
        }
        let headers_end = number(data, 16)? as usize;
        if number(data, 20)? != 0 {
            return Err(Error::GrannyData("unsupported Granny header format"));
        }
        if number(data, 36)? as usize != data.len() {
            return Err(Error::GrannyData("file length"));
        }
        let table_offset = HEADER_SIZE
            .checked_add(number(data, 44)? as usize)
            .ok_or(Error::GrannyData("section table offset"))?;
        let section_count = number(data, 48)? as usize;
        if table_offset < HEADER_SIZE + FILE_HEADER_V6
            || !(1..=MAX_SECTIONS).contains(&section_count)
            || table_offset.checked_add(section_count * SECTION_RECORD) != Some(headers_end)
        {
            return Err(Error::GrannyData("section table"));
        }
        let table = span(data, table_offset, section_count * SECTION_RECORD)?;
        if crc32(&data[table_offset..]) != number(data, 40)? {
            return Err(Error::GrannyData("file checksum"));
        }
        let mut total_expanded = 0;
        let mut sections = Vec::with_capacity(section_count);
        let mut blocks = Vec::new();
        for record in table.chunks_exact(SECTION_RECORD) {
            let codec = number(record, 0)?;
            let packed_offset = number(record, 4)? as usize;
            let packed_size = number(record, 8)? as usize;
            let expanded = number(record, 12)? as usize;
            if expanded > MAX_SECTION_BYTES - total_expanded {
                return Err(Error::GrannyData("section expansion limit"));
            }
            total_expanded += expanded;
            let packed = span(data, packed_offset, packed_size)?;
            if packed_size != 0 {
                blocks.push(packed_offset..packed_offset + packed_size);
            }
            let bytes = match codec {
                0 if packed_size == expanded => Cow::Borrowed(packed),
                0 => return Err(Error::GrannyData("uncompressed section length")),
                2 if expanded == 0 && packed.is_empty() => Cow::Borrowed(packed),
                2 => {
                    let stops = [
                        number(record, 20)? as usize,
                        number(record, 24)? as usize,
                        expanded,
                    ];
                    if stops[0] > stops[1] || stops[1] > stops[2] {
                        return Err(Error::GrannyData("Oodle1 block boundaries"));
                    }
                    let bytes = oodle1::decompress(packed, stops)
                        .filter(|bytes| bytes.len() == expanded)
                        .ok_or(Error::GrannyData("Oodle1 section data"))?;
                    Cow::Owned(bytes)
                }
                unsupported => return Err(Error::GrannyCompression(unsupported)),
            };
            let relocation_start = number(record, 28)? as usize;
            let relocation_count = number(record, 32)? as usize;
            let relocation_size = relocation_count
                .checked_mul(RELOCATION_RECORD)
                .ok_or(Error::GrannyData("relocation table length"))?;
            let relocation_data = span(data, relocation_start, relocation_size)?;
            if relocation_size != 0 {
                blocks.push(relocation_start..relocation_start + relocation_size);
            }
            // Mixed marshalling is used for byte reversal. The supported file
            // has the same byte order as the stored member representations.
            let mut relocations = HashMap::new();
            for row in relocation_data.chunks_exact(RELOCATION_RECORD) {
                let offset = number(row, 0)? as usize;
                let target = Address::read(row, 4)?;
                span(&bytes, offset, 4)?;
                if target.section >= section_count || relocations.insert(offset, target).is_some() {
                    return Err(Error::GrannyData("invalid relocation"));
                }
            }
            sections.push(Section { bytes, relocations });
        }
        blocks.sort_unstable_by_key(|range| range.start);
        let mut next = headers_end;
        for block in blocks {
            if block.start < next {
                return Err(Error::GrannyData("overlapping section blocks"));
            }
            next = block.end;
        }
        for section in &sections {
            for target in section.relocations.values() {
                if target.offset >= sections[target.section].bytes.len() {
                    return Err(Error::GrannyData("relocation target outside section"));
                }
            }
        }
        Ok(Self {
            sections,
            root_type: Address::read(data, 52)?,
            root: Address::read(data, 60)?,
        })
    }

    fn get(&self, address: Address, length: usize) -> Result<&[u8], Error> {
        let section = self.section(address.section)?;
        span(&section.bytes, address.offset, length)
    }

    fn section(&self, index: usize) -> Result<&Section<'a>, Error> {
        self.sections
            .get(index)
            .ok_or(Error::GrannyData("section reference"))
    }

    fn target(&self, pointer: Address) -> Result<Address, Error> {
        self.section(pointer.section)?
            .relocations
            .get(&pointer.offset)
            .copied()
            .ok_or(Error::GrannyData("missing pointer relocation"))
    }

    fn string(&self, pointer: Address) -> Result<&str, Error> {
        let target = self.target(pointer)?;
        let tail = &self.section(target.section)?.bytes[target.offset..];
        let length = tail
            .iter()
            .position(|&byte| byte == 0)
            .ok_or(Error::GrannyData("unterminated string"))?;
        str::from_utf8(&tail[..length]).map_err(|_| Error::Name("Granny string"))
    }

    fn array(&self, field: Address) -> Result<(usize, Address), Error> {
        let count = number(self.get(field, 8)?, 0)? as usize;
        Ok((count, self.target(field.advance(4)?)?))
    }

    fn layout(&self, address: Address) -> Result<Layout<'_>, Error> {
        self.layout_at(address, &mut Vec::new(), &mut HashMap::new())
    }

    fn layout_at(
        &self,
        address: Address,
        ancestors: &mut Vec<Address>,
        sizes: &mut HashMap<Address, usize>,
    ) -> Result<Layout<'_>, Error> {
        if ancestors.len() >= MAX_SCHEMA_DEPTH || ancestors.contains(&address) {
            return Err(Error::GrannyData("recursive inline field"));
        }
        ancestors.push(address);
        let mut layout = Layout::default();
        for index in 0..MAX_SCHEMA_MEMBERS {
            let member = address.advance(index * TYPE_RECORD)?;
            let data = self.get(member, TYPE_RECORD)?;
            let kind = number(data, 0)?;
            if kind == 0 {
                ancestors.pop();
                sizes.insert(address, layout.size);
                return Ok(layout);
            }
            let name = self.string(member.advance(4)?)?;
            let width = (number(data, 12)? as usize).max(1);
            let item_size = match kind {
                1 => {
                    let field_type = self.target(member.advance(8)?)?;
                    match sizes.get(&field_type) {
                        Some(&size) => size,
                        None => self.layout_at(field_type, ancestors, sizes)?.size,
                    }
                }
                2 | STRING | REAL32 | INT32 | 20 | 22 => 4,
                REFERENCE_ARRAY | ARRAY_OF_REFERENCES | 5 => 8,
                7 => 12,
                TRANSFORM => 68,
                11..=14 => 1,
                15..=18 | 21 => 2,
                _ => return Err(Error::GrannyData("unknown member type")),
            };
            let field = Field {
                definition: member,
                offset: layout.size,
                kind,
                width,
            };
            if layout.members.insert(name, field).is_some() {
                return Err(Error::GrannyData("duplicate member name"));
            }
            let size = item_size
                .checked_mul(width)
                .and_then(|size| layout.size.checked_add(size))
                .filter(|&size| size <= MAX_SECTION_BYTES)
                .ok_or(Error::GrannyData("member size overflow"))?;
            layout.size = size;
        }
        Err(Error::GrannyData("unterminated type definition"))
    }
}

#[derive(Clone, Copy)]
struct Field {
    definition: Address,
    offset: usize,
    kind: u32,
    width: usize,
}

#[derive(Default)]
struct Layout<'a> {
    members: HashMap<&'a str, Field>,
    size: usize,
}

impl Layout<'_> {
    fn field(&self, name: &'static str, kind: u32, width: usize) -> Result<Field, Error> {
        self.members
            .get(name)
            .filter(|field| (field.kind, field.width) == (kind, width))
            .copied()
            .ok_or(Error::GrannyData(name))
    }
}

pub(super) fn parse(data: &[u8]) -> Result<Rig<'_>, Error> {
    let file = Container::read(data)?;
    let root = file.layout(file.root_type)?;
    file.get(file.root, root.size)?;
    let skeletons = root.field("Skeletons", ARRAY_OF_REFERENCES, 1)?;
    let (count, array) = file.array(file.root.advance(skeletons.offset)?)?;
    if count != 1 {
        return Err(Error::GrannyData("expected one skeleton"));
    }
    let skeleton = file.target(array)?;
    let skeleton_type = file.target(skeletons.definition.advance(8)?)?;
    let layout = file.layout(skeleton_type)?;
    file.get(skeleton, layout.size)?;
    let name = file.string(skeleton.advance(layout.field("Name", STRING, 1)?.offset)?)?;
    let bone_array = layout.field("Bones", REFERENCE_ARRAY, 1)?;
    let (count, bones) = file.array(skeleton.advance(bone_array.offset)?)?;
    let bone_type = file.target(bone_array.definition.advance(8)?)?;
    let layout = file.layout(bone_type)?;
    let name_offset = layout.field("Name", STRING, 1)?.offset;
    let parent_offset = layout.field("ParentIndex", INT32, 1)?.offset;
    let transform_offset = layout.field("Transform", TRANSFORM, 1)?.offset;
    let inverse_offset = layout.field("InverseWorldTransform", REAL32, 16)?.offset;
    let length = count
        .checked_mul(layout.size)
        .ok_or(Error::GrannyData("bone table length"))?;
    file.get(bones, length)?;
    let mut result = Vec::with_capacity(count);
    for bone in 0..count {
        let row = bones.advance(bone * layout.size)?;
        let name = file.string(row.advance(name_offset)?)?;
        let bytes = file.get(row, layout.size)?;
        let parent = number(bytes, parent_offset)? as i32;
        let parent = match parent {
            -1 => None,
            value if value >= 0 && (value as usize) < count && value as usize != bone => {
                Some(value as usize)
            }
            _ => return Err(Error::Parent { bone, parent }),
        };
        let flags = number(bytes, transform_offset)?;
        if flags & !7 != 0 {
            return Err(Error::Transform(bone));
        }
        let start = transform_offset + 4;
        let translation = if flags & 1 != 0 {
            floats(bytes, start)?
        } else {
            [0.; 3]
        };
        let rotation = if flags & 2 != 0 {
            floats(bytes, start + 12)?
        } else {
            [0., 0., 0., 1.]
        };
        let scale_shear = if flags & 4 != 0 {
            matrix(bytes, start + 28)?
        } else {
            IDENTITY_BASIS
        };
        let inverse_bind = matrix(bytes, inverse_offset)?;
        if rotation == [0.; 4]
            || translation
                .iter()
                .chain(&rotation)
                .chain(scale_shear.iter().flatten())
                .chain(inverse_bind.iter().flatten())
                .any(|x| !x.is_finite())
        {
            return Err(Error::Transform(bone));
        }
        result.push(Bone {
            name: Cow::Owned(name.to_owned()),
            parent,
            opposite: None,
            flags: 0,
            hash: bone_hash(name),
            translation,
            rotation,
            scale: std::array::from_fn(|i| scale_shear[i][i]),
            scale_shear: Some(scale_shear),
            inverse_bind: Some(inverse_bind),
        });
    }
    Ok(Rig {
        major: 6,
        minor: 0,
        name: Cow::Owned(name.to_owned()),
        bones: result,
    })
}

fn span(data: &[u8], offset: usize, length: usize) -> Result<&[u8], Error> {
    data.get(offset..)
        .and_then(|tail| tail.get(..length))
        .ok_or(Error::GrannyData("truncated Granny data"))
}

fn number(data: &[u8], offset: usize) -> Result<u32, Error> {
    let bytes = span(data, offset, 4)?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn floats<const N: usize>(data: &[u8], offset: usize) -> Result<[f32; N], Error> {
    let mut output = [0.; N];
    for (i, value) in output.iter_mut().enumerate() {
        *value = f32::from_bits(number(data, offset + i * 4)?);
    }
    Ok(output)
}

fn matrix<const N: usize>(data: &[u8], offset: usize) -> Result<[[f32; N]; N], Error> {
    let mut output = [[0.; N]; N];
    for (i, vector) in output.iter_mut().enumerate() {
        *vector = floats(data, offset + i * N * 4)?;
    }
    Ok(output)
}

fn bone_hash(name: &str) -> u32 {
    name.bytes().fold(0x811c9dc5u32, |hash, byte| {
        hash.wrapping_mul(0x01000193) ^ u32::from(byte.to_ascii_lowercase())
    })
}

fn crc32(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut index = 0;
        while index < table.len() {
            let mut value = index as u32;
            let mut bit = 0;
            while bit < 8 {
                value = (value >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(value & 1));
                bit += 1;
            }
            table[index] = value;
            index += 1;
        }
        table
    };
    !data.iter().fold(u32::MAX, |crc, &byte| {
        (crc >> 8) ^ TABLE[(crc as u8 ^ byte) as usize]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type FixtureSection = (Vec<u8>, Vec<(u32, u32, u32)>);

    fn write_word(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn reflects_nontrivial_joint_and_cross_section_references() {
        let mut schema = vec![0; 12 * TYPE_RECORD];
        let mut objects = vec![0; 172];
        let mut schema_links = Vec::new();
        for (i, (kind, name, width)) in [
            (ARRAY_OF_REFERENCES, "Skeletons", 0),
            (0, "", 0),
            (REFERENCE_ARRAY, "Bones", 0),
            (STRING, "Name", 0),
            (0, "", 0),
            (STRING, "Name", 0),
            (INT32, "ParentIndex", 0),
            (REAL32, "LOD", 0),
            (REAL32, "InverseWorldTransform", 16),
            (TRANSFORM, "Transform", 0),
            (0, "", 0),
        ]
        .into_iter()
        .enumerate()
        {
            if kind != 0 {
                let at = i * TYPE_RECORD;
                write_word(&mut schema, at, kind);
                write_word(&mut schema, at + 12, width);
                schema_links.push((at as u32 + 4, 1, objects.len() as u32));
                objects.extend(name.bytes().chain([0]));
            }
        }
        schema_links.extend([(8, 0, 2 * 32), (2 * 32 + 8, 0, 5 * 32)]);

        write_word(&mut objects, 0, 1);
        write_word(&mut objects, 12, 1);
        write_word(&mut objects, 32, u32::MAX);
        let mut object_links = vec![(4, 1, 8), (8, 1, 12), (16, 1, 28)];
        object_links.push((20, 1, objects.len() as u32));
        objects.extend(b"fixture skeleton\0");
        object_links.push((28, 1, objects.len() as u32));
        objects.extend(b"TestBone\0");
        let inverse: [[f32; 4]; 4] = [
            [0.5, 0., 0., 0.],
            [0.25, 1., 0., 0.],
            [0., 0., 0.25, 0.],
            [-4., -5., -6., 1.],
        ];
        let scale_shear: [[f32; 3]; 3] = [[2., -0.5, 0.], [0., 1., 0.], [0., 0., 4.]];
        for (index, value) in inverse.into_iter().flatten().enumerate() {
            write_word(&mut objects, 40 + 4 * index, value.to_bits());
        }
        write_word(&mut objects, 104, 7);
        for (index, value) in [1f32, 2., 3., 0., 0., 0., 1.]
            .into_iter()
            .chain(scale_shear.into_iter().flatten())
            .enumerate()
        {
            write_word(&mut objects, 108 + index * 4, value.to_bits());
        }
        let fixture = container_fixture([(schema, schema_links), (objects, object_links)]);
        let rig = parse(&fixture).expect("parse synthetic Granny skeleton");
        assert_eq!(
            (rig.major, rig.minor, rig.name.as_ref()),
            (6, 0, "fixture skeleton")
        );
        let [bone] = rig.bones.as_slice() else {
            panic!("expected one bone");
        };
        assert_eq!(bone.name, "TestBone");
        assert_eq!(bone.hash, 0xa41f3943);
        assert_eq!(bone.parent, None);
        assert_eq!(bone.translation, [1., 2., 3.]);
        assert_eq!(bone.rotation, [0., 0., 0., 1.]);
        assert_eq!(bone.scale, [2., 1., 4.]);
        assert_eq!(bone.scale_shear, Some(scale_shear));
        assert_eq!(bone.inverse_bind, Some(inverse));
        for end in 0..fixture.len() {
            assert!(parse(&fixture[..end]).is_err());
        }
        let mut bad_relocation = fixture.clone();
        let table = HEADER_SIZE + FILE_HEADER_V6;
        let first_relocation = number(&bad_relocation, table + 28).unwrap() as usize;
        write_word(&mut bad_relocation, first_relocation + 4, 2);
        let crc = crc32(&bad_relocation[table..]);
        write_word(&mut bad_relocation, 40, crc);
        assert!(matches!(
            parse(&bad_relocation),
            Err(Error::GrannyData("invalid relocation"))
        ));
        let mut damaged = fixture;
        let last = damaged.len() - 1;
        damaged[last] ^= 1;
        assert!(matches!(
            parse(&damaged),
            Err(Error::GrannyData("file checksum"))
        ));
    }

    fn container_fixture<const N: usize>(sections: [FixtureSection; N]) -> Vec<u8> {
        let table = HEADER_SIZE + FILE_HEADER_V6;
        let header_size = table + N * SECTION_RECORD;
        let mut output = vec![0; header_size];
        output[..16].copy_from_slice(&super::super::GRANNY_MAGIC[0]);
        write_word(&mut output, 16, header_size as u32);
        write_word(&mut output, 32, 6);
        write_word(&mut output, 44, FILE_HEADER_V6 as u32);
        write_word(&mut output, 48, N as u32);
        write_word(&mut output, 60, 1);
        for (index, (bytes, links)) in sections.into_iter().enumerate() {
            let record = table + index * SECTION_RECORD;
            let relocations = output.len() as u32;
            let count = links.len() as u32;
            for (source, section, target) in links {
                for value in [source, section, target] {
                    output.extend(value.to_le_bytes());
                }
            }
            let start = output.len() as u32;
            write_word(&mut output, record + 4, start);
            write_word(&mut output, record + 8, bytes.len() as u32);
            write_word(&mut output, record + 12, bytes.len() as u32);
            write_word(&mut output, record + 16, 4);
            write_word(&mut output, record + 28, relocations);
            write_word(&mut output, record + 32, count);
            output.extend(bytes);
        }
        let size = output.len() as u32;
        let crc = crc32(&output[table..]);
        write_word(&mut output, 36, size);
        write_word(&mut output, 40, crc);
        output
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
    fn reads_installed_oodle1_attachment_rig() {
        use oh_dbpf::{Package, Tgi};

        let game = std::env::var_os("OPENHOOD_GAME_DIR").expect("set OPENHOOD_GAME_DIR");
        let path = std::path::PathBuf::from(game)
            .join("EP2/GameData/Shared/Packages/FullBuild_p04.package");
        let package = Package::open(path).expect("open installed EP2 package");
        let key = Tgi {
            type_id: crate::types::RIG,
            group: 0x1800_0000,
            instance: 0x6b7f_300e_c88c_1630,
        };
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .expect("find installed attachment rig");
        let bytes = package.read(entry).expect("read installed attachment rig");
        let rig = parse(&bytes).expect("decode installed attachment rig");
        assert_eq!(rig.bones.len(), 13);
        let mut chain = Vec::new();
        let mut next = rig.bones.iter().position(|bone| bone.hash == 0x7019_9320);
        while let Some(index) = next {
            let bone = &rig.bones[index];
            chain.push(index);
            assert_eq!(bone.translation, [0.; 3]);
            assert_eq!(bone.rotation, [0., 0., 0., 1.]);
            assert_eq!(bone.scale_shear, Some(IDENTITY_BASIS));
            next = bone.parent;
        }
        assert_eq!(chain, [11, 10, 9, 0]);
    }
}
