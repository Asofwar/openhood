//! PC world terrain texture table and block-compressed paint masks.

use std::{borrow::Cow, ops::Range};

use oh_dbpf::Tgi;

use super::{Error, Reader};
use crate::types;

/// PC world terrain texture table resource type.
pub const TEXTURES: u32 = 0x9063_660d;

/// The map dimensions and diffuse texture keys in world layer order.
pub struct LayerTable {
    pub size: [u32; 2],
    /// Terrain sample spacing in metres.
    pub spacing: u32,
    /// Vertical extent of the world in metres.
    pub max_height: u32,
    pub textures: Vec<Tgi>,
    /// Explicit material IDs, present when reading the full version 12 table.
    /// Version 11 worlds instead look up each texture in the brush catalog.
    pub materials: Option<Vec<u32>>,
}

/// Reads the common v11/v12 terrain table prefix.
pub fn parse_layer_table(bytes: &[u8]) -> Result<LayerTable, Error> {
    let mut reader = Reader::new(bytes, "world terrain texture table");
    let (_, table) = read_layer_table(&mut reader)?;
    Ok(table)
}

fn read_layer_table(reader: &mut Reader<'_>) -> Result<(u16, LayerTable), Error> {
    let version = u16::from_le_bytes(reader.array()?);
    if !matches!(version, 11 | 12) {
        return Err(Error::Version {
            kind: "world terrain texture table",
            version: u32::from(version),
        });
    }
    reader.skip(4)?;
    let size = [reader.word()?, reader.word()?];
    let spacing = reader.word()?;
    let max_height = reader.word()?;
    let count = reader.count()?;
    if size.contains(&0) || !(1..=256).contains(&count) {
        return Err(Error::Invalid(
            "world terrain texture table dimensions or layer count",
        ));
    }
    let mut textures = Vec::with_capacity(count);
    for _ in 0..count {
        let key = Tgi {
            type_id: reader.word()?,
            group: reader.word()?,
            instance: u64::from_le_bytes(reader.array()?),
        };
        if key.type_id != types::DDS {
            return Err(Error::Invalid("world terrain layer texture type"));
        }
        let name_length = reader.count()?;
        reader.skip_items(name_length, 2)?;
        textures.push(key);
    }
    Ok((
        version,
        LayerTable {
            size,
            spacing,
            max_height,
            textures,
            materials: None,
        },
    ))
}

/// World X/Z bounds and the layer indices packed into the chunk's blend textures.
pub struct PaintChunk<'a> {
    pub origin: [u32; 2],
    pub size: [u32; 2],
    pub layers: &'a [u8],
}

/// Reads the v11/v12 texture table and length-prefixed chunk records in stored order.
pub fn parse_chunk_table(bytes: &[u8]) -> Result<(LayerTable, Vec<PaintChunk<'_>>), Error> {
    let mut reader = Reader::new(bytes, "world terrain chunk table");
    let (version, mut table) = read_layer_table(&mut reader)?;
    if version == 12 {
        let count = reader.count()?;
        if count != table.textures.len() {
            return Err(Error::Invalid("world terrain layer metadata count"));
        }
        let mut materials = Vec::with_capacity(count);
        for _ in 0..count {
            materials.push(reader.word()?);
            super::skip_utf16(&mut reader)?;
        }
        table.materials = Some(materials);
    }
    let count = reader.count()?;
    if count == 0 || count > reader.remaining().len() / 32 {
        return Err(Error::Invalid("world terrain chunk count"));
    }
    let mut chunks = Vec::with_capacity(count);
    for _ in 0..count {
        let size = reader.count()?;
        let mut chunk = Reader::new(reader.take(size)?, "world terrain chunk record");
        let origin = [chunk.word()?, chunk.word()?];
        let size = [chunk.word()?, chunk.word()?];
        chunk.skip(8)?;
        let layer_count = chunk.count()?;
        if layer_count == 0 || layer_count > table.textures.len() {
            return Err(Error::Invalid("world terrain chunk layer count"));
        }
        let layers = chunk.take(layer_count)?;
        let mut seen = [false; 256];
        let valid_layers = layers.iter().all(|&layer| {
            let layer = usize::from(layer);
            layer < table.textures.len() && !std::mem::replace(&mut seen[layer], true)
        });
        if size.contains(&0)
            || !valid_layers
            || (0..2).any(|axis| {
                origin[axis]
                    .checked_add(size[axis])
                    .map_or(true, |end| end > table.size[axis])
            })
        {
            return Err(Error::Invalid("world terrain chunk bounds or layers"));
        }
        chunks.push(PaintChunk {
            origin,
            size,
            layers,
        });
    }
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid("world terrain chunk table trailer"));
    }
    Ok((table, chunks))
}

/// A v3 world paint map indexed by layer and world cell.
pub struct BlendMap<'a> {
    pub size: [u32; 2],
    tile_size: [u32; 2],
    tiles_per_row: u32,
    bytes: Cow<'a, [u8]>,
    layers: Vec<Vec<(u16, Range<usize>)>>,
}

impl BlendMap<'_> {
    /// Number of layers, including the base.
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Returns an alpha value on the world X/Z grid. Omitted tiles have zero coverage.
    pub fn sample(&self, layer: usize, [x, z]: [u32; 2]) -> Option<u8> {
        let records = self.layers.get(layer)?;
        if x >= self.size[0] || z >= self.size[1] {
            return None;
        }
        let [tile_width, tile_height] = self.tile_size;
        let tile = (z / tile_height * self.tiles_per_row + x / tile_width) as u16;
        let Ok(index) = records.binary_search_by_key(&tile, |record| record.0) else {
            return Some(0);
        };
        let mask = self.bytes.get(records[index].1.clone())?;
        if mask.len() == 1 {
            return mask.first().copied();
        }
        let index = (z % tile_height * tile_width + x % tile_width) as usize;
        mask.get(index).copied()
    }
}

/// Keep the sparse tile index with its original payload for repeated
/// point queries. No per-tile allocation or expansion of uniform tiles.
pub fn owned_blend_map(bytes: Vec<u8>) -> Result<BlendMap<'static>, Error> {
    let BlendMap {
        size,
        tile_size,
        tiles_per_row,
        layers,
        ..
    } = parse_blend_map(&bytes)?;
    Ok(BlendMap {
        size,
        tile_size,
        tiles_per_row,
        layers,
        bytes: Cow::Owned(bytes),
    })
}

/// Reads a PC v3 blend map. Block headers are little endian and tile ordinals are big endian.
pub fn parse_blend_map(bytes: &[u8]) -> Result<BlendMap<'_>, Error> {
    let mut reader = Reader::new(bytes, "world terrain blend map");
    let version = reader.word()?;
    if version != 0xa5ff_0300 {
        return Err(Error::Version {
            kind: "world terrain blend map",
            version,
        });
    }
    let size = [reader.word()?, reader.word()?];
    let tile_size = [reader.word()?, reader.word()?];
    let count = reader.count()?;
    if !(1..=256).contains(&count) || reader.count()? != count || tile_size != [16, 16] {
        return Err(Error::Invalid(
            "world terrain blend map layer count or tile dimensions",
        ));
    }
    let [width, height] = size;
    let [tile_width, tile_height] = tile_size;
    let tiles_per_row = width / tile_width;
    let tile_count = tiles_per_row
        .checked_mul(height / tile_height)
        .filter(|&tiles| (1..=65_536).contains(&tiles))
        .filter(|_| width % tile_width == 0 && height % tile_height == 0)
        .ok_or(Error::Invalid("world terrain blend map dimensions"))? as usize;
    let mut layers = Vec::with_capacity(count);
    for index in 0..count {
        let offset = bytes.len() - reader.remaining().len();
        skip_padding(&mut reader, offset)?;
        // The block size includes the four-byte record count.
        let block_size = reader
            .count()?
            .checked_sub(4)
            .ok_or(Error::Invalid("world terrain blend layer size"))?;
        let records = reader.count()?;
        if records > tile_count {
            return Err(Error::Invalid("world terrain blend map tile count"));
        }
        let block = reader.take(block_size)?;
        let end = bytes.len() - reader.remaining().len();
        let mut layer = Reader::new(block, "world terrain blend layer");
        let [texture_index] = layer.array()?;
        if usize::from(texture_index) != index || layer.remaining().len() / 4 < records {
            return Err(Error::Invalid("world terrain blend layer header"));
        }
        let mut tiles = Vec::with_capacity(records);
        for _ in 0..records {
            let tile = u16::from_be_bytes(layer.array()?);
            let [encoding] = layer.array()?;
            let sample_count = match encoding {
                0 => (tile_width * tile_height) as usize,
                1 => 1,
                _ => return Err(Error::Invalid("world terrain blend tile encoding")),
            };
            if usize::from(tile) >= tile_count
                || tiles.last().is_some_and(|&(last, _)| last >= tile)
            {
                return Err(Error::Invalid("world terrain blend tile ordinal"));
            }
            let offset = end - layer.remaining().len();
            layer.take(sample_count)?;
            tiles.push((tile, offset..offset + sample_count));
        }
        if !layer.remaining().is_empty() {
            return Err(Error::Invalid("world terrain blend layer size"));
        }
        layers.push(tiles);
    }
    let offset = bytes.len() - reader.remaining().len();
    skip_padding(&mut reader, offset)?;
    if !reader.remaining().is_empty() {
        return Err(Error::Invalid("world terrain blend map trailer"));
    }
    Ok(BlendMap {
        bytes: Cow::Borrowed(bytes),
        size,
        tile_size,
        tiles_per_row,
        layers,
    })
}

fn skip_padding(reader: &mut Reader<'_>, offset: usize) -> Result<(), Error> {
    let padding = reader.take(offset.next_multiple_of(4) - offset)?;
    if padding.iter().any(|&byte| byte != 0) {
        return Err(Error::Invalid("world terrain blend map padding"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(bytes: &mut Vec<u8>, values: &[u32]) {
        for value in values {
            bytes.extend(value.to_le_bytes());
        }
    }

    #[test]
    fn texture_table_reads_keys_and_skips_names() {
        let mut table = 11u16.to_le_bytes().to_vec();
        words(&mut table, &[0, 32, 16, 1, 1000, 2]);
        for (group, instance, name) in [(5, 123u64, "base"), (7, 456, "paint")] {
            words(&mut table, &[types::DDS, group]);
            table.extend(instance.to_le_bytes());
            words(&mut table, &[name.len() as u32]);
            table.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        }
        let data = parse_layer_table(&table).unwrap();
        assert_eq!(data.size, [32, 16]);
        assert_eq!([data.spacing, data.max_height], [1, 1000]);
        assert_eq!(
            data.textures,
            [
                Tgi {
                    type_id: types::DDS,
                    group: 5,
                    instance: 123
                },
                Tgi {
                    type_id: types::DDS,
                    group: 7,
                    instance: 456
                }
            ]
        );
        assert!(parse_layer_table(&table[..table.len() - 1]).is_err());
        table[..2].copy_from_slice(&12u16.to_le_bytes());
        let newer = parse_layer_table(&table).unwrap();
        assert_eq!(newer.size, data.size);
        assert_eq!(newer.textures, data.textures);
        table[..2].copy_from_slice(&11u16.to_le_bytes());

        let prefix_size = table.len();
        words(&mut table, &[1, 31, 0, 0, 32, 16, 0, 0, 2]);
        let layer_offset = table.len();
        table.extend([1, 0, 255]);
        let (_, chunks) = parse_chunk_table(&table).unwrap();
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].origin, [0, 0]);
        assert_eq!(chunks[0].size, [32, 16]);
        assert_eq!(chunks[0].layers, [1, 0]);
        let mut newer = table[..prefix_size].to_vec();
        newer[..2].copy_from_slice(&12u16.to_le_bytes());
        words(&mut newer, &[2, 12, 1]);
        newer.extend(65u16.to_le_bytes());
        words(&mut newer, &[0, 0]);
        newer.extend_from_slice(&table[prefix_size..]);
        let (data, chunks) = parse_chunk_table(&newer).unwrap();
        assert_eq!(data.materials, Some(vec![12, 0]));
        assert_eq!(chunks[0].layers, [1, 0]);
        newer[prefix_size] = 1;
        assert!(parse_chunk_table(&newer).is_err());
        assert!(parse_chunk_table(&table[..table.len() - 1]).is_err());
        table[layer_offset] = 2;
        assert!(parse_chunk_table(&table).is_err());
        table[layer_offset] = 0;
        assert!(parse_chunk_table(&table).is_err());
    }

    #[test]
    fn blend_map_reads_native_cells_and_rejects_damaged_layer_sizes() {
        let mut paint = Vec::new();
        words(&mut paint, &[0xa5ff_0300, 32, 16, 16, 16, 2, 2, 13, 2]);
        paint.extend([0, 0, 0, 1, 255, 0, 1, 1, 255]);
        paint.resize(paint.len().next_multiple_of(4), 0);
        let overlay_offset = paint.len();
        words(&mut paint, &[264, 1]);
        paint.extend([1, 0, 1, 0]);
        paint.extend(0..=255);
        paint.resize(paint.len().next_multiple_of(4), 0);

        // Moonlight Falls leaves tiles out of its lowest layer too.
        let mut sparse = paint.clone();
        sparse[28..36].copy_from_slice(&[9, 0, 0, 0, 1, 0, 0, 0]);
        sparse.drain(41..45);
        let map = parse_blend_map(&sparse).unwrap();
        assert_eq!(map.sample(0, [15, 0]), Some(255));
        assert_eq!(map.sample(0, [16, 3]), Some(0));
        assert_eq!(map.sample(1, [18, 3]), Some(50));

        let map = parse_blend_map(&paint).unwrap();
        assert_eq!(map.size, [32, 16]);
        assert_eq!(map.layer_count(), 2);
        assert_eq!(map.sample(0, [15, 0]), Some(255));
        assert_eq!(map.sample(1, [15, 0]), Some(0));
        assert_eq!(map.sample(1, [18, 3]), Some(50));
        assert_eq!(map.sample(1, [32, 0]), None);
        assert_eq!(map.sample(2, [0, 0]), None);
        let owned = owned_blend_map(paint.clone()).unwrap();
        assert_eq!(owned.sample(1, [18, 3]), Some(50));
        assert_eq!(owned.sample(0, [16, 3]), Some(255));
        paint[overlay_offset] -= 1;
        assert!(parse_blend_map(&paint).is_err());
    }
}
