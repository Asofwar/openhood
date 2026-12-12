//! Frame comparison between original-client captures and off-screen viewer renders.
//!
//! The metrics are deliberately simple and dependency-free: luma SSIM over 8x8
//! windows, mean absolute RGB difference and per-channel histogram intersection.
//! They rank how far two frames of the same camera pose differ; they are not
//! perceptual scores across different poses.

use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use image::{imageops, Rgb, RgbImage};
use serde::{Deserialize, Serialize};

/// Histogram bins per color channel.
pub const BINS: usize = 32;
const WINDOW: u32 = 8;
const STRIDE: u32 = 4;

/// A set of camera poses on one installed lot.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ViewSet {
    /// `<world file name>#<lot key>`, resolved under the installed worlds folder.
    pub lot: String,
    /// Optional save (`.sims3` folder or its `.nhd`) to read the lot from instead of
    /// the installed world. A relative path is resolved against the views file folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save: Option<PathBuf>,
    /// Render size, which must match the original client area.
    pub resolution: [u32; 2],
    pub views: Vec<View>,
}

/// One lot-local camera pose. The viewer uses a 45° horizontal field of view.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub name: String,
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub building: Building,
    /// Original-client capture file name, relative to the captures folder.
    pub original: Option<String>,
}

/// How walls and roofs are shown.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Building {
    /// Walls up with roofs.
    Roof,
    /// Walls up and roof gable ends without the roof slopes.
    WallsUp,
    /// Ground-floor cutaway: walls facing the camera are cut away.
    Cutaway,
    /// Ground floor with every wall lowered, the client's walls-down mode.
    WallsDown,
}

impl ViewSet {
    pub fn read(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let mut set: Self = serde_json::from_slice(&bytes)
            .with_context(|| format!("parse views {}", path.display()))?;
        if let (Some(save), Some(folder)) = (&mut set.save, path.parent()) {
            *save = folder.join(&*save);
        }
        ensure!(
            set.resolution.iter().all(|&side| side > 0),
            "resolution must be positive"
        );
        ensure!(!set.views.is_empty(), "no views");
        Ok(set)
    }
}

/// Finds the neighborhood file of `world` (an installed world file name such as
/// `Sunset Valley.world`) in a save: either the `.nhd` itself or a `.sims3` folder
/// holding exactly one `<world>_0x<8 hex digits>.nhd`.
pub fn save_neighborhood(save: &Path, world: &str) -> Result<PathBuf> {
    if !save.is_dir() {
        ensure!(
            save.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("nhd"))
                && save.is_file(),
            "save {} is neither a .sims3 folder nor an .nhd file",
            save.display()
        );
        return Ok(save.to_owned());
    }
    let stem = Path::new(world)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .context("world file name must be valid UTF-8")?;
    let mut found = Vec::new();
    for entry in std::fs::read_dir(save).with_context(|| format!("read {}", save.display()))? {
        let path = entry?.path();
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| is_neighborhood_of(name, stem))
        {
            found.push(path);
        }
    }
    ensure!(
        found.len() == 1,
        "expected one {stem}_0x<id>.nhd in {}, found {}",
        save.display(),
        found.len()
    );
    Ok(found.remove(0))
}

/// Whether `name` is `<world stem>_0x<8 hex digits>.nhd`, case-insensitively.
pub fn is_neighborhood_of(name: &str, world_stem: &str) -> bool {
    let Some(stem) = name
        .len()
        .checked_sub(4)
        .filter(|&dot| name.is_char_boundary(dot) && name[dot..].eq_ignore_ascii_case(".nhd"))
        .map(|dot| &name[..dot])
    else {
        return false;
    };
    stem.rsplit_once("_0x").is_some_and(|(world, id)| {
        world.eq_ignore_ascii_case(world_stem)
            && id.len() == 8
            && id.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

/// Metrics for one pair of equally sized frames.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Metrics {
    /// Mean luma SSIM over 8x8 windows (1 means identical structure).
    pub ssim: f64,
    /// Mean absolute difference over RGB channels, 0..255.
    pub mean_abs_diff: f64,
    /// Per-channel histogram intersection, 0..1 (1 means identical color distribution).
    pub histogram_intersection: [f64; 3],
    /// Mean RGB of each frame.
    pub mean_rgb: [[f64; 3]; 2],
}

/// Compares two frames of the same size.
pub fn compare(original: &RgbImage, render: &RgbImage) -> Result<Metrics> {
    ensure!(
        original.dimensions() == render.dimensions(),
        "frame sizes differ: {:?} vs {:?}",
        original.dimensions(),
        render.dimensions()
    );
    let count = f64::from(original.width()) * f64::from(original.height());
    let mut total = 0_f64;
    let mut sums = [[0_f64; 3]; 2];
    for (a, b) in original.pixels().zip(render.pixels()) {
        for c in 0..3 {
            total += f64::from(a[c].abs_diff(b[c]));
            sums[0][c] += f64::from(a[c]);
            sums[1][c] += f64::from(b[c]);
        }
    }
    let [left, right] = [histograms(original), histograms(render)];
    let histogram_intersection = std::array::from_fn(|c| {
        left[c]
            .iter()
            .zip(&right[c])
            .map(|(&a, &b)| a.min(b))
            .sum::<f64>()
    });
    Ok(Metrics {
        ssim: ssim(original, render),
        mean_abs_diff: total / (count * 3.),
        histogram_intersection,
        mean_rgb: sums.map(|channel| channel.map(|sum| sum / count)),
    })
}

/// Normalized per-channel histograms with [`BINS`] bins.
pub fn histograms(image: &RgbImage) -> [[f64; BINS]; 3] {
    let mut bins = [[0_f64; BINS]; 3];
    for pixel in image.pixels() {
        for c in 0..3 {
            bins[c][usize::from(pixel[c]) * BINS / 256] += 1.;
        }
    }
    let count = f64::from(image.width()) * f64::from(image.height());
    bins.map(|channel| channel.map(|value| value / count.max(1.)))
}

/// Mean luma SSIM over 8x8 windows with a stride of 4 pixels.
pub fn ssim(a: &RgbImage, b: &RgbImage) -> f64 {
    let (width, height) = a.dimensions();
    if width < WINDOW || height < WINDOW {
        return if a == b { 1. } else { 0. };
    }
    let [la, lb] = [luma(a), luma(b)];
    let (c1, c2) = ((0.01_f64 * 255.).powi(2), (0.03_f64 * 255.).powi(2));
    let n = f64::from(WINDOW * WINDOW);
    let (mut total, mut windows) = (0_f64, 0_u32);
    for y in (0..=height - WINDOW).step_by(STRIDE as usize) {
        for x in (0..=width - WINDOW).step_by(STRIDE as usize) {
            let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0., 0., 0., 0., 0.);
            for wy in y..y + WINDOW {
                for wx in x..x + WINDOW {
                    let at = (wy * width + wx) as usize;
                    let (p, q) = (la[at], lb[at]);
                    sa += p;
                    sb += q;
                    saa += p * p;
                    sbb += q * q;
                    sab += p * q;
                }
            }
            let (ma, mb) = (sa / n, sb / n);
            let va = saa / n - ma * ma;
            let vb = sbb / n - mb * mb;
            let cov = sab / n - ma * mb;
            total += ((2. * ma * mb + c1) * (2. * cov + c2))
                / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            windows += 1;
        }
    }
    total / f64::from(windows)
}

fn luma(image: &RgbImage) -> Vec<f64> {
    image
        .pixels()
        .map(|p| 0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]))
        .collect()
}

/// Per-pixel absolute luma difference as a black-red-yellow-white ramp.
pub fn heatmap(a: &RgbImage, b: &RgbImage) -> RgbImage {
    let (width, height) = a.dimensions();
    RgbImage::from_fn(width, height, |x, y| {
        let [p, q] = [a.get_pixel(x, y), b.get_pixel(x, y)];
        let diff = (0..3).map(|c| u32::from(p[c].abs_diff(q[c]))).sum::<u32>() / 3;
        let t = (diff * 3).min(765);
        Rgb([
            t.min(255),
            t.saturating_sub(255).min(255),
            t.saturating_sub(510),
        ]
        .map(|v| v as u8))
    })
}

/// Places two frames next to each other.
pub fn side_by_side(a: &RgbImage, b: &RgbImage) -> RgbImage {
    let mut out = RgbImage::new(a.width() + b.width(), a.height().max(b.height()));
    imageops::replace(&mut out, a, 0, 0);
    imageops::replace(&mut out, b, i64::from(a.width()), 0);
    out
}

/// Scales a capture to the render size when the client area differs.
pub fn fit(image: RgbImage, [width, height]: [u32; 2]) -> RgbImage {
    if image.dimensions() == (width, height) {
        image
    } else {
        imageops::resize(&image, width, height, imageops::FilterType::Triangle)
    }
}
