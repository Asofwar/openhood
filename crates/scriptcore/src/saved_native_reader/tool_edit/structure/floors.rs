//! Four independently addressable triangles share a floor cell. A pattern
//! grid has vertex strides while its coverage mask may have tile strides.

use super::{bytes, ensure, lot, BTreeMap, Context, Result, Tgi, Workspace};
use oh_formats::lot::floors::{self, DeckFoundationLayer, FloorMask, FloorPatterns};

pub(super) const EMPTY: Tgi = Tgi {
    type_id: 0,
    group: 0,
    instance: 0,
};

pub(super) struct Palette {
    key: Tgi,
    rows: BTreeMap<u16, lot::FinishPaletteEntry<4>>,
}

impl Palette {
    fn read(work: &mut Workspace) -> Result<Self> {
        let key = work.key(0x0553_ead4, 0x0093_d9d1);
        let rows = lot::parse_floor_finish_palette(work.stream(key)?)?;
        Ok(Self { key, rows })
    }

    fn index(&mut self, keys: [u16; 4]) -> Result<u16> {
        if let Some((&id, _)) = self.rows.iter().find(|(_, row)| row.key_ordinals == keys) {
            return Ok(id);
        }
        let id = (1..u16::MAX)
            .find(|id| !self.rows.contains_key(id))
            .context("floor palette full")?;
        self.rows.insert(
            id,
            lot::FinishPaletteEntry {
                key_ordinals: keys,
                use_count: 0,
            },
        );
        Ok(id)
    }

    pub(super) fn write(self, work: &mut Workspace) -> Result<()> {
        let out = work.stream(self.key)?;
        out.truncate(20);
        out.extend(u32::try_from(self.rows.len())?.to_le_bytes());
        for (id, row) in self.rows {
            for key in row.key_ordinals {
                out.extend(key.to_le_bytes());
            }
            out.extend(u32::from(id).to_le_bytes());
            out.extend(row.use_count.to_le_bytes());
        }
        Ok(())
    }
}

fn cell([width, depth, count]: [u32; 3], [x, z]: [u32; 2], layer: u32) -> Result<usize> {
    ensure!(
        x < width && z < depth && layer < count,
        "tile outside lot grid"
    );
    Ok((layer as usize * width as usize + x as usize) * depth as usize + z as usize)
}

impl Workspace {
    pub(super) fn mask(&mut self, at: [u32; 2], layer: u32, sectors: u8, add: bool) -> Result<()> {
        let byte = self.mask_byte(at, layer)?;
        if add {
            *byte |= sectors & 15;
        } else {
            *byte &= !(sectors & 15);
        }
        Ok(())
    }

    fn mask_byte(&mut self, at: [u32; 2], layer: u32) -> Result<&mut u8> {
        let data = self.stream(floors::floor_mask_key(self.lot))?;
        let dimensions = FloorMask::parse(data)?.dimensions();
        Ok(&mut data[16 + cell(dimensions, at, layer)?])
    }

    pub(in crate::saved_native_reader::tool_edit) fn floor(
        &mut self,
        at: [u32; 2],
        level: i32,
        sectors: u8,
        product: Option<Tgi>,
    ) -> Result<()> {
        let layer = self.layer(level)?;
        if self.floor_palette.is_none() {
            self.floor_palette = Some(Palette::read(self)?);
        }
        let next = if let Some(key) = product {
            let empty = self.ordinal(EMPTY)?;
            let product = self.ordinal(key)?;
            self.floor_palette
                .as_mut()
                .context("missing floor palette")?
                .index([product, empty, empty, empty])?
        } else {
            0
        };
        let grid = self.stream(floors::floor_pattern_key(self.lot))?;
        let dims = FloorPatterns::parse(grid)?.dimensions();
        let base = 16 + 8 * cell(dims, at, layer)?;
        let mut changed = Vec::new();
        for sector in 0..4 {
            if sectors & (1 << sector) == 0 {
                continue;
            }
            let offset = base + 2 * sector;
            let old = u16::from_le_bytes([grid[offset], grid[offset + 1]]);
            if old == next {
                continue;
            }
            grid[offset..offset + 2].copy_from_slice(&next.to_le_bytes());
            changed.push(old);
        }
        let palette = self
            .floor_palette
            .as_mut()
            .context("missing floor palette")?;
        for old in changed {
            if let Some(row) = palette.rows.get_mut(&old) {
                row.use_count = row.use_count.saturating_sub(1);
            }
            if let Some(row) = palette.rows.get_mut(&next) {
                row.use_count = row.use_count.saturating_add(1);
            }
        }
        // Removing a finish at ground level exposes the terrain. Only an
        // explicit cutout is allowed to remove its support sectors.
        if level == 0 && product.is_none() {
            return Ok(());
        }
        self.mask(at, layer, sectors, product.is_some())?;
        if product.is_some() {
            // The high half of the byte tells that there is a floor at all.
            *self.mask_byte(at, layer)? |= sectors << 4;
        }
        Ok(())
    }

    /// The key number of the product that covers a sector.
    pub(super) fn covering(
        &mut self,
        [x, z]: [u32; 2],
        layer: u32,
        sector: usize,
    ) -> Result<Option<u16>> {
        let at = [i32::try_from(x)?, i32::try_from(z)?];
        let grid = self.stream(floors::floor_pattern_key(self.lot))?;
        let pattern = FloorPatterns::parse(grid)?.pattern(at, layer, sector);
        let pattern = pattern.context("tile outside floor patterns")?;
        if pattern == 0 {
            return Ok(None);
        }
        if self.floor_palette.is_none() {
            self.floor_palette = Some(Palette::read(self)?);
        }
        let palette = self.floor_palette.as_ref();
        let row = palette.and_then(|palette| palette.rows.get(&pattern));
        Ok(Some(row.map_or(0, |row| row.key_ordinals[0])))
    }

    /// Leaves the sectors as on a storey that never had a floor there.
    pub(super) fn no_slab(&mut self, at: [u32; 2], layer: u32, sectors: u8) -> Result<()> {
        let byte = self.mask_byte(at, layer)?;
        *byte = *byte & !(sectors << 4) | sectors;
        Ok(())
    }

    pub(in crate::saved_native_reader::tool_edit) fn cut_floor(
        &mut self,
        at: [u32; 2],
        level: i32,
        sectors: u8,
    ) -> Result<()> {
        self.floor(at, level, sectors, None)?;
        if level == 0 {
            let layer = self.layer(level)?;
            self.mask(at, layer, sectors, false)?;
        }
        Ok(())
    }

    pub(in crate::saved_native_reader::tool_edit) fn deck(
        &mut self,
        at: [u32; 2],
        level: i32,
        sectors: u8,
        product: Option<Tgi>,
    ) -> Result<()> {
        let layer = self.layer(level)?;
        let data = self.stream(floors::deck_foundation_key(self.lot))?;
        let dimensions = DeckFoundationLayer::parse(data)?.dimensions();
        let start = 16 + 16 * cell(dimensions, at, layer)?;
        let value = product.map_or(u32::MAX, |p| p.instance as u32);
        for sector in 0..4 {
            if sectors & (1 << sector) != 0 {
                data[start + sector * 4..start + sector * 4 + 4]
                    .copy_from_slice(&value.to_le_bytes());
            }
        }
        Ok(())
    }

    pub(in crate::saved_native_reader::tool_edit) fn basement(
        &mut self,
        at: [u32; 2],
        level: i32,
        enabled: bool,
    ) -> Result<()> {
        ensure!(level < 0, "basement level");
        let index = u32::try_from(-1i64 - i64::from(level))?;
        let key = floors::basement_mask_key(self.lot);
        if !self.streams.contains_key(&key) && bytes(&self.package, key)?.is_none() {
            // The lots of the first worlds are older than basements.
            if !enabled {
                return Ok(());
            }
            let header = [1, self.size[0], self.size[1], 0];
            let mask = header.iter().flat_map(|n: &u32| n.to_le_bytes()).collect();
            self.streams.insert(key, mask);
        }
        let data = self.stream(key)?;
        let [width, depth, layers] = FloorMask::parse_basement(data)?.dimensions();
        if index >= layers {
            if !enabled {
                return Ok(());
            }
            let target = index + 1;
            let size = usize::try_from(width)?
                .checked_mul(depth as usize)
                .and_then(|n| n.checked_mul(target as usize))
                .context("basement size")?;
            data[12..16].copy_from_slice(&target.to_le_bytes());
            data.resize(16 + size, 0);
        }
        let offset = 16 + cell([width, depth, index + 1], at, index)?;
        let was_dug = data[offset] & 15 != 0;
        if enabled {
            data[offset] |= 15;
        } else {
            data[offset] &= !15;
        }
        // An older edit may have left only the mark of a tile dug again.
        if enabled || was_dug {
            self.dug.insert((level, at));
        }
        Ok(())
    }

    pub(in crate::saved_native_reader::tool_edit) fn curve(
        &mut self,
        anchor: [f32; 2],
        size: [u32; 2],
        base_level: i32,
        direction: u32,
        asset: Tgi,
        interior: bool,
    ) -> Result<()> {
        ensure!(
            !size.contains(&0) && matches!(direction, 0 | 2 | 4 | 6),
            "invalid pool curve"
        );
        let key = lot::pools::resource_key(self.lot);
        let ordinal = self.ordinal(asset)?;
        if !self.streams.contains_key(&key) {
            let current = bytes(&self.package, key)?
                .unwrap_or_else(|| [1u32.to_le_bytes(), 0u32.to_le_bytes()].concat());
            self.streams.insert(key, current);
        }
        let raw = self.stream(key)?;
        let count = lot::pools::parse(raw)?.len();
        raw[4..8].copy_from_slice(&u32::try_from(count + 1)?.to_le_bytes());
        for value in anchor {
            raw.extend(value.to_le_bytes());
        }
        raw.extend(base_level.to_le_bytes());
        for side in size {
            raw.extend(side.to_le_bytes());
        }
        raw.extend(direction.to_le_bytes());
        raw.extend(ordinal.to_le_bytes());
        raw.push(u8::from(interior));
        Ok(())
    }
}
