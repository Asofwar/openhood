use std::collections::BTreeMap;

use anyhow::{ensure, Context, Result};
use glam::Vec3;
use oh_render::preview::{PixelLayout, PreparedTexture};

use super::lighting::PlacedLight;

pub(in crate::lot_data) struct FloorCell {
    pub tile: [u32; 2],
    pub y: f32,
    pub quarters: u8,
}

/// A single interior room. Bounds are half-open, in the lot coordinate frame.
pub(in crate::lot_data) struct FloorRoom<'a> {
    pub room: i16,
    pub bounds: [[u32; 2]; 2],
    pub cells: &'a [FloorCell],
    pub base_y: f32,
    /// Total number of unit steps of the room's LightingWall spans.
    pub wall_steps: u32,
    /// Result of the game's ambient-palette query for this room.
    pub dark_room: bool,
    /// Additional exposure multiplier selected by the room's lighting state.
    pub special_room: bool,
    /// Index from the selected solver surface descriptor. An empty source list needs no profile.
    pub quality: Option<u8>,
    /// All relevant 2D and 3D occluder queries are known to be clear.
    pub occlusion_clear: bool,
    /// The room's complete lighting list, including the on/off state.
    pub lights: &'a [(&'a PlacedLight, bool)],
}

pub(in crate::lot_data) struct FloorMap {
    pub image: PreparedTexture,
    pub uv_planes: [[f32; 4]; 2],
    pub ambient: [f32; 3],
}

fn direct(room: &FloorRoom<'_>, position: Vec3, normal: Vec3) -> Result<Vec3> {
    if room.lights.is_empty() {
        return Ok(Vec3::ZERO);
    }
    let profile = usize::from(room.quality.context("unresolved room lighting profile")?);
    let threshold = [2., 2., 1.][profile] * (3. / 255.);
    let mut sum = Vec3::ZERO;
    for (light, enabled) in room.lights {
        let sample = light
            .point_sample(room.room, position, normal, 0., *enabled)
            .with_context(|| {
                format!(
                    "undefined point source {:016X} or sample coincident with its origin",
                    light.owner
                )
            })?;
        ensure!(sample.is_finite(), "non-finite source contribution");
        if sample.element_sum() >= threshold {
            sum += sample;
        }
    }
    Ok(sum)
}

fn room_light(room: &FloorRoom<'_>, floor_y: f32) -> Result<(Vec3, f32)> {
    let palette = if room.dark_room {
        Vec3::splat(0.01)
    } else {
        Vec3::new(0.15, 0.15, 0.3)
    };
    if room.lights.is_empty() {
        return Ok((palette, 1.));
    }
    let mut sum = Vec3::ZERO;
    let mut peak = Vec3::ZERO;
    let mut weight = room.wall_steps as f32 * 3.;
    for cell in room.cells {
        let [x, z] = cell.tile;
        if (x - room.bounds[0][0]) & 1 != 0 || (z - room.bounds[0][1]) & 1 != 0 {
            continue;
        }
        weight += f32::from(cell.quarters) * 0.25;
        let position = Vec3::new(x as f32, floor_y, z as f32);
        let floor = direct(room, position, Vec3::Y)?;
        let ceiling = direct(room, position + Vec3::Y * 4., -Vec3::Y)?;
        sum += floor + ceiling;
        peak = peak.max(floor).max(ceiling);
    }
    ensure!(weight > 0., "room has no ambient probe weight");
    let mut level = peak.element_sum() * 0.2;
    for (light, enabled) in room.lights {
        if !enabled {
            continue;
        }
        let color = if light.tint.iter().all(|&channel| channel >= 0.) {
            light.tint
        } else {
            light.source.color
        };
        let peak_at_one_metre = Vec3::from_array(color)
            * light.dimmer
            * (light.source.intensity * light.dimmer * 0.075).min(2.);
        level = level.max(peak_at_one_metre.element_sum() / 3.);
    }
    ensure!(
        level > 0. && level.is_finite(),
        "undefined exposure for a room with inactive light sources"
    );
    let room_multiplier = if room.special_room { 0.015 } else { 1. };
    let exposure = level.clamp(1., 3.) / level * room_multiplier;
    let floor = palette * 0.35;
    let mut rgb = sum * (exposure / weight);
    let intensity = rgb.element_sum();
    if intensity < 0.0005 {
        rgb = floor;
    } else {
        rgb *= (0.1 * intensity).powf(0.75) / intensity;
        rgb += floor * (floor.element_sum() - rgb.element_sum()).max(0.);
    }
    Ok((
        rgb.clamp(Vec3::ZERO, Vec3::splat(0.35)) * room_multiplier,
        exposure,
    ))
}

fn texel(mut direct: Vec3, height: f32) -> [u8; 4] {
    let mean = direct.element_sum() / 3.;
    if mean >= 0.01 {
        direct *= (mean * 0.5).tanh() / mean;
    }
    let alpha = (1. - direct.element_sum().clamp(0., 1.)) * (1. - 0.16 + 2. * 0.16 * height / 3.);
    direct
        .extend(alpha)
        .to_array()
        .map(|v| (v.clamp(0., 1.) * 255.).round_ties_even() as u8)
}

/// Reconstructs the base game's floor pass for flat, unoccluded point-lit rooms and unlit floors.
pub(in crate::lot_data) fn solve(room: &FloorRoom<'_>) -> Result<FloorMap> {
    ensure!(
        room.quality.is_none_or(|quality| quality <= 2) && room.room > 0,
        "unknown lighting profile or exterior room"
    );
    let [[x0, z0], [x1, z1]] = room.bounds;
    ensure!(
        x1 > x0 && z1 > z0 && room.base_y.is_finite(),
        "invalid lighting room bounds"
    );
    let width = x1 - x0;
    let depth = z1 - z0;
    let floor_y = room.cells.first().context("room has no floor cells")?.y;
    let mut cells = BTreeMap::new();
    for cell in room.cells {
        let [x, z] = cell.tile;
        ensure!(
            cell.y.is_finite() && cell.y == floor_y,
            "unsupported nonplanar room floor"
        );
        ensure!(
            (1..=4).contains(&cell.quarters) && (x0..x1).contains(&x) && (z0..z1).contains(&z),
            "invalid room label or tile"
        );
        ensure!(
            cells.insert(cell.tile, cell.quarters).is_none(),
            "duplicate room floor tile"
        );
    }
    let (size, density) = if room.lights.is_empty() {
        ([1, 1], 1)
    } else {
        let quality = room.quality.context("unresolved room lighting profile")?;
        // The highest profile groups the four corners by their allocated atlas
        // coordinates and moves edge samples by 0.05 m. Room IDs alone cannot
        // reproduce those offsets (TS3W 1.67, 0x6AA9D0).
        ensure!(quality < 2, "missing high-detail corner allocations");
        ensure!(
            quality == 0 || room.occlusion_clear,
            "unresolved floor light occluders"
        );
        ensure!(
            cells.len() as u64 == u64::from(width) * u64::from(depth)
                && cells.values().all(|&n| n == 4),
            "unresolved lighting across split or missing room cells"
        );
        for (light, _) in room.lights {
            ensure!(
                light.room == room.room
                    && light.source.kind == 3
                    && light.position.is_finite()
                    && light.dimmer.is_finite()
                    && light.dimmer >= 0.
                    && light.source.intensity.is_finite()
                    && light.source.intensity >= 0.
                    && light
                        .tint
                        .iter()
                        .chain(&light.source.color)
                        .all(|v| v.is_finite()),
                "unsupported floor light source"
            );
        }
        let density = 1 << quality;
        (
            [
                width.checked_mul(density).context("lightmap width")?,
                depth.checked_mul(density).context("lightmap height")?,
            ],
            density,
        )
    };
    let (ambient, exposure) = room_light(room, floor_y)?;
    let pitch = size[0].checked_mul(4).context("lightmap row pitch")?;
    let len = (u64::from(pitch) * u64::from(size[1])).try_into()?;
    let mut data = Vec::new();
    data.try_reserve_exact(len)?;
    let density = density as f32;
    for z in 0..size[1] {
        for x in 0..size[0] {
            let position = Vec3::new(
                x0 as f32 + (x as f32 + 0.5) / density,
                floor_y,
                z0 as f32 + (z as f32 + 0.5) / density,
            );
            let rgb = direct(room, position, Vec3::Y)? * exposure;
            data.extend(texel(rgb, floor_y - room.base_y));
        }
    }
    Ok(FloorMap {
        image: PreparedTexture {
            size,
            row_pitch: pitch,
            data,
            layout: PixelLayout::Rgba8,
        },
        uv_planes: [
            [1. / width as f32, 0., 0., -(x0 as f32) / width as f32],
            [0., 0., 1. / depth as f32, -(z0 as f32) / depth as f32],
        ],
        ambient: ambient.to_array(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::rcol::lite::Light;

    fn room<'a>(cells: &'a [FloorCell], lights: &'a [(&'a PlacedLight, bool)]) -> FloorRoom<'a> {
        FloorRoom {
            room: 26,
            bounds: [[4, 8], [5, 9]],
            cells,
            base_y: 1.,
            wall_steps: 4,
            dark_room: false,
            special_room: false,
            quality: Some(1),
            occlusion_clear: true,
            lights,
        }
    }

    #[test]
    fn unlit_floor_uses_room_palette_and_height_dependent_ambient_alpha() -> Result<()> {
        let cells = [FloorCell {
            tile: [4, 8],
            y: 1.,
            quarters: 4,
        }];
        let mut source = room(&cells, &[]);
        source.quality = None;
        let map = solve(&source)?;
        assert_eq!(map.image.size, [1, 1]);
        assert_eq!(map.image.data, [0, 0, 0, 214]);
        assert_eq!(map.ambient, [0.15, 0.15, 0.3]);
        source.dark_room = true;
        source.base_y = 0.;
        let map = solve(&source)?;
        assert_eq!(map.image.data, [0, 0, 0, 241]);
        assert_eq!(map.ambient, [0.01; 3]);
        Ok(())
    }

    #[test]
    fn solves_point_light_only_with_known_floor_membership_and_occlusion() -> Result<()> {
        let cells = [FloorCell {
            tile: [4, 8],
            y: 1.,
            quarters: 4,
        }];
        let lamp = PlacedLight {
            owner: 1,
            room: 26,
            position: Vec3::new(4.25, 3., 8.25),
            source: Light {
                kind: 3,
                position: [0.; 3],
                color: [1., 0., 0.],
                intensity: 80.,
                parameters: [0.; 24],
            },
            tint: [-1.; 3],
            dimmer: 1.,
        };
        let lights = [(&lamp, true)];
        let mut source = room(&cells, &lights);
        let map = solve(&source)?;
        assert_eq!(map.image.size, [2, 2]);
        assert_eq!(map.image.row_pitch, 8);
        assert_eq!(map.uv_planes, [[1., 0., 0., -4.], [0., 0., 1., -8.]]);
        assert!(map.image.data[0] > map.image.data[4] && map.image.data[4] > map.image.data[12]);
        assert!(map
            .image
            .data
            .chunks_exact(4)
            .all(|p| p[1] == 0 && p[2] == 0));
        assert!(map.ambient[0] > map.ambient[1]);
        source.occlusion_clear = false;
        assert!(solve(&source).is_err());
        source.quality = None;
        assert!(solve(&source).is_err());
        source.quality = Some(2);
        source.occlusion_clear = true;
        assert!(solve(&source).is_err());
        source.quality = Some(0);
        assert!(solve(&source).is_ok());
        source.bounds[1][0] += 1;
        assert!(solve(&source).is_err());
        Ok(())
    }

    #[test]
    fn texel_curve_preserves_dim_samples_and_caps_encoded_channels() {
        assert_eq!(texel(Vec3::splat(0.005), 0.), [1, 1, 1, 211]);
        assert_eq!(texel(Vec3::new(30., 0., 0.), 0.), [255, 0, 0, 0]);
        assert_eq!(texel(Vec3::ZERO, 3.), [0, 0, 0, 255]);
    }
}
