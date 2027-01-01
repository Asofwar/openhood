//! Keep the opaque roof header and unrelated pieces byte-for-byte.
use super::{bytes, ensure, lot, types, Context, Result, Tgi, Workspace};
use crate::{catalog_products::lists, resources::read_installed_resource};
use oh_formats::objd;
use oh_world::lot_roof::{constructed_kind, contains, RoofShape};

const PIECE: usize = 34;

fn endpoints(shape: RoofShape) -> Vec<[[i32; 2]; 2]> {
    let [a, b] = [shape.start, shape.end].map(|p| p.map(|n| n.round() as i32));
    let x = (a[0] - b[0]).abs();
    let z = (a[1] - b[1]).abs();
    let turned = matches!(shape.kind, 2 | 19);
    let horizontal = (x > z || (x == z && shape.square_ridge_x)) ^ turned;
    let sides = if horizontal {
        [[[a[0], a[1]], [a[0], b[1]]], [[b[0], a[1]], [b[0], b[1]]]]
    } else {
        [[[a[0], a[1]], [b[0], a[1]]], [[a[0], b[1]], [b[0], b[1]]]]
    };
    match shape.kind {
        1 | 2 | 18 | 19 => sides.into(),
        3 | 20 => {
            let high = if horizontal {
                [[a[0], b[1]], b]
            } else {
                [[b[0], a[1]], b]
            };
            vec![sides[0], sides[1], high]
        }
        6 => vec![if horizontal {
            [[a[0], b[1]], b]
        } else {
            [[b[0], a[1]], b]
        }],
        _ => Vec::new(),
    }
}

fn piece_shape(piece: &lot::RoofPiece, roof: &lot::Roof, kind: u32) -> RoofShape {
    RoofShape {
        kind,
        start: piece.start,
        end: piece.end,
        rise: piece.height,
        square_ridge_x: roof.square_ridge_x,
    }
}

impl Workspace {
    pub(in crate::saved_native_reader::tool_edit) fn roof_pattern(
        &mut self,
        product: Tgi,
    ) -> Result<()> {
        ensure!(
            product.type_id == types::ROOF_PATTERN,
            "invalid roof material"
        );
        objd::parse_roof_pattern(&read_installed_resource(product)?)?;
        let material = self.ordinal(product)?;
        let data = self.stream(self.key(types::LOT_ROOF, 0))?;
        lot::parse_roof(data)?;
        data[4..6].copy_from_slice(&material.to_le_bytes());
        Ok(())
    }

    fn hit_roof(&self, point: [f32; 2]) -> Result<(usize, lot::RoofPiece, RoofShape)> {
        let data = bytes(&self.package, self.key(types::LOT_ROOF, 0))?.context("missing roof")?;
        let roof = lot::parse_roof(&data)?;
        let keys = lot::parse_key_table(&self.key_data)?.keys;
        let mut kinds = crate::roof_volumes::Kinds::with_keys(self.lot, keys);
        let size = self.size.map(|n| n as f32);
        let mut best = None;
        for (i, piece) in roof.pieces.iter().enumerate() {
            let kind = kinds.kind(&self.package, piece.shape_ref);
            if kind == 0 {
                continue;
            }
            let mut shape = piece_shape(piece, &roof, kind);
            shape.kind = constructed_kind(shape);
            if !contains(shape, size, point, true) {
                continue;
            }
            let level = piece.floors[0];
            if best
                .as_ref()
                .map_or(true, |(_, _, previous)| level >= *previous)
            {
                best = Some((i, shape, level));
            }
        }
        let (index, shape, _) = best.context("no roof at pick")?;
        let offset = data.len() - (roof.pieces.len() - index) * PIECE;
        let piece = roof
            .pieces
            .into_iter()
            .nth(index)
            .context("missing selected roof")?;
        Ok((offset, piece, shape))
    }

    pub(in crate::saved_native_reader::tool_edit) fn pitch(
        &mut self,
        point: [f32; 2],
        delta: f32,
    ) -> Result<()> {
        let (offset, piece, shape) = self.hit_roof(point)?;
        ensure!(
            !matches!(shape.kind, 4 | 8 | 16 | 17 | 27..=30),
            "fixed roof pitch"
        );
        let [x, z] = [0, 1].map(|i| (piece.end[i] - piece.start[i]).abs());
        let run = x.min(z).max(1.);
        let rise = (piece.height + delta / run).clamp(
            15f32.to_radians().tan() * 0.5,
            75f32.to_radians().tan() * 0.5,
        );
        let data = self.stream(self.key(types::LOT_ROOF, 0))?;
        data[offset + 30..offset + PIECE].copy_from_slice(&rise.to_le_bytes());
        Ok(())
    }

    fn gables(&mut self, shape: RoofShape, level: i32, remove: bool) -> Result<()> {
        let ends = endpoints(shape);
        if ends.is_empty() {
            return Ok(());
        }
        let Some(product) = lists::wall_product(2) else {
            return Ok(());
        };
        let graph_key = self.key(types::LOT_WALL, crate::save_handles::WALL_QUERY_GRAPH_GROUP);
        let Some(graph) = bytes(&self.package, graph_key)? else {
            return Ok(());
        };
        let graph = lot::parse_walls(&graph)?;
        let rows = bytes(
            &self.package,
            self.key(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf),
        )?
        .context("missing wall attributes")?;
        let attributes = lot::parse_wall_edge_attributes(&rows)?;
        let keys = lot::parse_key_table(&self.key_data)?.keys;
        for [a, b] in ends {
            let step = [0, 1].map(|i| (b[i] - a[i]).signum());
            let mut from = a;
            while from != b {
                let to = [0, 1].map(|i| from[i] + step[i]);
                let existing = graph.edges.iter().find(|edge| {
                    let pair = edge.vertices.map(|id| &graph.vertices[&id]);
                    let points = pair.map(|v| v.position);
                    pair.iter().all(|v| v.floor == level)
                        && [[from, to], [to, from]]
                            .iter()
                            .any(|expected| points == expected.map(|p| p.map(|v| v as f32)))
                });
                let attic = existing
                    .and_then(|e| attributes.get(&e.id))
                    .and_then(|row| keys.get(&row.metadata))
                    .copied()
                    == Some(product);
                if (remove && attic) || (!remove && existing.is_none()) {
                    self.wall(from, to, level, (!remove).then_some(product))?;
                }
                from = to;
            }
        }
        Ok(())
    }

    pub(in crate::saved_native_reader::tool_edit) fn remove_roof(
        &mut self,
        point: [f32; 2],
    ) -> Result<()> {
        let (offset, piece, shape) = self.hit_roof(point)?;
        self.gables(shape, piece.floors[0], true)?;
        let data = self.stream(self.key(types::LOT_ROOF, 0))?;
        let count = lot::parse_roof(data)?.pieces.len();
        let first = data.len() - count * PIECE;
        data.drain(offset..offset + PIECE);
        data[first - 4..first].copy_from_slice(&u32::try_from(count - 1)?.to_le_bytes());
        Ok(())
    }

    pub(in crate::saved_native_reader::tool_edit) fn roof(
        &mut self,
        points: [[f32; 2]; 2],
        level: i32,
        product: Tgi,
    ) -> Result<()> {
        self.layer(level)?;
        ensure!(
            level >= 0 && product.type_id == types::ROOF_STYLE,
            "invalid roof product or level"
        );
        let style = objd::parse_roof_style(&read_installed_resource(product)?)?;
        let [start, end] = points.map(|p| p.map(f32::round));
        let [dx, dz] = [0, 1].map(|i| (start[i] - end[i]).abs());
        if style.flags & 2 != 0 {
            ensure!((dx + dz) % 2. == 0. && dx != dz, "degenerate diagonal roof");
            let [x, z] = [0, 1].map(|i| (start[i] + end[i]) * 0.5);
            let radius = dx.max(dz) * 0.5;
            ensure!(
                x >= radius
                    && z >= radius
                    && x + radius <= self.size[0] as f32
                    && z + radius <= self.size[1] as f32,
                "diagonal roof outside lot"
            );
        } else {
            ensure!(dx > 0. && dz > 0., "empty roof footprint");
        }
        if style.kind == 16 {
            self.roof_tool = true;
            let floor = style
                .default_floor
                .filter(|k| k.type_id == oh_formats::catalog_wall::FINISH_TYPE)
                .unwrap_or_else(oh_world::lot_roof::flat_finish_key);
            for x in start[0].min(end[0]) as u32..start[0].max(end[0]) as u32 {
                for z in start[1].min(end[1]) as u32..start[1].max(end[1]) as u32 {
                    self.floor([x, z], level, 15, Some(floor))?;
                }
            }
            return Ok(());
        }
        let key = self.key(types::LOT_ROOF, 0);
        let roof = lot::parse_roof(self.stream(key)?)?;
        let id = roof
            .pieces
            .iter()
            .map(|p| p.id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .context("roof ID overflow")?;
        let shape_ref = self.ordinal(product)?;
        let rise = if roof.default_height > 0. {
            roof.default_height
        } else {
            style.default_slope * 0.5
        };
        let shape = RoofShape {
            kind: style.kind,
            start,
            end,
            rise,
            square_ridge_x: roof.square_ridge_x,
        };
        self.gables(shape, level, false)?;
        let count = u32::try_from(roof.pieces.len() + 1)?;
        let data = self.stream(key)?;
        let first = data.len() - PIECE * roof.pieces.len();
        if roof.default_height <= 0. {
            data[8..12].copy_from_slice(&rise.to_le_bytes());
        }
        data[first - 4..first].copy_from_slice(&count.to_le_bytes());
        data.extend(id.to_le_bytes());
        for [x, z] in [start, end] {
            data.extend(x.to_le_bytes());
            data.extend(z.to_le_bytes());
            data.extend(level.to_le_bytes());
        }
        data.extend(shape_ref.to_le_bytes());
        data.extend(rise.to_le_bytes());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::Package;

    #[test]
    fn gable_edges_follow_the_ridge_and_its_tie_breaker() {
        let mut s = RoofShape {
            kind: 1,
            start: [2., 3.],
            end: [9., 7.],
            rise: 0.5,
            square_ridge_x: true,
        };
        assert_eq!(endpoints(s)[0], [[2, 3], [2, 7]]);
        s.kind = 2;
        assert_eq!(endpoints(s)[0], [[2, 3], [9, 3]]);
        s.end = [6., 7.];
        s.square_ridge_x = false;
        assert_eq!(endpoints(s)[0], [[2, 3], [2, 7]]);
        s.kind = 5;
        assert!(endpoints(s).is_empty());
    }

    /// A 12 by 12 lot with one roof over tiles 2 to 10, whose product key is
    /// `own`, and a save with these roof products.
    fn workspace(own: Tgi, products: &[(Tgi, u32)]) -> Workspace {
        use crate::route_search::geometry::tests::Fixture;
        const LOT: u64 = 73;
        let words = |values: &[u32]| -> Vec<u8> {
            values
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect()
        };
        let mut key_data = vec![3, 0, 0];
        key_data.extend(words(&[1, own.type_id, own.group]));
        key_data.extend(own.instance.to_le_bytes());
        key_data.extend(1_u16.to_le_bytes());
        let [near, far, rise] = [2_f32, 10., 0.5].map(f32::to_bits);
        let mut roof = words(&[5, 0, rise, 0, 0]);
        roof.push(1);
        roof.extend(words(&[1, 1, near, near, 1, far, far, 1]));
        roof.extend(1_u16.to_le_bytes());
        roof.extend(rise.to_le_bytes());
        let mut writer = oh_dbpf::PackageWriter::new();
        let key = Tgi {
            type_id: types::LOT_ROOF,
            group: 0,
            instance: LOT,
        };
        writer.add(key, &roof, false).unwrap();
        for &(key, kind) in products {
            let style = words(&[2, 24, 0, kind, 0, 0, rise, 0]);
            writer.add(key, &style, false).unwrap();
        }
        let mut geometry = Fixture::on_floor(0);
        geometry.leaf(0, &[]);
        let bytes = geometry.bytes();
        let plot = oh_formats::lot_routing::parse(&bytes).unwrap();
        let package = std::sync::Arc::new(Package::from_bytes(writer.finish().unwrap()).unwrap());
        Workspace {
            lot: LOT,
            roof_tool: true,
            stair: None,
            base: package.clone(),
            package,
            added: None,
            basin: Default::default(),
            dug: Default::default(),
            plot: plot.placement(),
            size: [12; 2],
            levels: [0, 2],
            version: 69,
            buildable: true,
            houseboat: false,
            heights: Vec::new(),
            keys: Default::default(),
            key_data,
            old_count: 1,
            key_additions: Vec::new(),
            streams: Default::default(),
            rooms: Default::default(),
            walls: Vec::new(),
            posts: Vec::new(),
            floor_palette: None,
        }
    }

    #[test]
    fn the_roof_tool_picks_a_roof_without_a_product_as_a_gable() {
        let own = Tgi {
            type_id: types::ROOF_STYLE,
            group: 0,
            instance: 5,
        };
        let gable = oh_world::lot_roof::missing_style_key();
        let pick = |own, products: &[_], point| {
            let work = workspace(own, products);
            work.hit_roof(point).ok().map(|(_, _, shape)| shape.kind)
        };
        let middle = [6., 6.];
        assert_eq!(pick(own, &[(own, 5), (gable, 1)], middle), Some(5));
        assert_eq!(pick(own, &[(gable, 1)], middle), Some(1));
        let none = Tgi {
            type_id: 0,
            instance: 0,
            ..own
        };
        assert_eq!(pick(none, &[(gable, 1)], middle), Some(1));
        assert_eq!(pick(own, &[(gable, 1)], [0.5, 0.5]), None);
    }
}
