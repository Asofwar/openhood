//! Rebuild spatial layers in the target lot frame. Resource indices and
//! graph edge IDs stay intact, so materials and wall sides retain their keys.
use super::fit::Fit;
use oh_dbpf::Tgi;
use oh_formats::{lot, types};

const DECKS: u32 = 0x0093_d6d6;
const FLOOR_MASK: u32 = 0x0093_d6a5;

fn word(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*data.get(at..)?.first_chunk()?))
}

impl Fit {
    fn graph_point(self, data: &mut [u8], offset: usize) -> Option<()> {
        let x = f32::from_bits(word(data, offset)?);
        let z = f32::from_bits(word(data, offset + 4)?);
        let [u, v] = self.point([x, z]);
        data.get_mut(offset..offset + 4)?
            .copy_from_slice(&u.to_le_bytes());
        data.get_mut(offset + 4..offset + 8)?
            .copy_from_slice(&v.to_le_bytes());
        Some(())
    }

    pub(super) fn layer(
        self,
        k: Tgi,
        bytes: &[u8],
        target: Option<&[u8]>,
        levels: [i32; 2],
    ) -> Option<Vec<u8>> {
        let mut data = bytes.to_vec();
        match k.type_id {
            types::LOT_WALL => {
                let walls = lot::parse_walls(bytes).ok()?;
                if walls.grid_size != self.source.map(|n| n + 1) {
                    return None;
                }
                for (field, value) in data[8..16].chunks_exact_mut(4).zip(self.target) {
                    field.copy_from_slice(&(value + 1).to_le_bytes());
                }
                for n in 0..walls.vertices.len() {
                    self.graph_point(&mut data, 36 + n * 16)?;
                }
            }
            types::LOT_ROOF => {
                let roof = lot::parse_roof(bytes).ok()?;
                if self.turn % 2 == 1 {
                    let dir = if word(bytes, 0)? < 5 { 16 } else { 20 };
                    data[dir] = u8::from(!roof.square_ridge_x);
                }
                let start = data.len().checked_sub(roof.pieces.len() * 34)?;
                for n in 0..roof.pieces.len() {
                    self.graph_point(&mut data, start + 34 * n + 4)?;
                    self.graph_point(&mut data, start + 34 * n + 16)?;
                }
            }
            _ if k == lot::pools::resource_key(k.instance) => {
                let curves = lot::pools::parse(bytes).ok()?;
                let start = data.len().checked_sub(curves.len() * 27)?;
                for (n, curve) in curves.iter().enumerate() {
                    self.graph_point(&mut data, start + 27 * n)?;
                    let direction = (curve.direction + 2 * u32::from(self.turn)) % 8;
                    data.get_mut(start + 27 * n + 20..)?
                        .get_mut(..4)?
                        .copy_from_slice(&direction.to_le_bytes());
                }
            }
            types::LOT_TERRAIN_PAINT => return self.paint(bytes),
            types::LOT_GRID => return self.regrid(k.group, bytes, target, levels, false),
            0x05ff_6ba4 if k.group == 0x00ff_2067 => {
                return self.regrid(k.group, bytes, target, levels, true)
            }
            _ => {}
        }
        Some(data)
    }

    fn regrid(
        self,
        group: u32,
        bytes: &[u8],
        target: Option<&[u8]>,
        levels: [i32; 2],
        water: bool,
    ) -> Option<Vec<u8>> {
        let mut size = [word(bytes, 4)?, word(bytes, 8)?];
        if word(bytes, 0)? != 1 {
            return None;
        }
        let vertex = size == self.source.map(|v| v + 1);
        if !vertex && size != self.source {
            return None;
        }
        let [w, d] = size;
        let (header, layers) = if water {
            (12, 1)
        } else {
            (16, word(bytes, 12)?)
        };
        size = self.target.map(|v| v + u32::from(vertex));
        let [tw, td] = size;
        let mut result = bytes.get(..header)?.to_vec();
        for (a, v) in result[4..12].chunks_exact_mut(4).zip(size) {
            a.copy_from_slice(&v.to_le_bytes());
        }
        let payload = bytes.get(header..)?;
        if layers == 0 {
            return payload.is_empty().then_some(result);
        }
        let count = layers.checked_mul(w)?.checked_mul(d)? as usize;
        let stride = payload.len().checked_div(count)?;
        if !matches!(stride, 1 | 2 | 4 | 8 | 16) || stride * count != payload.len() {
            return None;
        }
        let len = (layers.checked_mul(tw)?.checked_mul(td)? as usize).checked_mul(stride)?;
        let height = water || group == 0x0093_d6d4;
        if height && (!vertex || stride != 4) {
            return None;
        }
        result.try_reserve_exact(len).ok()?;
        // Beside the building the lot stays as it is without one: no deck, no
        // floor, and a floor mask that cuts nothing out.
        let fill = match group {
            DECKS => 0xff,
            FLOOR_MASK => 0x0f,
            _ => 0,
        };
        result.resize(header + len, fill);
        let plane = tw as usize * td as usize * stride;
        if group == FLOOR_MASK {
            let ground = plane * usize::try_from(levels[0].checked_neg()?).ok()?;
            result
                .get_mut(header + ground..)?
                .get_mut(..plane)?
                .fill(0xff);
        }
        if height {
            let target = target.filter(|v| word(v, 4) == Some(tw) && word(v, 8) == Some(td))?;
            let retained = target.get(header..)?;
            let ground = if water {
                0
            } else {
                usize::try_from(levels[1].checked_neg()?).ok()?
            };
            let start = plane.checked_mul(ground)?;
            let dest = if water {
                0
            } else {
                plane.checked_mul(usize::try_from(levels[0].checked_neg()?).ok()?)?
            };
            result
                .get_mut(header + dest..)?
                .get_mut(..plane)?
                .copy_from_slice(retained.get(start..)?.get(..plane)?);
        }
        for layer in 0..layers {
            for x in 0..w {
                for z in 0..d {
                    let [i, j] = self.grid([x, z], 1, vertex);
                    let a = ((layer * w + x) * d + z) as usize * stride;
                    let b = header + ((layer * tw + i) * td + j) as usize * stride;
                    let input = payload.get(a..a + stride)?;
                    let output = result.get_mut(b..b + stride)?;
                    output.copy_from_slice(input);
                    if height {
                        let h = f32::from_bits(word(input, 0)?) + self.rise;
                        if !h.is_finite() {
                            return None;
                        }
                        output.copy_from_slice(&h.to_le_bytes());
                    } else if matches!(group, FLOOR_MASK | 0x002e_2c5c) && stride == 1 {
                        let shift = self.turn;
                        let low = input[0] & 15;
                        output[0] = input[0] & 0xf0 | (low >> shift | low << (4 - shift)) & 15;
                    } else if stride >= 8 {
                        output.rotate_left(usize::from(self.turn) * (stride / 4));
                    }
                }
            }
        }
        Some(result)
    }

    fn paint(self, data: &[u8]) -> Option<Vec<u8>> {
        let mask = lot::parse_terrain_mask(data).ok()?;
        if mask.size != self.source.map(|v| v * 4 + 1) {
            return None;
        }
        let [w, d] = self.target.map(|v| v.checked_mul(4)?.checked_add(1));
        let (w, d) = (w?, d?);
        let cols = w.div_ceil(4);
        let mut blocks = vec![[0u8; 16]; cols.checked_mul(d.div_ceil(4))? as usize];
        for z in 0..mask.size[1] {
            for x in 0..mask.size[0] {
                let [i, j] = self.grid([x, z], 4, true);
                blocks[(j / 4 * cols + i / 4) as usize][((j % 4) * 4 + i % 4) as usize] =
                    mask.sample(x, z)?;
            }
        }
        let mut selectors = Vec::new();
        let mut values = Vec::new();
        let mut explicit = Vec::new();
        for block in blocks {
            let selector = if block.iter().all(|&v| v == block[0]) {
                0x8000u16
            } else {
                let index = u16::try_from(explicit.len() / 16).ok()?;
                if index >= 0x8000 {
                    return None;
                }
                explicit.extend(block);
                index
            };
            selectors.extend(selector.to_le_bytes());
            values.push(block[0]);
        }
        let mut out = [1, w, d, explicit.len() as u32]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        out.extend(selectors);
        out.extend(values);
        out.extend(explicit);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lot::pools;

    /// The rounded corners of a pool turn with the building.
    #[test]
    fn a_curved_pool_edge_turns_with_the_building() {
        let mut table = [1_u32, 1].map(u32::to_le_bytes).concat();
        table.extend([3_f32, 1.].map(f32::to_le_bytes).concat());
        table.extend((-1_i32).to_le_bytes());
        table.extend([2_u32, 1, 6].map(u32::to_le_bytes).concat());
        table.extend([7, 0, 1]);
        let key = pools::resource_key(9);
        // The edge covers x 2..3 and z 1..3 of a lot of 5 by 3.
        for (turn, anchor, direction) in [
            (0, [3., 1.], 6),
            (1, [1., 2.], 0),
            (2, [2., 2.], 2),
            (3, [2., 3.], 4),
        ] {
            let target = if turn % 2 == 0 { [5, 3] } else { [3, 5] };
            let fit = Fit::new([5, 3], target, turn, 4).unwrap();
            let placed = fit.layer(key, &table, None, [0, 0]).unwrap();
            let [curve] = pools::parse(&placed).unwrap()[..] else {
                panic!("one edge")
            };
            assert_eq!((curve.anchor, curve.direction), (anchor, direction));
            assert_eq!((curve.size, curve.key_index), ([2, 1], 7));
        }
    }
}
