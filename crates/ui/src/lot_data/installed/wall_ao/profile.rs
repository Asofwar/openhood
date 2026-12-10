//! Exterior-wall height and roof contributions to the first AO atlas pass.
use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, objd, types};
use oh_vfs::Vfs;

use super::super::roof_grid::RoofSurfaceGrid;

pub(super) struct WallTuning {
    pub(super) ground_distance: f32,
    pub(super) ground_occlusion: f32,
    pub(super) roof_distance: f32,
    pub(super) roof_occlusion: f32,
}

/// A single wall midpoint as sampled by TS3W 0x68B2B0. Heights passed to
/// this constructor share the solver coordinate system.
pub(super) struct WallBand {
    floor: f32,
    span: f32,
    band_bottom: f32,
    band_height: f32,
    roof_weight: f32,
}

impl WallBand {
    pub(super) fn ray_range(&self) -> [f32; 2] {
        [self.floor, self.floor + self.span]
    }

    pub(super) fn new(
        floor: f32,
        ceiling: f32,
        origin: f32,
        floor_to_roof: bool,
        midpoint_roofs: &[f32],
    ) -> Option<Self> {
        if ![floor, ceiling, origin].iter().all(|v| v.is_finite())
            || midpoint_roofs.iter().any(|v| !v.is_finite())
        {
            return None;
        }
        let span = ceiling - floor;
        let highest = midpoint_roofs.iter().copied().fold(ceiling, f32::max);
        let roof_weight = if floor_to_roof {
            (1. - (highest - floor - 3.).max(0.) * 0.5).max(0.)
        } else {
            1.
        };
        let band_height = span.min(3.);
        Some(Self {
            floor,
            span,
            band_bottom: if span > 3. {
                ceiling - 3. - origin
            } else {
                floor - origin
            },
            band_height,
            roof_weight,
        })
    }

    /// Returns roof + ground occlusion, before surface occlusion and the
    /// final clamp. Row zero samples the wall's upper edge.
    pub(super) fn occlusion(
        &self,
        row: usize,
        height: usize,
        roofs: &[f32],
        cfg: &WallTuning,
    ) -> Option<f32> {
        if row >= height
            || roofs.iter().any(|v| !v.is_finite())
            || !(cfg.ground_distance > 0. && cfg.roof_distance > 0.)
        {
            return None;
        }
        let ground_y =
            self.band_bottom + self.band_height * ((height - row) as f32 / height as f32);
        let ground = cfg.ground_occlusion * (1. - ground_y / cfg.ground_distance).max(0.);
        let progress = if height > 1 {
            row as f32 / (height - 1) as f32
        } else {
            0.
        };
        let wall_y = self.floor + self.span - self.span * progress;
        let mut roof = 0.0_f32;
        for &y in roofs {
            let delta = y - wall_y;
            let distance = if delta < 0. { -2. * delta } else { delta };
            roof = roof.max(cfg.roof_occlusion * (1. - distance / cfg.roof_distance));
        }
        Some(
            ground
                + roof
                    * if row + 1 == height {
                        1.
                    } else {
                        self.roof_weight
                    },
        )
    }
}

struct Piece {
    grid: RoofSurfaceGrid,
    base: f32,
    kind: u32,
    level: i32,
    start: [f32; 2],
    end: [f32; 2],
}

/// Tile elevation written by AA493B -> 6A9620. The caller selects a
/// registered lighting tile and adds the solver origin and sector platform
/// offset when translating this value to ADC040's world-space result.
pub(super) fn floor_height(
    heights: &lot::HeightGrid<'_>,
    layer: u32,
    point: [f32; 2],
) -> Option<f32> {
    if point.iter().any(|v| !v.is_finite() || *v < 0.) {
        return None;
    }
    let [x, z] = point.map(|v| v.floor() as u32);
    heights.sample(layer, x, z)
}

/// A fully resolved room lookup for one level at the wall midpoint. Missing
/// evidence for tile allocation or a platform sector must be handled by the
/// caller before constructing this result.
pub(super) enum SolverPoint {
    Absent,
    NoRoom,
    EmptyCell {
        solver_base: f32,
    },
    Tile {
        origin: f32,
        elevation: f32,
        platform: bool,
    },
}

impl SolverPoint {
    fn height(&self, absent_value: f32) -> f32 {
        match *self {
            Self::Absent => absent_value,
            Self::NoRoom => 0.,
            Self::EmptyCell { solver_base } => solver_base,
            Self::Tile {
                origin,
                elevation,
                platform,
            } => origin + elevation + if platform { 0.1875 } else { 0. },
        }
    }
}

pub(super) fn floor_ceiling(current: SolverPoint, above: SolverPoint) -> [f32; 2] {
    let floor = current.height(0.);
    [floor, above.height(floor + 3.)]
}

pub(super) struct RoofProfiles(Vec<Piece>);

impl RoofProfiles {
    pub(super) fn read(package: &Package, key: Tgi, vfs: &Vfs) -> Result<Self> {
        let read = |kind| super::super::resource(package, lot::companion_key(key, kind));
        let bytes = read(types::LOT_ROOF)?;
        let roof = lot::parse_roof(&bytes)?;
        if roof.pieces.is_empty() {
            return Ok(Self(Vec::new()));
        }
        let desc_bytes = read(types::LDES)?;
        let desc = lot::parse_description(&desc_bytes)?;
        let key_bytes = read(types::LOT_KEYS)?;
        let keys = lot::parse_key_table(&key_bytes)?.keys;
        let height_bytes = super::super::resource(
            package,
            Tgi {
                type_id: types::LOT_GRID,
                group: 0x0093_d6d4,
                instance: key.instance,
            },
        )?;
        let heights = lot::parse_height_grid(&height_bytes)?;
        let mut pieces = Vec::new();
        for p in roof.pieces {
            ensure!(p.floors[0] == p.floors[1], "roof spans multiple levels");
            let style = keys
                .get(&p.shape_ref)
                .context("missing wall AO roof style")?;
            ensure!(style.type_id == types::ROOF_STYLE, "invalid roof style key");
            let source = vfs.get(style).context("unresolved wall AO roof style")?;
            let style = objd::parse_roof_style(&vfs.read(&source)?)?;
            ensure!(
                style.flags == 0 && matches!(style.kind, 1 | 5 | 6),
                "unsupported wall AO roof style"
            );
            let layer = u32::try_from(
                p.floors[0]
                    .checked_sub(desc.level_range[0])
                    .context("invalid roof layer")?,
            )?;
            let at = p.start.map(|v| v.floor() as u32);
            let base = heights
                .sample(layer, at[0], at[1])
                .context("missing roof elevation")?;
            let grid = RoofSurfaceGrid::new(desc.dimensions, &p, style.kind, base)?
                .context("unsupported roof geometry")?;
            pieces.push(Piece {
                grid,
                base,
                kind: style.kind,
                level: p.floors[0],
                start: p.start,
                end: p.end,
            });
        }
        Ok(Self(pieces))
    }

    /// BE8880 calls C04450 for each non-diagonal roof on the specified
    /// level. A wall midpoint must lie on a gable end in the roof grid.
    pub(super) fn covers(&self, level: i32, xz: [f32; 2]) -> bool {
        self.0
            .iter()
            .filter(|p| p.level == level && p.kind != 5)
            .any(|p| {
                if !(0..2)
                    .all(|a| (p.grid.min[a] as f32..=p.grid.max[a] as f32).contains(&(xz[a] * 2.)))
                {
                    return false;
                }
                let [dx, dz] = std::array::from_fn(|a| (p.end[a] - p.start[a]).abs());
                if p.kind == 6 {
                    // The half-hip constructor selects the short axis. Flags
                    // +39/+3A select the high or low edge at the drag endpoint.
                    let axis = usize::from(dx > dz);
                    xz[axis] == p.end[axis]
                } else {
                    let axis = usize::from(dx < dz);
                    let low = p.start[axis].min(p.end[axis]);
                    let high = p.start[axis].max(p.end[axis]);
                    xz[axis] == low || xz[axis] == if axis == 1 { high.floor() } else { high }
                }
            })
    }

    /// ADD0E0 obtains every overlapping roof (including other levels) and
    /// subtracts 0.1 m after converting to the query solver's Y origin.
    pub(super) fn heights(&self, xz: [f32; 2], origin: f32) -> Vec<f32> {
        self.0
            .iter()
            .filter_map(|p| {
                let y = sample(&p.grid, xz)?;
                (y > 0.).then(|| (if p.kind == 5 { p.base } else { y }) + origin - 0.1)
            })
            .collect()
    }
}

fn sample(grid: &RoofSurfaceGrid, xz: [f32; 2]) -> Option<f32> {
    let p: [f32; 2] = std::array::from_fn(|a| xz[a] * 2. - grid.min[a] as f32);
    let size: [usize; 2] = std::array::from_fn(|a| grid.max[a] - grid.min[a]);
    if (0..2).any(|a| !(0. ..=size[a] as f32).contains(&p[a])) {
        return None;
    }
    let [x, z] = std::array::from_fn(|a| (p[a] as usize).min(size[a] - 1));
    let [u, v] = [p[0] - x as f32, p[1] - z as f32];
    let h = |a, b| grid.vertex(a, b)[1];
    let (a, b, c, d) = (h(x, z), h(x, z + 1), h(x + 1, z + 1), h(x + 1, z));
    Some(if (x + z) & 1 == 0 {
        if v >= u {
            a + (b - a) * v + (c - b) * u
        } else {
            a + (d - a) * u + (c - d) * v
        }
    } else if u + v <= 1. {
        a + (d - a) * u + (b - a) * v
    } else {
        c + (b - c) * (1. - u) + (d - c) * (1. - v)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the Aurora Skies save and installed FullBuild0 and DeltaBuild0"]
    fn samples_installed_aurora_wall_roof_profiles() -> Result<()> {
        use std::path::PathBuf;
        let path = PathBuf::from(std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("save NHD")?);
        let game = PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("game directory")?);
        let package = Package::open(path)?;
        let packs = game.join("GameData/Shared/Packages");
        let temp = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(
            vec![
                oh_vfs::Source::new(packs.join("FullBuild0.package"), 0),
                oh_vfs::Source::new(packs.join("DeltaBuild0.package"), 1),
            ],
            &temp.path().join("profiles.idx"),
        )?;
        let key = Tgi {
            type_id: types::LDES,
            group: 0,
            instance: 0xae66_0050_4969_0af0,
        };
        let profiles = RoofProfiles::read(&package, key, &vfs)?;
        assert_eq!(profiles.0.len(), 17);
        for (level, expected) in [(0, 0), (1, 0), (2, 70), (3, 0), (4, 0)] {
            let mut count = 0;
            for x in 0..128 {
                for z in 0..128 {
                    count += usize::from(profiles.covers(level, [x as f32 * 0.5, z as f32 * 0.5]));
                }
            }
            assert_eq!(count, expected, "Aurora attic edges at level {level}");
        }
        assert!(profiles.heights([0., 0.], 0.).is_empty());
        for piece in &profiles.0 {
            let middle =
                std::array::from_fn(|a| (piece.grid.min[a] + piece.grid.max[a]) as f32 * 0.25);
            let surface = sample(&piece.grid, middle).unwrap();
            assert!(surface > 0.);
            let expected = if piece.kind == 5 { piece.base } else { surface };
            assert!(profiles
                .heights(middle, 10.)
                .contains(&(expected + 10. - 0.1)));
        }
        Ok(())
    }
    #[test]
    fn exterior_wall_band_uses_distinct_ground_and_roof_row_coordinates() {
        let cfg = WallTuning {
            ground_distance: 2.,
            ground_occlusion: 192.,
            roof_distance: 2.,
            roof_occlusion: 192.,
        };
        let band = WallBand::new(10., 13., 10., true, &[14.]).unwrap();
        assert_eq!(band.occlusion(0, 3, &[13.], &cfg), Some(96.));
        assert_eq!(band.occlusion(1, 3, &[11.], &cfg), Some(48.));
        assert_eq!(band.occlusion(2, 3, &[10.], &cfg), Some(288.));
    }

    #[test]
    fn floor_query_distinguishes_absent_solver_room_and_tile() {
        let tile = || SolverPoint::Tile {
            origin: 11.,
            elevation: 2.,
            platform: true,
        };
        assert_eq!(
            floor_ceiling(tile(), SolverPoint::Absent),
            [13.1875, 16.1875]
        );
        assert_eq!(floor_ceiling(tile(), SolverPoint::NoRoom), [13.1875, 0.]);
        assert_eq!(
            floor_ceiling(
                SolverPoint::Absent,
                SolverPoint::EmptyCell { solver_base: 15. }
            ),
            [0., 15.]
        );
        assert_eq!(
            WallBand::new(13.1875, 0., 11., false, &[])
                .unwrap()
                .ray_range(),
            [13.1875, 0.]
        );
    }
}
