use std::collections::BTreeMap;

use anyhow::{Context, Result};
use glam::Vec2;
use oh_dbpf::Tgi;
use oh_vfs::Vfs;

use super::atlas::{Run, ROW_HEIGHT};
use super::profile::{RoofProfiles, WallBand, WallTuning};
use super::ray::{self, RayConfig, RayFloor};

pub(super) struct Config {
    wall: WallTuning,
    rays: RayConfig,
}

impl Config {
    pub(super) fn read(vfs: &Vfs) -> Result<Self> {
        let key = Tgi {
            type_id: 0x1f88_6ead,
            group: 0,
            instance: 0x0832_6707_b4eb_37b5,
        };
        let bytes = vfs.read(&vfs.get(&key).context("missing AO.ini")?)?;
        let ini = std::str::from_utf8(&bytes)?;
        let mut wall = false;
        let mut entries = BTreeMap::new();
        for line in ini.lines() {
            let line = line.split(';').next().unwrap_or_default().trim();
            if line.starts_with('[') {
                wall = line.eq_ignore_ascii_case("[WallParams]");
            } else if wall {
                if let Some((key, value)) = line.split_once('=') {
                    entries.insert(key.trim().to_ascii_lowercase(), value.trim());
                }
            }
        }
        let entry = |key: &str| entries.get(&key.to_ascii_lowercase()).copied().with_context(|| format!("missing WallParams/{key}"));
        Ok(Self {
            wall: WallTuning {
                ground_distance: entry("MaxGroundDistanceInMeters")?.parse()?,
                ground_occlusion: entry("MaxGroundOcclusion")?.parse()?,
                roof_distance: entry("MaxRoofDistance")?.parse()?,
                roof_occlusion: entry("MaxRoofOcclusion")?.parse()?,
            },
            rays: RayConfig {
                texels_per_sample: entry("DetailZeroTexelsPerSample")?.parse()?,
                rays_per_quadrant: entry("DetailZeroRaysPerQuadrant")?.parse()?,
                blur_texels: entry("DetailZeroBlurWidth")?.parse()?,
                height_bands: entry("NumHeightBands")?.parse()?,
            },
        })
    }
}

/// Samples one mapped rectangle in the native writer's top-to-bottom order.
pub(super) fn rectangle(
    run: &Run,
    band: &WallBand,
    roofs: &RoofProfiles,
    floors: &[RayFloor],
    origin: f32,
    config: &Config,
) -> Option<Vec<u8>> {
    let (ends, normal) = run.geometry();
    let width = run.width();
    let height = ROW_HEIGHT;
    let surface = ray::surface_terms(
        width, height, ends, normal, band.ray_range(), config.rays,
        |point, direction| ray::trace(floors, point, direction),
    )?;
    let [start, end] = ends.map(Vec2::from_array);
    let mut pixels = vec![0u8; width * height];
    for column in 0..width {
        let u = (column + 1) as f32 / (width + 1) as f32;
        let column_roofs = roofs.heights(start.lerp(end, u).to_array(), origin);
        for row in 0..height {
            let occlusion = band.occlusion(row, height, &column_roofs, &config.wall)?;
            let ray = surface[(height - row - 1) * width + column];
            pixels[row * width + column] = (255. - ray - occlusion).max(32.) as u8;
        }
    }
    Some(pixels)
}
