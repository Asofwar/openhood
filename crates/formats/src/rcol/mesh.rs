use std::ops::Range;

use oh_dbpf::Tgi;

use super::{ibuf, material::Material, mlod, modl::Lod, vbuf, vrtf, Error, Rcol};

/// A named texture parameter pointing at a package resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureBinding {
    /// Shader parameter hash, such as DiffuseMap.
    pub parameter: u32,
    /// Texture resource key.
    pub texture: Tgi,
}

/// One mesh group within the decoded index array.
#[derive(Debug)]
pub struct MeshPart {
    /// Group name hash.
    pub name: u32,
    /// Range of triangle indices belonging to the group.
    pub indices: Range<usize>,
    /// The group's mesh flags, including shadow flags.
    pub flags: u32,
    /// Material and material-set references selected by the group.
    pub materials: Vec<Tgi>,
    /// Texture parameter bindings for the group.
    pub textures: Vec<TextureBinding>,
}

/// Neutral triangle geometry in the source coordinate system.
#[derive(Debug, Default)]
pub struct Mesh {
    /// Vertex positions in XYZ order.
    pub positions: Vec<[f32; 3]>,
    /// Normal per vertex, zero if the layout omits normals.
    pub normals: Vec<[f32; 3]>,
    /// Primary UV channel per vertex, zero if the layout omits UVs.
    pub uvs: Vec<[f32; 2]>,
    /// Triangle-list indices into all vertex arrays.
    pub indices: Vec<u32>,
    /// Distinct material references.
    pub material_refs: Vec<Tgi>,
    /// Distinct texture references.
    pub texture_refs: Vec<Tgi>,
    /// Mesh groups with their index ranges and material bindings.
    pub parts: Vec<MeshPart>,
    /// Default shader hashes by decoded part ordinal. May be empty for generated geometry.
    pub part_shaders: Vec<Option<u32>>,
    /// Authored FullBright factors and their diffuse keys by ordinal, with trailing absences omitted.
    pub part_bloom: Vec<Option<(f32, Option<Tgi>)>>,
    /// LOD metadata when decoded via a MODL link.
    pub lods: Vec<Lod>,
}

impl Mesh {
    /// Returns the default MATD shader for a decoded part when available.
    pub fn part_shader(&self, index: usize) -> Option<u32> {
        self.part_shaders.get(index).copied().flatten()
    }

    /// Returns the default FullBright material's authored BloomFactor for a decoded part.
    pub fn part_bloom_factor(&self, index: usize) -> Option<f32> {
        self.part_bloom
            .get(index)
            .copied()
            .flatten()
            .map(|(factor, _)| factor)
    }

    /// Returns the diffuse key from the same MATD that supplied the part's BloomFactor.
    pub fn part_bloom_texture(&self, index: usize) -> Option<Tgi> {
        self.part_bloom
            .get(index)
            .copied()
            .flatten()
            .and_then(|(_, texture)| texture)
    }
}

pub(super) fn decode(graph: &Rcol<'_>, data: &[u8]) -> Result<Mesh, Error> {
    let mut mesh = Mesh::default();
    for group in mlod::parse(data)? {
        if group.vertex_count == 0 && group.primitive_count == 0 {
            continue;
        }
        let vertex_block = graph.chunk(group.vertex_buffer, b"VBUF", "VBUF block")?;
        let vertex = vbuf::parse(vertex_block.data)?;
        let format = if group.vertex_format == 0 {
            vrtf::Layout::shadow(group.flags & 0x10 != 0 || vertex.flags == 0x5003)
        } else {
            vrtf::parse(
                graph
                    .chunk(group.vertex_format, b"VRTF", "VRTF block")?
                    .data,
            )?
        };
        let index = ibuf::parse(graph.chunk(group.index_buffer, b"IBUF", "IBUF block")?.data)?;
        let count = index_count(group.primitive, group.primitive_count)?;
        let source_indices = index.read(group.start_index, count)?;
        let bias = rebasing_offset(&source_indices, &group)?;
        let material = Material::load(graph, group.material, group.scale_material)?;

        let vertex_bytes = group
            .vertex_count
            .checked_mul(format.stride)
            .ok_or(Error::Truncated("VBUF range"))?;
        let stream = vertex
            .data
            .get(group.stream_offset..)
            .and_then(|tail| tail.get(..vertex_bytes))
            .ok_or(Error::Truncated("VBUF range"))?;
        let base =
            u32::try_from(mesh.positions.len()).map_err(|_| Error::Invalid("vertex count"))?;
        let count =
            u32::try_from(group.vertex_count).map_err(|_| Error::Invalid("vertex count"))?;
        base.checked_add(count)
            .ok_or(Error::Invalid("vertex count"))?;
        append_vertices(&mut mesh, &format, stream, &material, group.vertex_count)?;

        let start = mesh.indices.len();
        let to_local = |index| base + (index - bias);
        let output_count = group
            .primitive_count
            .checked_mul(3)
            .ok_or(Error::Invalid("triangle count"))?;
        mesh.indices.try_reserve(output_count)?;
        match group.primitive {
            3 => mesh
                .indices
                .extend(source_indices.into_iter().map(to_local)),
            4 => {
                for pair in source_indices[1..].windows(2) {
                    mesh.indices
                        .extend([source_indices[0], pair[0], pair[1]].map(to_local));
                }
            }
            5 => {
                for (index, triangle) in source_indices.windows(3).enumerate() {
                    let [a, b, c] = [triangle[0], triangle[1], triangle[2]];
                    if a != b && b != c && a != c {
                        mesh.indices.extend(
                            if index % 2 == 0 { [a, b, c] } else { [b, a, c] }.map(to_local),
                        );
                    }
                }
            }
            _ => return Err(Error::Primitive(group.primitive)),
        }
        mesh.material_refs
            .extend(material.materials.iter().copied());
        mesh.texture_refs
            .extend(material.textures.iter().map(|binding| binding.texture));
        mesh.part_shaders.push(material.surface.shader);
        if let Some(factor) = material.surface.bloom_factor {
            mesh.part_bloom.resize(mesh.parts.len(), None);
            mesh.part_bloom
                .push(Some((factor, material.surface.bloom_texture)));
        }
        mesh.parts.push(MeshPart {
            name: group.name,
            flags: group.flags,
            indices: start..mesh.indices.len(),
            materials: material.materials,
            textures: material.textures,
        });
    }
    mesh.material_refs.sort_unstable();
    mesh.material_refs.dedup();
    mesh.texture_refs.sort_unstable();
    mesh.texture_refs.dedup();
    Ok(mesh)
}

fn index_count(primitive: u8, count: usize) -> Result<usize, Error> {
    match primitive {
        3 => count.checked_mul(3),
        4 | 5 => count.checked_add(2),
        _ => return Err(Error::Primitive(primitive)),
    }
    .ok_or(Error::Invalid("primitive count"))
}

fn rebasing_offset(indices: &[u32], group: &mlod::Group) -> Result<u32, Error> {
    let count = group.vertex_count;
    let min = indices.iter().copied().min().unwrap_or(0) as usize;
    let max = indices.iter().copied().max().unwrap_or(0) as usize;
    for base in [0, group.start_vertex, group.min_vertex] {
        if indices.is_empty() || min >= base && max - base < count {
            return Ok(base as u32);
        }
    }
    Err(Error::Invalid("index outside mesh group"))
}

fn append_vertices(
    mesh: &mut Mesh,
    format: &vrtf::Layout,
    stream: &[u8],
    material: &Material,
    count: usize,
) -> Result<(), Error> {
    let position = format.channel(0).ok_or(Error::Invalid("VRTF position"))?;
    let normal = format.channel(1);
    let uv = format.channel(2);
    mesh.positions.try_reserve(count)?;
    mesh.normals.try_reserve(count)?;
    mesh.uvs.try_reserve(count)?;
    for vertex in stream.chunks_exact(format.stride) {
        let [x, y, z, _] = position.decode(vertex, material.packed_uv_scale)?;
        let [nx, ny, nz, _] = normal
            .map(|entry| entry.decode(vertex, material.packed_uv_scale))
            .transpose()?
            .unwrap_or([0.0; 4]);
        let [u, v, _, _] = uv
            .map(|entry| entry.decode(vertex, material.packed_uv_scale))
            .transpose()?
            .unwrap_or([0.0; 4]);
        mesh.positions.push(std::array::from_fn(|i| {
            [x, y, z][i] * material.pos_scale[i] + material.pos_offset[i]
        }));
        mesh.normals.push([nx, ny, nz]);
        mesh.uvs.push(std::array::from_fn(|i| {
            [u, v][i] * material.uv_scale[i] + material.uv_offset[i]
        }));
    }
    Ok(())
}
