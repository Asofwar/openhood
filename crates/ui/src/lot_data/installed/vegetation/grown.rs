//! The branches, fronds and leaves of a plant kind, grown from its definition.
use std::ops::Range;

use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::speedtree::{self, Detail, Recipe};
use oh_render::preview::PlantVertex;

/// Texture alpha, out of 255, that a level cuts away before it dissolves.
const CUTOUT: f32 = 84.;

/// Triangles of one plant kind with all its levels of detail.
pub(crate) struct Grown {
    recipe: Recipe,
    pub(crate) vertices: Vec<PlantVertex>,
    pub(crate) indices: Vec<u32>,
    branches: Vec<Range<u32>>,
    fronds: Vec<Range<u32>>,
    leaves: Vec<Range<u32>>,
    /// Bark and atlas. Branches without bark are left out.
    pub(crate) textures: [Option<Tgi>; 2],
}

/// Triangles to draw at one distance.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Portion {
    pub(crate) indices: Range<u32>,
    pub(crate) bark: bool,
    /// Texture alpha below which a texel is cut away.
    pub(crate) threshold: f32,
}

impl Grown {
    /// Grows the plant. `None` when a texture is missing that it cannot do without.
    pub(crate) fn new(
        spt: &[u8],
        group: u32,
        exists: impl Fn(&Tgi) -> bool,
    ) -> Result<Option<Self>> {
        let recipe = speedtree::recipe(spt)?;
        let surface = speedtree::grow(&recipe)?.surface(&recipe)?;
        let textures = [&recipe.bark, &recipe.atlas.texture]
            .map(|path| speedtree::texture(path, group).filter(&exists));
        let mut branches = surface.branches;
        if textures[0].is_none() {
            branches.clear();
        }
        let filled = |parts: &[Range<u32>]| parts.iter().any(|part| !part.is_empty());
        let foliage = filled(&surface.fronds) || filled(&surface.leaves);
        if (foliage && textures[1].is_none()) || !(foliage || filled(&branches)) {
            return Ok(None);
        }
        let vertices = surface.vertices.into_iter().map(|vertex| PlantVertex {
            position: vertex.position,
            corner: vertex.corner,
            normal: vertex.normal,
            uv: vertex.uv,
            color: vertex.color,
        });
        Ok(Some(Self {
            recipe,
            vertices: vertices.collect(),
            indices: surface.indices,
            branches,
            fronds: surface.fronds,
            leaves: surface.leaves,
            textures,
        }))
    }

    /// Whether both grew from one definition with the same textures.
    pub(crate) fn is_like(&self, other: &Self) -> bool {
        self.recipe == other.recipe && self.textures == other.textures
    }

    /// Memory of the triangles.
    pub(crate) fn bytes(&self) -> usize {
        size_of_val(self.vertices.as_slice()) + size_of_val(self.indices.as_slice())
    }

    /// The parts for a [`speedtree::closeness`] and the share of the flat picture.
    pub(crate) fn portions(&self, closeness: f32) -> (Vec<Portion>, f32) {
        let Detail {
            branches,
            fronds,
            leaves: [near, far],
            picture,
        } = self.recipe.detail(closeness);
        let parts = [
            (branches, &self.branches, true),
            (fronds, &self.fronds, false),
            (near, &self.leaves, false),
            (far, &self.leaves, false),
        ];
        let portions = parts.into_iter().filter_map(|(level, ranges, bark)| {
            let (level, fade) = level.filter(|&(_, fade)| fade < 1.)?;
            let indices = ranges.get(level)?.clone();
            (!indices.is_empty()).then_some(Portion {
                indices,
                bark,
                threshold: (CUTOUT + (255. - CUTOUT) * fade) / 255.,
            })
        });
        (portions.collect(), picture)
    }
}
