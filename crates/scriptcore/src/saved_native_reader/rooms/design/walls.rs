//! Wall, fence and floor-trim edges. Each wall face uses its own product
//! and preset binding. Fences and trims are styled as one whole segment.

use super::*;
use crate::design::swap;

pub(super) struct Finishes {
    structural: BTreeMap<u32, lot::WallEdgeAttributes>,
    products: BTreeMap<u16, lot::FinishPaletteEntry<1>>,
    bindings: BTreeMap<u32, lot::WallEdgeAttributes>,
    presets: BTreeMap<u16, lot::FinishPaletteEntry<1>>,
    edges: BTreeMap<u32, u16>,
    styles: BTreeMap<u16, lot::FinishPaletteEntry<4>>,
    keys: BTreeMap<u16, Tgi>,
}

impl Finishes {
    pub(super) fn read(lot: &Lot<'_>, kind: u32) -> Option<Self> {
        let attributes = |group| {
            lot::parse_wall_edge_attributes(&lot.data(types::LOT_WALL_ATTRIBUTES, group)?).ok()
        };
        let palette = |group| lot::parse_wall_finish_palette(&lot.data(0xf12e_5e12, group)?).ok();
        let (mapping, table) = match kind {
            FENCE => (0x003b_166c, 0x003b_1255),
            EDGE => (0x000d_22a0, 0x000d_2507),
            _ => (0, 0),
        };
        let (edges, styles) = if mapping == 0 {
            (BTreeMap::new(), BTreeMap::new())
        } else {
            let edges = lot
                .data(0x0a0c_e7a9, mapping)
                .as_deref()
                .map(lot::parse_edge_finishes)
                .transpose()
                .ok()?;
            let styles = lot
                .data(0x0553_ead4, table)
                .as_deref()
                .map(lot::parse_floor_finish_palette)
                .transpose()
                .ok()?;
            (edges.unwrap_or_default(), styles.unwrap_or_default())
        };
        Some(Self {
            structural: attributes(0x002f_dacf)?,
            products: palette(0x002e_7df7).unwrap_or_default(),
            bindings: attributes(0x00dd_33e4).unwrap_or_default(),
            presets: palette(0x00dd_3460).unwrap_or_default(),
            edges,
            styles,
            keys: lot.keys()?,
        })
    }

    pub(super) fn wall(&self, edge: u32) -> Option<Tgi> {
        self.keys
            .get(&self.structural.get(&edge)?.metadata)
            .copied()
    }

    pub(super) fn face(&self, kind: u32, edge: u32, side: usize) -> Option<(Tgi, Tgi)> {
        let key = |n: &u16| self.keys.get(n).copied().unwrap_or(EMPTY);
        let structure = self.structural.get(&edge);
        let catalog = structure.map(|s| key(&s.metadata)).unwrap_or(EMPTY);
        if kind == WALL {
            if catalog.type_id != oh_formats::catalog_wall::TYPE {
                return None;
            }
            let product = self
                .products
                .get(&structure?.sides[side])
                .map(|row| key(&row.key_ordinals[0]));
            let preset = self
                .bindings
                .get(&edge)
                .and_then(|a| self.presets.get(&a.sides[side]))
                .map(|row| key(&row.key_ordinals[0]));
            return Some((product.unwrap_or(EMPTY), preset.unwrap_or(EMPTY)));
        }
        let style = self.edges.get(&edge).and_then(|n| self.styles.get(n));
        let product = if kind == FENCE {
            if catalog.type_id != objd::build::FENCE {
                return None;
            }
            catalog
        } else {
            key(&style?.key_ordinals[0])
        };
        let preset = style.map(|row| key(&row.key_ordinals[3])).unwrap_or(EMPTY);
        Some((product, preset))
    }
}

pub(super) fn wall(
    lot: &Lot<'_>,
    kind: u32,
    point: [f32; 2],
    level: i32,
    flood: bool,
    paint: bool,
) -> Option<Source> {
    let group = if kind == EDGE {
        0x002e_7b01
    } else {
        0x002e_7b1e
    };
    let graph = lot::parse_walls(&lot.data(types::LOT_WALL, group)?).ok()?;
    let finishes = Finishes::read(lot, kind)?;
    let mut nearest = None;
    let mut distance = f32::INFINITY;
    for edge in &graph.edges {
        let [a, b] = edge.vertices.map(|v| &graph.vertices[&v]);
        if a.floor != level || b.floor != level {
            continue;
        }
        let (d, side) = projection(point, a.position, b.position);
        if d > 0.25 || d >= distance {
            continue;
        }
        let side = if kind == WALL { side } else { 0 };
        let Some((product, preset)) = finishes.face(kind, edge.id, side) else {
            continue;
        };
        let candidate = lot.source_for(
            kind,
            Piece::Edge {
                edge: edge.id,
                side,
            },
            product,
            preset,
        );
        if !paint
            && (swap::finish_key(candidate.target) == Some(EMPTY)
                || product == EMPTY && preset == EMPTY && !swap::has_finish(candidate.target))
        {
            continue;
        }
        nearest = Some((candidate, edge, side));
        distance = d;
    }
    let (mut source, first, side) = nearest?;
    if !flood {
        return Some(source);
    }
    let applied = swap::finish_key(source.target);
    let mut links = BTreeMap::<u32, Vec<(u32, Target)>>::new();
    for edge in &graph.edges {
        if edge
            .vertices
            .iter()
            .any(|v| graph.vertices[v].floor != level)
        {
            continue;
        }
        for face in 0..if kind == WALL { 2 } else { 1 } {
            if kind == WALL && edge.labels[face] != first.labels[side] {
                continue;
            }
            let Some(base) = finishes.face(kind, edge.id, face) else {
                continue;
            };
            let target = Target {
                piece: Piece::Edge {
                    edge: edge.id,
                    side: face,
                },
                ..source.target
            };
            if swap::finish_key(target) != applied
                || (applied.is_none() && base != (source.product, source.preset))
            {
                continue;
            }
            let [a, b] = edge.vertices;
            links.entry(a).or_default().push((b, target));
            links.entry(b).or_default().push((a, target));
        }
    }
    let mut visited = BTreeSet::new();
    let mut selected = BTreeSet::new();
    let mut queue = VecDeque::from(first.vertices);
    while let Some(vertex) = queue.pop_front() {
        if !visited.insert(vertex) {
            continue;
        }
        for &(other, target) in links.get(&vertex).into_iter().flatten() {
            if selected.insert(target) {
                queue.push_back(other);
            }
        }
    }
    source.targets = selected.into_iter().collect();
    Some(source)
}
