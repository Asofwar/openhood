//! Convert validated viewport gestures to native lot edits.

use super::{
    history, lot,
    structure::{
        pools::{BUILT_FOUNTAIN, POOL},
        price::RETURNED,
        Change, Workspace,
    },
};
use crate::{
    catalog_products::lists, design::swap, saved_native_reader::foundation_kind, scene_pick::kind,
    user_tools::funds,
};
use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::objd::build as catalog;
use std::collections::BTreeMap;

const EMPTY: Tgi = Tgi {
    type_id: 0,
    group: 0,
    instance: 0,
};

pub(crate) struct Gesture {
    pub(crate) tool: u32,
    pub(crate) keys: [Tgi; 3],
    pub(crate) xml: Option<Vec<u16>>,
    pub(crate) mode: u32,
    pub(crate) modifiers: u32,
    pub(crate) start: [f32; 3],
    pub(crate) end: [f32; 3],
    /// What the pointer was on at the start and at the end.
    pub(crate) from: u32,
    pub(crate) target: u32,
    /// Where the camera looks from.
    pub(crate) eye: [f32; 3],
    pub(crate) turn: i32,
    pub(crate) dimensions: Option<[i32; 2]>,
    pub(crate) stairs: (u32, bool),
    pub(crate) single_sector: bool,
}

/// What an edit depends on. Two gestures of one tool with the same steps make
/// the same edit.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(test, derive(Default))]
pub(super) struct Steps {
    /// X and Z of both ends in quarters of a tile.
    ends: [i32; 4],
    level: i32,
    mode: u32,
    modifiers: u32,
    turn: i32,
    /// Width and automatic railing.
    stairs: (u32, bool),
    single_sector: bool,
}

fn rectangle([a, b]: [[f32; 2]; 2], size: [u32; 2], diamond: bool) -> Vec<[u32; 2]> {
    let [[x0, z0], [x1, z1]] = [a, b].map(|p| p.map(|v| v.floor().max(0.) as u32));
    let (x0, x1) = (x0.min(x1), x0.max(x1).min(size[0].saturating_sub(1)));
    let (z0, z1) = (z0.min(z1), z0.max(z1).min(size[1].saturating_sub(1)));
    let mut tiles = Vec::new();
    for x in x0..=x1 {
        for z in z0..=z1 {
            if diamond {
                let dx = (2. * x as f32 - x0 as f32 - x1 as f32).abs() / (x1 - x0 + 1) as f32;
                let dz = (2. * z as f32 - z0 as f32 - z1 as f32).abs() / (z1 - z0 + 1) as f32;
                if dx + dz > 1. {
                    continue;
                }
            }
            tiles.push([x, z]);
        }
    }
    tiles
}

/// Where the ray from the eye through a point crosses a height.
pub(super) fn along_ray(point: [f32; 3], eye: [f32; 3], height: f32) -> Option<[f32; 3]> {
    if (height - point[1]).abs() < 0.01 {
        return Some(point);
    }
    let part = (height - eye[1]) / (point[1] - eye[1]);
    let at = [0, 1, 2].map(|i| eye[i] + (point[i] - eye[i]) * part);
    (part > 0. && at.iter().all(|v| v.is_finite())).then_some([at[0], height, at[2]])
}

fn endpoints(a: [i32; 2], b: [i32; 2], mode: u32) -> Vec<[i32; 2]> {
    let [dx, dz] = [b[0] - a[0], b[1] - a[1]];
    match mode {
        2 => vec![a, [b[0], a[1]], b, [a[0], b[1]], a],
        3 => {
            let u = (dx + dz) / 2;
            let v = (dx - dz) / 2;
            vec![
                a,
                [a[0] + u, a[1] + u],
                [a[0] + u + v, a[1] + u - v],
                [a[0] + v, a[1] - v],
                a,
            ]
        }
        _ => {
            let axis = ((dz as f32).atan2(dx as f32) / std::f32::consts::FRAC_PI_4).round() as i32;
            let end = match axis.rem_euclid(4) {
                0 => [b[0], a[1]],
                2 => [a[0], b[1]],
                _ => {
                    let extent = dx.abs().max(dz.abs());
                    [a[0] + dx.signum() * extent, a[1] + dz.signum() * extent]
                }
            };
            vec![a, end]
        }
    }
}

/// The tiles that the floor tool covers.
struct Tiles {
    work: Workspace,
    layer: u32,
    /// The sectors of each tile.
    cells: BTreeMap<[u32; 2], u8>,
    keys: [Tgi; 3],
    erase: bool,
}

impl Gesture {
    /// The original asks the floors and the ground for the point, never the
    /// walls. So a wall under the pointer, which can be the one that is being
    /// drawn, does not move the end of the stroke.
    fn on_floor(&self, work: &Workspace) -> Result<[[f32; 3]; 2]> {
        let [mut start, mut end] = [self.start, self.end];
        match self.tool {
            0 | 2 | 3 | 6 | 8 | 16 | 26 | 30 | 31 => {
                let level = work.level_at(start)?;
                if matches!(self.from, kind::WALL | kind::OBJECT) {
                    start = work.behind(start, self.eye, level).unwrap_or(start);
                }
                end = work.behind(end, self.eye, level).unwrap_or(end);
            }
            25 => end = along_ray(end, self.eye, start[1]).unwrap_or(end),
            _ => {}
        }
        Ok([start, end])
    }

    fn local(&self, work: &Workspace) -> Result<[[f32; 2]; 2]> {
        let mut points = [[0.; 2]; 2];
        for (p, out) in self.on_floor(work)?.into_iter().zip(&mut points) {
            let [x, _, z] = work.plot.world_to_local(p);
            ensure!(
                (0. ..=work.size[0] as f32).contains(&x)
                    && (0. ..=work.size[1] as f32).contains(&z),
                "outside lot"
            );
            *out = [x, z];
        }
        Ok(points)
    }

    fn walls(&self, work: &mut Workspace, points: [[f32; 2]; 2], level: i32) -> Result<()> {
        let [a, b] = points.map(|p| p.map(|v| v.round() as i32));
        let remove = (self.mode == 1) ^ (self.modifiers & 1 != 0);
        if a == b && remove {
            let (a, b, _) = work.nearest_wall(points[0], level)?;
            return work.wall(a, b, level, None);
        }
        let product = if remove {
            None
        } else {
            Some(if self.keys[0] == EMPTY {
                lists::tool_default(self.tool).context("no default wall")?
            } else {
                self.keys[0]
            })
        };
        let corners = endpoints(a, b, self.mode);
        for pair in corners.windows(2) {
            work.wall(pair[0], pair[1], level, product)?;
        }
        Ok(())
    }

    fn curve(&self, work: &mut Workspace, start: [f32; 2], level: i32) -> Result<()> {
        let resource = crate::resources::read_installed_resource(self.keys[0])?;
        let curve = catalog::pool_curve(&resource)?;
        let size = self
            .dimensions
            .filter(|v| v.iter().all(|&n| n > 0))
            .map(|size| size.map(|n| n as u32))
            .unwrap_or(curve.size);
        ensure!(
            size[0] <= work.size[0] && size[1] <= work.size[1],
            "pool dimensions"
        );
        let anchor = start.map(f32::round);
        let direction = self.turn.rem_euclid(8) as u32;
        let rotate = |[x, z]: [f32; 2]| match direction {
            2 => [z, -x],
            4 => [-x, -z],
            6 => [-z, x],
            _ => [x, z],
        };
        let base = work.water_level(level)?;
        work.curve(anchor, size, base, direction, curve.cutout, curve.interior)?;
        for x in 0..size[0] {
            for z in 0..size[1] {
                let [dx, dz] = rotate([x as f32 + 0.5, z as f32 + 0.5]);
                let [cx, cz] = [anchor[0] + dx, anchor[1] + dz];
                ensure!(
                    cx >= 0. && cz >= 0. && cx < work.size[0] as f32 && cz < work.size[1] as f32,
                    "pool outside lot"
                );
                work.deck([cx as u32, cz as u32], base, 15, Some(curve.foundation))?;
            }
        }
        Ok(())
    }

    fn stair(&self) -> bool {
        matches!(self.tool, 16 | 17)
            || (matches!(self.tool, 12 | 50) && self.target == kind::OBJECT)
    }

    fn edit(&self) -> Result<bool> {
        if self.stair() {
            let (work, points, level) = self.open()?;
            return work.stair(self, points, level);
        }
        let Some(change) = self.structure()? else {
            return Ok(false);
        };
        let paint = change.basin_paint().unwrap_or_else(|error| {
            // The edit is there without its designs too.
            eprintln!("Cannot paint the new pool or basement. {error:#}");
            None
        });
        let Some(paid) = funds::charge(self.end, |cost| change.price(self.returned(), cost)) else {
            return Ok(false);
        };
        let Some(paint) = paint else {
            return Ok(history::structure(change, paid));
        };
        change.publish(true)?;
        if let Some(materials) = paint.install() {
            return Ok(history::surfaces(Some(change), materials, paid));
        }
        change.publish(false)?;
        Ok(false)
    }

    /// The part of its price that a removed product gives back. Only a wall
    /// that moves is worth its whole price where it stood.
    fn returned(&self) -> f32 {
        if self.tool == 25 {
            1.
        } else {
            RETURNED
        }
    }

    fn open(&self) -> Result<(Workspace, [[f32; 2]; 2], i32)> {
        let work = Workspace::open(lot().context("no active lot")?)?;
        let points = self.local(&work)?;
        let level = work.level_at(self.start)?;
        Ok((work, points, level))
    }

    /// The edit that the gesture would make if it ended now, with its price.
    pub(super) fn staged(&self) -> Result<Option<(Change, f32)>> {
        let change = if self.stair() {
            let (work, points, level) = self.open()?;
            work.staged_stair(self, points, level)?
        } else if self.tool == 2 {
            self.tiles()?.work.finish()?
        } else {
            self.structure()?
        };
        Ok(change.map(|change| {
            let price = funds::price(|cost| change.price(self.returned(), cost));
            (change, price)
        }))
    }

    pub(super) fn steps(&self) -> Result<Steps> {
        let (_, [a, b], level) = self.open()?;
        let step = |v: f32| (v * 4.).floor() as i32;
        Ok(Steps {
            ends: [a[0], a[1], b[0], b[1]].map(step),
            level,
            mode: self.mode,
            modifiers: self.modifiers,
            turn: self.turn,
            stairs: self.stairs,
            single_sector: self.single_sector,
        })
    }

    fn structure(&self) -> Result<Option<Change>> {
        let (mut work, points, level) = self.open()?;
        let id = work.lot();
        let ctrl = self.modifiers & 1 != 0;
        match self.tool {
            0 | 8 | 30 => self.walls(&mut work, points, level)?,
            3 => {
                let product = (!ctrl).then_some(self.keys[0]);
                let kind = foundation_kind(self.keys[0].instance as i32)?;
                let base = if matches!(kind, Some(POOL | BUILT_FOUNTAIN)) {
                    work.water_level(level)?
                } else {
                    level
                };
                for tile in rectangle(points, work.size, false) {
                    work.deck(tile, base, 15, product)?;
                }
            }
            6 | 27 => {
                ensure!(
                    crate::saved_native_reader::roofs::allowed(id, true),
                    "roof editing disabled"
                );
                if self.tool == 27 {
                    work.pitch(points[0], self.end[1] - self.start[1])?;
                } else if ctrl {
                    work.remove_roof(points[1])?;
                } else {
                    work.roof(points, level, self.keys[0])?;
                }
            }
            12 | 50 if self.target == kind::WALL => {
                let (a, b, _) = work.nearest_wall(points[1], level)?;
                work.wall(a, b, level, None)?;
            }
            12 | 50 if self.target == kind::FLOOR => {
                for tile in rectangle(points, work.size, false) {
                    work.floor(tile, level, 15, None)?;
                }
            }
            25 => {
                let (a, b, key) = work.nearest_wall(points[0], level)?;
                let delta = [0, 1].map(|i| (points[1][i] - points[0][i]).round() as i32);
                let translate = |[x, z]: [i32; 2]| [x + delta[0], z + delta[1]];
                if delta != [0, 0] {
                    work.wall(a, b, level, None)?;
                    work.wall(translate(a), translate(b), level, Some(key))?;
                }
            }
            26 => {
                let lower = level.min(0).checked_sub(1).context("basement level")?;
                if !ctrl {
                    // The mask also marks tiles that no level can be put under.
                    if let Err(error) = work.dig_to(lower) {
                        work.log_dry("BasementToolWithoutLevel", lower, &error)?;
                    }
                }
                for tile in rectangle(points, work.size, self.mode != 0) {
                    work.basement(tile, lower, !ctrl)?;
                }
            }
            31 => self.curve(&mut work, points[0], level)?,
            _ => return Ok(None),
        }
        work.finish()
    }

    fn tiles(&self) -> Result<Tiles> {
        use crate::route_search::height::foundation::sector_mask;
        use crate::saved_native_reader::rooms::design::{locate, Piece};
        let (mut work, points, level) = self.open()?;
        let id = work.lot();
        let layer = work.layer(level)?;
        let erase = (self.mode & 1 != 0) ^ (self.modifiers & 1 != 0);
        let flood = (self.mode & 2 != 0) ^ (self.modifiers & 2 != 0);
        let keys = if erase { [EMPTY; 3] } else { self.keys };
        let mut cells = BTreeMap::<[u32; 2], u8>::new();
        if flood {
            // Choose the connected surface in the old grid before changing
            // the palette. A room may have more than one floor covering.
            let source = locate(2, self.end, true, true).context("no connected floor")?;
            for target in source.targets {
                let Piece::Tile {
                    layer: selected,
                    tile: [x, z],
                    sector,
                } = target.piece
                else {
                    continue;
                };
                ensure!(
                    target.lot == id && selected == layer && sector < 4,
                    "invalid floor selection"
                );
                *cells
                    .entry([u32::try_from(x)?, u32::try_from(z)?])
                    .or_default() |= 1 << sector;
            }
        } else {
            let mask = if self.single_sector {
                sector_mask(points[1].map(f32::fract))
            } else {
                15
            };
            for at in rectangle(points, work.size, false) {
                cells.insert(at, mask);
            }
        }
        for (&at, &mask) in &cells {
            work.floor(at, level, mask, (!erase).then_some(keys[0]))?;
        }
        Ok(Tiles {
            work,
            layer,
            cells,
            keys,
            erase,
        })
    }

    fn floor_area(&self) -> Result<bool> {
        let Tiles {
            work,
            layer,
            cells,
            keys,
            erase,
        } = self.tiles()?;
        if cells.is_empty() {
            return Ok(false);
        }
        let id = work.lot();
        let package = work.package();
        let geometry = work.finish()?;
        let xml = if erase { None } else { self.xml.clone() };
        let quarter = self.turn.rem_euclid(8) as u8 / 2;
        let Some(paint) = swap::floor_paint(id, layer, &cells, keys, xml, quarter) else {
            return Ok(false);
        };
        let Some(paid) = funds::charge(self.end, |cost| paint.price(&package, cost)) else {
            return Ok(false);
        };
        if let Some(change) = &geometry {
            change.publish(true)?;
        }
        if let Some(materials) = paint.install() {
            return Ok(history::surfaces(geometry, materials, paid));
        }
        if let Some(change) = &geometry {
            change.publish(false)?;
        }
        Ok(false)
    }
}

pub(crate) fn roof_selection(tool: u32, product: Tgi) {
    use crate::saved_native_reader::roofs;
    let Some(id) = lot() else {
        return;
    };
    if !roofs::allowed(id, tool == 7) {
        return;
    }
    if tool == 21 {
        if product.type_id == oh_formats::types::ROOF_STYLE {
            roofs::edit::set_style(id, crate::resources::managed_key_bytes(Some(product)));
        }
        roofs::auto_roof(id);
        crate::user_tools::events::notify(3, 0, 0);
    } else {
        let apply = || -> Result<()> {
            let mut work = Workspace::open(id)?;
            work.roof_pattern(product)?;
            if let Some(change) = work.finish()? {
                // The selection of a material is free.
                ensure!(
                    history::structure(change, 0.),
                    "roof pattern publication failed"
                );
            }
            Ok(())
        };
        if let Err(error) = apply() {
            eprintln!("Cannot apply roof material. {error:#}");
        }
    }
}

/// The script hears nothing of a gesture that failed. The error tells the
/// caller what stopped it.
pub(crate) fn build(gesture: Gesture) -> Result<()> {
    changed(gesture.edit()?)
}

fn changed(changed: bool) -> Result<()> {
    ensure!(changed, "nothing to change there");
    Ok(())
}

/// [`build`] with the reason of a refusal.
#[cfg(test)]
pub(in crate::saved_native_reader) fn try_build(gesture: &Gesture) -> Result<bool> {
    gesture.edit()
}

pub(crate) fn finish_area(gesture: Gesture) -> Result<()> {
    changed(gesture.floor_area()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangle_perimeter_and_rotated_perimeter_are_closed() {
        for mode in [2, 3] {
            let corners = endpoints([2, 3], [6, 5], mode);
            assert_eq!(corners.first(), corners.last());
            for pair in corners.windows(2) {
                let [dx, dz] = [0, 1].map(|i| (pair[0][i] - pair[1][i]).abs());
                assert!(if mode == 2 { dx * dz == 0 } else { dx == dz });
            }
        }
    }

    #[test]
    fn a_ray_goes_on_to_the_floor_behind_a_wall() {
        let eye = [0., 10., 0.];
        let on_wall = [4., 2., 0.];
        assert_eq!(along_ray(on_wall, eye, 0.), Some([5., 0., 0.]));
        // On the floor already, and a floor that is behind the eye.
        assert_eq!(along_ray([4., 0., 1.], eye, 0.005), Some([4., 0., 1.]));
        assert_eq!(along_ray(on_wall, eye, 12.), None);
    }
}
