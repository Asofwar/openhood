use std::{borrow::Cow, ops::Range};

use oh_dbpf::Tgi;

use super::{
    ibuf,
    material::{FullBright, Material},
    mlod,
    modl::Lod,
    vbuf, vrtf, Error, Rcol,
};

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

/// How a part mixes with the scene behind it. None of them writes depth.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Blend {
    /// A lit surface by the alpha of its diffuse map.
    Alpha,
    /// An unlit colour, multiplied by the diffuse map if there is one, by its alpha.
    Glass { diffuse: [f32; 4] },
    /// Adds the reflection of the sky and the sun, strongest at a low angle.
    Pane,
    /// Adds its colour, strongest where the surface faces the camera.
    Glow {
        diffuse: [f32; 4],
        /// Exponent of the cosine between the normal and the view.
        contour: f32,
        /// Distance in metres from which the glow weakens.
        fade: f32,
    },
}

impl Blend {
    /// The way a shader mixes, with every factor left at one.
    pub(super) fn of(shader: u32) -> Option<Self> {
        let diffuse = [1.; 4];
        Some(match shader {
            super::PHONG_ALPHA_SHADER => Self::Alpha,
            super::GLASS_FOR_OBJECTS_SHADER => Self::Glass { diffuse },
            super::GLASS_FOR_RABBIT_HOLES_SHADER => Self::Pane,
            super::ADDITIVE_SHADER => Self::Glow {
                diffuse,
                contour: 1.,
                fade: f32::MAX,
            },
            _ => return None,
        })
    }

    /// Whether the part leaves the scene as it is, like a lamp glow that is off.
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Alpha | Self::Pane => false,
            Self::Glass { diffuse } => diffuse[3] <= 0.,
            Self::Glow { diffuse, .. } => diffuse[..3].iter().all(|&channel| channel <= 0.),
        }
    }
}

/// Parameters from the selected FullBright MATD and its vertex declaration.
#[derive(Debug)]
pub struct FullBrightMaterial {
    /// Authored BloomFactor when usable.
    pub bloom_factor: Option<f32>,
    /// First diffuse texture referenced by this MATD.
    pub diffuse: Option<Tgi>,
    /// Whether the VRTF declares COLOR0, including unsupported declarations.
    pub has_color: bool,
    /// Authored VertexColorScale when the part has a supported COLOR0 declaration.
    pub vertex_color_scale: Option<[f32; 3]>,
    /// Authored AlphaMaskThreshold, independent of runtime alpha test state.
    pub alpha_threshold: Option<f32>,
}

impl FullBrightMaterial {
    /// Returns the tint scale, white for parts without a COLOR0 declaration.
    pub fn tint(&self) -> Option<[f32; 3]> {
        if self.has_color {
            self.vertex_color_scale
        } else {
            Some([1.0; 3])
        }
    }
}

/// An `EmissionMap`, which adds light to a surface, as lit windows do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Emission {
    /// Linear values.
    pub map: Tgi,
    pub light: f32,
    /// What the map adds to the bloom besides its light.
    pub bloom: f32,
}

/// What a lit material makes of its diffuse map.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiffuseUse {
    /// Linear factor of the map.
    pub color: [f32; 3],
    /// The surface has holes where the alpha of the map is lower. It is solid at zero.
    pub cutoff: f32,
    pub shine: Option<Shine>,
}

/// What a Phong material reflects besides its colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shine {
    /// SpecularMap, the share of the reflection at each place.
    pub map: Tgi,
    /// Specular, the linear factor of the map.
    pub color: [f32; 3],
    /// Shininess, the exponent of the highlight.
    pub power: f32,
    /// FresnelOffset, the share of the surroundings that a surface seen straight on reflects.
    pub offset: f32,
    /// SpecStyle, the sharpest level of the reflected cube in use.
    pub level: f32,
}

/// How the parts of a mesh use their diffuse maps, by default or in a named material state.
#[derive(Clone, Debug, Default)]
pub struct DiffuseUses {
    pub parts: Vec<(usize, DiffuseUse)>,
    /// Name of a state, a part and its use in that state, where it differs.
    pub states: Vec<(u32, usize, Option<DiffuseUse>)>,
}

impl DiffuseUses {
    /// None for a part of another shader or without a map.
    pub fn part(&self, part: usize, state: Option<u32>) -> Option<DiffuseUse> {
        let mut states = self.states.iter();
        match states.find(|row| Some(row.0) == state && row.1 == part) {
            Some(row) => row.2,
            None => (self.parts.iter().find(|row| row.0 == part)).map(|row| row.1),
        }
    }
}

/// The parts of a mesh that glow, by default or in a named material state.
#[derive(Clone, Debug, Default)]
pub struct Glow {
    pub parts: Vec<(usize, Emission)>,
    /// Name of a state, a part and its glow in that state, where it differs.
    pub states: Vec<(u32, usize, Option<Emission>)>,
    /// Texture coordinates of the maps, one per vertex of the mesh.
    pub uvs: Vec<[f32; 2]>,
    /// Name of a state, a first vertex and the coordinates from there on in that
    /// state, where they differ.
    pub uv_states: Vec<(u32, usize, Vec<[f32; 2]>)>,
}

impl Glow {
    /// How a part glows while its model is in a named material state.
    pub fn emission(&self, part: usize, state: Option<u32>) -> Option<Emission> {
        let mut states = self.states.iter();
        match states.find(|row| Some(row.0) == state && row.1 == part) {
            Some(row) => row.2,
            None => Some(self.parts.iter().find(|row| row.0 == part)?.1),
        }
    }

    /// The texture coordinates of all vertices in a named material state.
    pub fn uvs(&self, state: Option<u32>) -> Cow<'_, [[f32; 2]]> {
        let mut uvs = Cow::Borrowed(self.uvs.as_slice());
        for (name, first, other) in &self.uv_states {
            if Some(*name) == state {
                uvs.to_mut()[*first..first + other.len()].copy_from_slice(other);
            }
        }
        uvs
    }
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
    /// FullBright COLOR0 values aligned to the positions, white for other vertices.
    /// Empty when the mesh has no supported FullBright colors.
    pub vertex_colors: Vec<[f32; 3]>,
    /// Triangle-list indices into all vertex arrays.
    pub indices: Vec<u32>,
    /// Distinct material references.
    pub material_refs: Vec<Tgi>,
    /// Distinct texture references.
    pub texture_refs: Vec<Tgi>,
    /// Mesh groups with their index ranges and material bindings.
    pub parts: Vec<MeshPart>,
    /// Original MLOD ordinals for decoded parts. Fully empty groups have no part.
    pub part_groups: Vec<usize>,
    /// Default shader hashes by decoded part ordinal. May be empty for generated geometry.
    pub part_shaders: Vec<Option<u32>>,
    /// Triangles of the named geometry states. A part without the current name
    /// draws its own indices.
    pub geometry_states: Vec<GeometryState>,
    /// Materials of a room with baked light, only for such a model.
    pub lit_room: Option<Box<LitRoom>>,
    /// Linear Diffuse colour of the Phong parts whose material names no diffuse map.
    pub plain_colors: Vec<(usize, [f32; 3])>,
    /// Parts that mix with the scene instead of covering it.
    pub blends: Vec<(usize, Blend)>,
    /// Name of a material state, a part and how it mixes in that state. None is solid.
    pub blend_states: Vec<(u32, usize, Option<Blend>)>,
    /// Parts that glow in some material state.
    pub glow: Option<Box<Glow>>,
    /// Factor and alpha test of the diffuse maps of lit parts.
    pub diffuse_uses: DiffuseUses,
    /// DirtOverlay of each selected MATD, with trailing absences omitted.
    /// The broader texture lists include inactive named alternatives as well.
    pub part_overlays: Vec<Option<Tgi>>,
    /// DropShadow's extra texture-coordinate component by vertex, trailing zeros omitted.
    pub drop_shadow_offsets: Vec<f32>,
    /// Selected FullBright materials by part ordinal, with trailing absences omitted.
    pub part_full_bright: Vec<Option<FullBrightMaterial>>,
    /// Name of a material state, a part and its FullBright material in that state,
    /// or none if the state is lit. Only states that differ from the default.
    pub full_bright_states: Vec<(u32, usize, Option<FullBrightMaterial>)>,
    /// Parts using the refractive actor indicator technique and their authored inputs.
    pub indicators: Vec<(usize, super::IndicatorMaterial)>,
    /// ParticleJet vertex channels and selected material, grouped by draw range.
    pub particle_jets: Vec<super::ParticleJet>,
    /// ParticleAnim parts use a second UV channel to displace vertices.
    pub particle_animations: Vec<super::ParticleAnimation>,
    /// LOD metadata when decoded via a MODL link.
    pub lods: Vec<Lod>,
}

/// What one part draws while its model is in a named geometry state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeometryState {
    /// Hash that `World_ObjectSetGeometryVisibilityState` selects.
    pub name: u32,
    /// Ordinal of the part in its mesh.
    pub part: usize,
    /// Triangle-list indices into all vertex arrays. Empty for a hidden part.
    pub indices: Vec<u32>,
}

/// The parts of a model with a CASRoom material that need more than a diffuse map.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct LitRoom {
    /// Parts lit by a map alone.
    pub parts: Vec<LitRoomPart>,
    /// Second UV set per vertex of the mesh, zero for the other parts.
    pub uvs: Vec<[f32; 2]>,
}

/// Diffuse times (0.25 + light map times strength).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LitRoomPart {
    pub part: usize,
    pub map: Tgi,
    pub strength: [f32; 3],
}

impl Mesh {
    /// Returns the default MATD shader for a decoded part when available.
    pub fn part_shader(&self, index: usize) -> Option<u32> {
        self.part_shaders.get(index).copied().flatten()
    }

    /// Returns the default FullBright material's authored BloomFactor for a decoded part.
    pub fn part_bloom_factor(&self, index: usize) -> Option<f32> {
        self.part_full_bright.get(index)?.as_ref()?.bloom_factor
    }

    /// Returns the diffuse key from the same MATD that supplied the part's BloomFactor.
    pub fn part_bloom_texture(&self, index: usize) -> Option<Tgi> {
        let material = self.part_full_bright.get(index)?.as_ref()?;
        material.bloom_factor?;
        material.diffuse
    }

    /// Returns the first valid diffuse key from the selected FullBright MATD.
    pub fn part_full_bright_texture(&self, index: usize) -> Option<Tgi> {
        self.part_full_bright.get(index)?.as_ref()?.diffuse
    }

    /// Returns the selected FullBright MATD's authored AlphaMaskThreshold.
    pub fn part_full_bright_alpha_threshold(&self, index: usize) -> Option<f32> {
        self.part_full_bright.get(index)?.as_ref()?.alpha_threshold
    }

    /// Returns the authored FullBright VertexColorScale for a part with supported COLOR0.
    pub fn part_vertex_color_scale(&self, index: usize) -> Option<[f32; 3]> {
        self.part_full_bright
            .get(index)?
            .as_ref()?
            .vertex_color_scale
    }

    /// Returns the FullBright tint scale, white for parts without a COLOR0 declaration.
    pub fn part_full_bright_tint(&self, index: usize) -> Option<[f32; 3]> {
        self.part_full_bright.get(index)?.as_ref()?.tint()
    }
}

pub(super) fn decode(graph: &Rcol<'_>, data: &[u8]) -> Result<Mesh, Error> {
    let mut mesh = Mesh::default();
    let mut room = LitRoom::default();
    for (ordinal, group) in mlod::parse(data)?.into_iter().enumerate() {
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
        let full_bright = material.surface.full_bright();
        let bright_states = &material.full_bright_states;
        let (has_color, color) =
            if full_bright.is_some() || bright_states.iter().any(|(_, state)| state.is_some()) {
                format.color0()
            } else {
                (false, None)
            };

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
        if material.surface.shader == Some(super::DROP_SHADOW_SHADER) && group.vertex_format == 0 {
            append_drop_shadow(&mut mesh, stream, group.vertex_count)?;
        } else {
            append_vertices(
                &mut mesh,
                &format,
                stream,
                &material,
                color,
                group.vertex_count,
            )?;
        }

        if let Some(light) = material.surface.room {
            if let (Some(map), Some(uv)) = (light.map, format.element(2, 1)) {
                room.uvs.resize(base as usize, [0.; 2]);
                for vertex in stream.chunks_exact(format.stride) {
                    let [u, v, ..] = uv.decode(vertex, light.uv_scale)?;
                    room.uvs.push([u, v]);
                }
                room.parts.push(LitRoomPart {
                    part: mesh.parts.len(),
                    map,
                    strength: light.strength,
                });
            }
        }

        let emission = material.surface.emission;
        let states = &material.emission_states;
        let mut glows = emission
            .into_iter()
            .chain(states.iter().filter_map(|state| state.1));
        if let Some(first) = glows.next() {
            let read = |(set, scale): (u32, f32)| -> Result<Vec<[f32; 2]>, Error> {
                let Some(uv) = format.element(2, set) else {
                    return Ok(vec![[0.; 2]; group.vertex_count]);
                };
                let vertices = stream.chunks_exact(format.stride);
                vertices
                    .map(|vertex| uv.decode(vertex, scale).map(|[u, v, ..]| [u, v]))
                    .collect()
            };
            let glow = mesh.glow.get_or_insert_with(Default::default);
            glow.uvs.resize(base as usize, [0.; 2]);
            glow.uvs.extend(read(first.uv)?);
            for &(name, state) in states {
                if let Some(state) = state.filter(|state| state.uv != first.uv) {
                    let uvs = read(state.uv)?;
                    glow.uv_states.push((name, base as usize, uvs));
                }
            }
            let part = mesh.parts.len();
            glow.parts
                .extend(emission.map(|emission| (part, emission.map)));
            let states = states.iter();
            glow.states
                .extend(states.map(|&(name, state)| (name, part, state.map(|state| state.map))));
        }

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
        mesh.part_groups.push(ordinal);
        mesh.part_shaders.push(material.surface.shader);
        if let Some(color) = material.surface.plain_color {
            mesh.plain_colors.push((mesh.parts.len(), color));
        }
        let uses = &mut mesh.diffuse_uses;
        uses.parts
            .extend((material.surface.diffuse_use).map(|diffuse| (mesh.parts.len(), diffuse)));
        let states = material.diffuse_states.iter();
        uses.states
            .extend(states.map(|&(name, diffuse)| (name, mesh.parts.len(), diffuse)));
        if let Some(blend) = material.surface.blend {
            mesh.blends.push((mesh.parts.len(), blend));
        }
        let states = material.blend_states.iter();
        mesh.blend_states
            .extend(states.map(|&(name, blend)| (name, mesh.parts.len(), blend)));
        if let Some(overlay) = material.surface.overlay {
            mesh.part_overlays.resize(mesh.parts.len(), None);
            mesh.part_overlays.push(Some(overlay));
        }
        if let Some(indicator) = material.surface.indicator {
            mesh.indicators.push((mesh.parts.len(), indicator));
        }
        if let Some(anim) = material.surface.animation {
            if let Some(part) =
                super::ParticleAnimation::read(mesh.parts.len(), base, anim, &format, stream)?
            {
                mesh.particle_animations.push(part);
            }
        }
        if let Some(jet) = material.surface.jet {
            mesh.particle_jets.push(super::ParticleJet::read(
                mesh.parts.len(),
                base,
                jet,
                &format,
                stream,
            )?);
        }
        let full_bright_material = |surface: FullBright| FullBrightMaterial {
            bloom_factor: surface.bloom_factor,
            diffuse: surface.diffuse,
            has_color,
            vertex_color_scale: color.and(surface.vertex_color_scale),
            alpha_threshold: surface.alpha_threshold,
        };
        if let Some(surface) = full_bright {
            mesh.part_full_bright.resize_with(mesh.parts.len(), || None);
            mesh.part_full_bright
                .push(Some(full_bright_material(surface)));
        }
        mesh.full_bright_states.extend(
            bright_states
                .iter()
                .map(|&(name, state)| (name, mesh.parts.len(), state.map(full_bright_material))),
        );
        // A damaged state leaves the model with its default triangles.
        for &(name, range) in group
            .geometry_states
            .iter()
            .filter(|_| group.primitive == 3)
        {
            if let Ok(indices) = mlod::state_indices(&index, &group, range) {
                mesh.geometry_states.push(GeometryState {
                    name,
                    part: mesh.parts.len(),
                    indices: indices.into_iter().map(|index| base + index).collect(),
                });
            }
        }
        mesh.parts.push(MeshPart {
            name: group.name,
            flags: group.flags,
            indices: start..mesh.indices.len(),
            materials: material.materials,
            textures: material.textures,
        });
    }
    if !room.parts.is_empty() {
        room.uvs.resize(mesh.positions.len(), [0.; 2]);
        mesh.lit_room = Some(Box::new(room));
    }
    if let Some(glow) = &mut mesh.glow {
        glow.uvs.resize(mesh.positions.len(), [0.; 2]);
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

pub(super) fn rebasing_offset(indices: &[u32], group: &mlod::Group) -> Result<u32, Error> {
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

/// Its implicit declaration has two short4 channels. The fourth position
/// component is a joint index, not the position divisor used by regular meshes.
fn append_drop_shadow(mesh: &mut Mesh, stream: &[u8], count: usize) -> Result<(), Error> {
    let vertices = stream.chunks_exact(16);
    if !vertices.remainder().is_empty() || vertices.len() != count {
        return Err(Error::Invalid("DropShadow vertex stride"));
    }
    mesh.positions.try_reserve(count)?;
    mesh.normals.try_reserve(count)?;
    mesh.uvs.try_reserve(count)?;
    for vertex in vertices {
        let word = |n: usize| f32::from(i16::from_le_bytes([vertex[2 * n], vertex[2 * n + 1]]));
        let offset = word(7) / 511.;
        if offset != 0. {
            mesh.drop_shadow_offsets.resize(mesh.positions.len(), 0.);
            mesh.drop_shadow_offsets.push(offset);
        }
        mesh.positions
            .push([word(0), word(1), word(2)].map(|value| value / 511.));
        mesh.normals.push([0.; 3]);
        mesh.uvs
            .push([word(4), word(5)].map(|value| value / 32767.));
    }
    if !mesh.vertex_colors.is_empty() {
        mesh.vertex_colors.resize(mesh.positions.len(), [1.; 3]);
    }
    Ok(())
}

fn append_vertices(
    mesh: &mut Mesh,
    format: &vrtf::Layout,
    stream: &[u8],
    material: &Material,
    color: Option<&vrtf::Element>,
    count: usize,
) -> Result<(), Error> {
    let position = format.channel(0).ok_or(Error::Invalid("VRTF position"))?;
    let normal = format.channel(1);
    let uv = format.channel(2);
    mesh.positions.try_reserve(count)?;
    mesh.normals.try_reserve(count)?;
    mesh.uvs.try_reserve(count)?;
    if color.is_some() && mesh.vertex_colors.is_empty() {
        mesh.vertex_colors.try_reserve(mesh.positions.len())?;
        mesh.vertex_colors.resize(mesh.positions.len(), [1.0; 3]);
    }
    let retain_colors = color.is_some() || !mesh.vertex_colors.is_empty();
    if retain_colors {
        mesh.vertex_colors.try_reserve(count)?;
    }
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
        if retain_colors {
            let rgb = color
                .map(|entry| entry.decode_color(vertex))
                .transpose()?
                .unwrap_or([1.0; 3]);
            mesh.vertex_colors.push(rgb);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_drop_shadow_preserves_joint_independent_position_uv_and_offset() -> Result<(), Error>
    {
        let mut mesh = Mesh {
            positions: vec![[0.; 3]],
            normals: vec![[0.; 3]],
            uvs: vec![[0.; 2]],
            vertex_colors: vec![[0.5; 3]],
            ..Default::default()
        };
        let bytes: Vec<_> = [-511_i16, 1, 1022, 4, 32767, -32767, 0, 17]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect();
        append_drop_shadow(&mut mesh, &bytes, 1)?;
        assert_eq!(mesh.positions[1], [-1., 1. / 511., 2.]);
        assert_eq!(mesh.uvs[1], [1., -1.]);
        assert_eq!(mesh.drop_shadow_offsets, [0., 17. / 511.]);
        assert_eq!(mesh.vertex_colors[1], [1.; 3]);
        assert!(append_drop_shadow(&mut mesh, &bytes[..8], 1).is_err());
        Ok(())
    }

    #[test]
    fn full_bright_colors_are_bgra_and_other_vertices_remain_white() -> Result<(), Error> {
        let mut mesh = Mesh::default();
        let mut layout = vrtf::Layout {
            stride: 16,
            elements: vec![
                vrtf::Element {
                    usage: 0,
                    index: 0,
                    format: 2,
                    offset: 0,
                },
                vrtf::Element {
                    usage: 6,
                    index: 1,
                    format: 5,
                    offset: 12,
                },
                vrtf::Element {
                    usage: 6,
                    index: 0,
                    format: 5,
                    offset: 12,
                },
            ],
        };
        let mut vertex = [0; 16];
        vertex[12..].copy_from_slice(&[17, 61, 207, 87]);
        let material = Material::default();
        append_vertices(&mut mesh, &layout, &vertex, &material, None, 1)?;
        assert!(mesh.vertex_colors.is_empty());
        let (has_color, color) = layout.color0();
        assert!(has_color);
        let color = color.expect("COLOR0");
        assert_eq!(color.index, 0);
        assert!(color.decode_color(&vertex[..15]).is_err());
        append_vertices(&mut mesh, &layout, &vertex, &material, Some(color), 1)?;
        append_vertices(&mut mesh, &layout, &vertex, &material, None, 1)?;
        assert_eq!(mesh.vertex_colors.len(), mesh.positions.len());
        assert_eq!(
            mesh.vertex_colors,
            [[1.0; 3], [207., 61., 17.].map(|c| c / 255.), [1.0; 3]]
        );

        layout.elements[2].offset = 13;
        let (has_color, color) = layout.color0();
        assert!(has_color);
        assert!(color.is_none());
        append_vertices(&mut mesh, &layout, &vertex, &material, color, 1)?;
        assert_eq!(mesh.vertex_colors.len(), mesh.positions.len());
        assert_eq!(mesh.vertex_colors[3], [1.0; 3]);
        Ok(())
    }

    #[test]
    fn distinguishes_missing_vertex_colors_from_unusable_authored_scale() {
        let full_bright = |has_color, vertex_color_scale| {
            Some(FullBrightMaterial {
                bloom_factor: None,
                diffuse: None,
                has_color,
                vertex_color_scale,
                alpha_threshold: None,
            })
        };
        let mesh = Mesh {
            part_full_bright: vec![
                None,
                full_bright(false, None),
                full_bright(true, None),
                full_bright(true, Some([0.0; 3])),
            ],
            ..Mesh::default()
        };
        assert_eq!(mesh.part_full_bright_tint(0), None);
        assert_eq!(mesh.part_full_bright_tint(1), Some([1.0; 3]));
        assert_eq!(mesh.part_vertex_color_scale(1), None);
        assert_eq!(mesh.part_full_bright_tint(2), None);
        assert_eq!(mesh.part_full_bright_tint(3), Some([0.0; 3]));
        assert_eq!(mesh.part_vertex_color_scale(3), Some([0.0; 3]));
    }
}
