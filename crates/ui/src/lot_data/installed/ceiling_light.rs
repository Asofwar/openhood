//! Saved inputs used by the ordinary interior Ceiling render manager (TS3W 1.67.2).

use anyhow::{ensure, Context, Result};
use oh_formats::lot;

#[cfg(test)]
use {
    super::resource,
    oh_dbpf::{Package, Tgi},
    oh_formats::types,
};

/// Computes the type-10 lighting job for a proven flat, unlit interior room.
/// All density profiles, tile quarters and edge samples have the same height
/// and empty source list. One texel thus represents the full sampled map.
pub(super) fn unlit_map(
    tile_y: f32,
    solver_base_y: f32,
    ambient: [f32; 3],
) -> Result<super::floor_light::FloorMap> {
    use oh_render::preview::{PixelLayout, PreparedTexture};
    // 6A1AEC sets +0x20 to 3; 6A3616 adds the tile's own elevation.
    let texel = super::lighting_publish::unlit_texel(true, tile_y + 3. - solver_base_y, ambient)?;
    Ok(super::floor_light::FloorMap {
        image: PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            data: texel.to_vec(),
            layout: PixelLayout::Rgba8,
        },
        uv_planes: [[0., 0., 0., 0.5], [0., 0., 0., 0.5]],
        ambient,
    })
}

/// Ordinary upstairs room sectors with no floor finish directly overhead have
/// no Ceiling draw. This concerns visible polygons only. Lighting surface job
/// 10 can still run for that room (and has its own completion criteria).
pub(super) fn has_no_ceiling_draw(
    rooms: &lot::room_grid::RoomGrid<'_>,
    paints: &lot::FloorPatterns<'_>,
    layer: u32,
    native_level: i32,
    room: u16,
) -> Result<bool> {
    if room == 0 || native_level <= 0 {
        return Ok(false);
    }
    ensure!(
        layer < rooms.levels && rooms.levels == paints.levels,
        "inconsistent ceiling levels"
    );
    ensure!(
        rooms.size.map(|size| size.checked_add(1)) == paints.size.map(Some),
        "inconsistent ceiling dimensions"
    );
    let upper = layer.checked_add(1).context("ceiling layer overflow")?;
    let mut found = false;
    for x in 0..rooms.size[0] {
        for z in 0..rooms.size[1] {
            let labels = rooms.cell(layer, x, z).context("ceiling room labels")?;
            if !labels.contains(&room) {
                continue;
            }
            found = true;
            // A4AB29 skips the entire tile above the highest available level.
            if upper >= rooms.levels {
                continue;
            }
            // A4AB85 -> AD1060 -> A8EBF0 tests the +0x2c paint grid,
            // group 0093DEB7 (A9A065). A4AC19 skips positive levels on
            // failure. Check every paint in a mixed cell conservatively.
            if paints.sample(upper, x, z).context("ceiling paint cell")? != [0; 4] {
                return Ok(false);
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
fn saved_paint(package: &Package, lot: Tgi) -> Result<Tgi> {
    // A4A2B0 reads the lot-wide catalog material as a key-table ordinal in v2.
    let bytes = resource(
        package,
        Tgi {
            type_id: 0x048a_166d,
            group: 0,
            ..lot
        },
    )?;
    ensure!(
        bytes.len() == 6 && bytes.starts_with(&2u32.to_le_bytes()),
        "unsupported ceiling paint record"
    );
    let ordinal = u16::from_le_bytes([bytes[4], bytes[5]]);
    let data = resource(package, lot::companion_key(lot, types::LOT_KEYS))?;
    let table = lot::parse_key_table(&data)?;
    table
        .keys
        .get(&ordinal)
        .copied()
        .context("ceiling paint catalog key")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the P01 Aurora save"]
    fn saved_aurora_room_32_has_no_ceiling_draw_over_its_four_cells() -> Result<()> {
        let nhd = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("Aurora NHD")?;
        let package = Package::open(nhd)?;
        let key = Tgi {
            type_id: types::LDES,
            group: 0,
            instance: 0xae66_0050_4969_0af0,
        };
        let paint = saved_paint(&package, key)?;
        assert_eq!(
            paint,
            Tgi {
                type_id: 0x515c_a4cd,
                group: 0,
                instance: 0xab49_f04a_aa21_2e6d
            }
        );
        let data = resource(
            &package,
            Tgi {
                type_id: types::LOT_GRID,
                group: lot::room_grid::GROUP,
                ..key
            },
        )?;
        let rooms = lot::room_grid::parse(&data)?;
        let data = super::super::finishes::floor_pattern_data(&package, key)?;
        let paints = lot::parse_floor_patterns(&data)?;
        assert!(has_no_ceiling_draw(&rooms, &paints, 3, 2, 32)?);
        assert!(!has_no_ceiling_draw(&rooms, &paints, 3, 0, 32)?);
        Ok(())
    }
}
