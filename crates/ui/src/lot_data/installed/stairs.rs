//! Build/Buy stairs share a saved owner with a set of modular scene instances.

use std::{
    collections::{btree_map::Entry, BTreeMap},
    f32::consts::{FRAC_PI_2, PI},
};

use anyhow::{bail, ensure, Context, Result};
use glam::Vec2;
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    character_materials::Recipe,
    lot::{self, ModularStairGroup, ModularStyle},
    objd, types,
};
use oh_vfs::Vfs;
use oh_world::lot::{AssetKey, LotSpec, ObjectSpec};

use super::{grid_point, rendered_level, resource, ObjectAppearance, PLATFORM_WALL_ID};

#[derive(Default)]
pub(in crate::lot_data) struct Stairs {
    edited: bool,
    empty_finishes: std::collections::BTreeSet<u16>,
    flights: Vec<Flight>,
    styles: BTreeMap<u16, Tgi>,
    finishes: BTreeMap<u16, (Tgi, Recipe)>,
}

struct Flight {
    owner: u64,
    level: u32,
    yaw: f32,
    pieces: Vec<Piece>,
}

struct Piece {
    railing: Option<u32>,
    position: [f32; 3],
    style: ModularStyle,
    part: Part,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Tile,
    Step,
    Trim,
    Rail,
    ShortRail,
    Post,
}

pub(super) fn read(
    package: &Package,
    lot: Tgi,
    spec: &LotSpec,
    heights: &lot::HeightGrid<'_>,
    lowest: i32,
    issues: &mut Vec<String>,
) -> Result<Stairs> {
    let mut stairs = Stairs::default();
    let key = lot::companion_key(lot, lot::MODULAR_STAIRS_TYPE);
    let mut entries = package.entries().iter();
    let Some(entry) = entries.find(|entry| entry.tgi == key && entry.has_stream()) else {
        return Ok(stairs);
    };
    let groups = lot::parse_modular_stair_groups(&package.read(entry)?)?;
    stairs.edited = package.is_edited(entry);
    if groups.is_empty() {
        return Ok(stairs);
    }
    let room_data = resource(package, lot::rooms::resource_key(lot.instance))?;
    let rooms = lot::rooms::parse(&room_data)?;
    // A hidden flight stays in the table without being drawn.
    let hidden = |group: &ModularStairGroup| group.placement.state == Some(true);
    for group in groups.into_iter().filter(|group| !hidden(group)) {
        match flight(&group, spec, lowest, heights, &rooms) {
            Ok(flight) => stairs.flights.push(flight),
            Err(error) => issues.push(format!("Stair {}: {error:#}", group.placement.id)),
        }
    }
    Ok(stairs)
}

fn flight(
    group: &ModularStairGroup,
    spec: &LotSpec,
    lowest: i32,
    heights: &lot::HeightGrid<'_>,
    rooms: &lot::rooms::RoomGrid<'_>,
) -> Result<Flight> {
    let stair = group.placement;
    let from = Vec2::new(stair.from.x, stair.from.z);
    let to = Vec2::new(stair.to.x, stair.to.z);
    let (across, yaw) = match stair.orientation {
        0 => (Vec2::NEG_Y, PI),
        2 => (Vec2::NEG_X, -FRAC_PI_2),
        4 => (Vec2::Y, 0.),
        6 => (Vec2::X, FRAC_PI_2),
        _ => bail!("invalid stair orientation"),
    };
    let down = across.perp();
    let width = (to - from).dot(across);
    let steps = (to - from).dot(down) * 4.;
    ensure!(
        width > 0. && width.fract() == 0. && steps > 0. && steps.fract() == 0.,
        "invalid stair extent"
    );
    ensure!(
        from.min(to).cmpge(Vec2::ZERO).all()
            && from
                .max(to)
                .cmple(Vec2::from_array(spec.size.map(|x| x as f32)))
                .all(),
        "stair outside lot"
    );
    ensure!(
        matches!(stair.from.level.checked_sub(stair.to.level), Some(0 | 1)),
        "stair spans multiple floors"
    );
    let level = rendered_level(&spec.levels, lowest, stair.to.level)
        .context("missing stair display level")?;
    let upper = u32::try_from(
        stair
            .from
            .level
            .checked_sub(lowest)
            .context("stair level overflow")?,
    )?;
    let count = steps as u32;
    let width = width as u32;
    let edge = |a: Vec2, b: Vec2, level: u32, platform: bool| {
        let [a, b] = [a, b].map(|p| p.to_array().map(|x| x as u32));
        spec.walls.iter().any(|wall| {
            wall.level == level
                && (wall.id & PLATFORM_WALL_ID != 0) == platform
                && ((wall.from == a && wall.to == b) || (wall.from == b && wall.to == a))
        })
    };
    let top = |p: Vec2| -> Result<f32> {
        let [x, z] =
            grid_point(p.to_array(), spec.size).context("stair starts off the vertex grid")?;
        Ok(heights
            .sample(upper, x, z)
            .context("missing stair height")?
            - level.elevation)
    };
    let mut pieces = Vec::new();
    // Each mesh is authored with its origin at the low end and +X uphill.
    // Visit whole tiles from the top, then the remaining quarter-tile treads.
    let mut row =
        |start: Vec2, mut y: f32, style: ModularStyle, kind: Part, railing: Option<u32>| {
            let mut p = start;
            if kind == Part::Rail {
                pieces.push(Piece {
                    railing,
                    position: [p.x, y, p.y],
                    style,
                    part: Part::Post,
                });
            }
            for n in (0..count / 4).map(|_| 4).chain((0..count % 4).map(|_| 1)) {
                let next = p + down * (n as f32 * 0.25);
                y -= n as f32 * 0.1875;
                let part = match (kind, n) {
                    (Part::Tile, 1) => Part::Step,
                    (Part::Rail, 1) => Part::ShortRail,
                    _ => kind,
                };
                if part != Part::Trim || !edge(p, next, level.id, false) {
                    pieces.push(Piece {
                        railing,
                        position: [next.x, y, next.y],
                        style,
                        part,
                    });
                }
                p = next;
            }
            if kind == Part::Rail {
                pieces.push(Piece {
                    railing,
                    position: [p.x, y, p.y],
                    style,
                    part: Part::Post,
                });
            }
        };
    for lane in 0..width {
        let corner = from + across * lane as f32;
        ensure!(
            !edge(corner, corner + across, upper, true),
            "stair adjoins a platform"
        );
        row(
            corner + across * 0.5,
            top(corner)?,
            group.style,
            Part::Tile,
            None,
        );
    }
    // Test both inset corners on the lower floor; room zero is outdoors.
    let inset = (to - from).signum() * 0.1;
    let room = |p: Vec2| rooms.room(p.to_array(), level.id).unwrap_or_default();
    if upper != level.id
        && count.is_multiple_of(4)
        && room(from + inset) != 0
        && room(from + inset) == room(to - inset)
    {
        for side in [0., width as f32] {
            row(
                from + across * side,
                top(from)?,
                group.style,
                Part::Trim,
                None,
            );
        }
    }
    for rail in &group.railings {
        let anchor = Vec2::from_array(rail.anchor);
        let lateral = (anchor - from).dot(across);
        ensure!(
            (0. ..=width as f32).contains(&lateral) && (anchor - from).dot(down) == 0.,
            "railing is outside the flight"
        );
        row(anchor, top(anchor)?, rail.style, Part::Rail, Some(rail.id));
    }
    Ok(Flight {
        owner: stair.owner,
        level: level.id,
        yaw,
        pieces,
    })
}

impl Stairs {
    pub(super) fn bind(
        &mut self,
        keys: &BTreeMap<u16, Tgi>,
        mut recipe: impl FnMut(u16) -> Option<(Tgi, Recipe)>,
    ) {
        for piece in self.flights.iter().flat_map(|flight| &flight.pieces) {
            let style = piece.style;
            if let Some(&key) = keys.get(&style.catalog) {
                self.styles.insert(style.catalog, key);
            }
            let Some([id, _, _]) = style.finishes else {
                continue;
            };
            if keys.get(&id).is_some_and(|key| key.type_id == 0) {
                self.empty_finishes.insert(id);
                continue;
            }
            if let Entry::Vacant(entry) = self.finishes.entry(id) {
                if let Some(program) = recipe(id) {
                    entry.insert(program);
                }
            }
        }
    }

    pub(in crate::lot_data) fn apply(
        self,
        spec: &mut LotSpec,
        vfs: &Vfs,
        appearance: &mut ObjectAppearance,
    ) -> Vec<String> {
        let mut styles = BTreeMap::new();
        let mut models = BTreeMap::new();
        self.expand(spec, appearance, |key, part| {
            let links = match styles.entry(key) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let source = vfs
                        .find(&key)
                        .with_context(|| format!("missing stair style {key}"))?;
                    entry.insert(objd::parse_modular_models(
                        key.type_id,
                        &vfs.read(&source)?,
                    )?)
                }
            };
            let proxy = match part {
                Part::Tile | Part::Rail => links.tile,
                Part::Step | Part::ShortRail => links.step,
                Part::Trim | Part::Post => links.trim,
            };
            let Some(proxy) = proxy else { return Ok(None) };
            if let Some(&model) = models.get(&proxy) {
                return Ok(Some(model));
            }
            let source = vfs
                .find(&proxy)
                .with_context(|| format!("missing stair proxy {proxy}"))?;
            let model = super::proxy_model(vfs, &vfs.read(&source)?)?
                .with_context(|| format!("no model for stair proxy {proxy}"))?;
            models.insert(proxy, model);
            Ok(Some(model))
        })
    }

    fn expand(
        self,
        spec: &mut LotSpec,
        appearance: &mut ObjectAppearance,
        mut model: impl FnMut(Tgi, Part) -> Result<Option<Tgi>>,
    ) -> Vec<String> {
        let mut issues = Vec::new();
        if self.flights.is_empty() {
            return issues;
        }
        let mut owners = BTreeMap::new();
        for (index, object) in spec.objects.iter().enumerate() {
            if let Some(&owner) = appearance.native_ids.get(&object.id) {
                owners
                    .entry(owner)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(index));
            }
        }
        let mut last_id = appearance
            .native_ids
            .keys()
            .copied()
            .chain(spec.objects.iter().map(|object| object.id))
            .max()
            .unwrap_or_default();
        for flight in self.flights {
            // Resolve every required part before changing the original placement.
            let build = || -> Result<_> {
                // Live helpers are held by ScriptCore. Their object row is
                // absent from the old on-disk placement list until save.
                let index = match owners.remove(&flight.owner) {
                    Some(Some(index)) => Some(index),
                    None if self.edited => None,
                    _ => bail!("no unique stair owner"),
                };
                let mut pieces = Vec::new();
                for piece in flight.pieces {
                    let style = piece.style;
                    let key = *self
                        .styles
                        .get(&style.catalog)
                        .context("unknown stair style")?;
                    let railing = matches!(piece.part, Part::Rail | Part::ShortRail | Part::Post);
                    ensure!(
                        key.type_id
                            == if railing {
                                types::RAILING_STYLE
                            } else {
                                types::STAIR_STYLE
                            },
                        "wrong stair catalog type"
                    );
                    let link = model(key, piece.part)?;
                    if piece.part == Part::Trim && link.is_none() {
                        continue;
                    }
                    let link = link.context("missing stair component")?;
                    let diffuse = style
                        .finishes
                        .filter(|[id, _, _]| !self.empty_finishes.contains(id))
                        .map(|[id, _, _]| {
                            self.finishes
                                .get(&id)
                                .map(|(key, _)| *key)
                                .context("unresolved stair diffuse")
                        })
                        .transpose()?;
                    let id = if let Some(index) = index.filter(|_| pieces.is_empty()) {
                        spec.objects[index].id
                    } else {
                        let increment = pieces.len() + usize::from(index.is_none());
                        last_id
                            .checked_add(u32::try_from(increment)?)
                            .context("stair placement ID overflow")?
                    };
                    pieces.push((
                        ObjectSpec {
                            id,
                            level: flight.level,
                            room: None,
                            model: AssetKey(link),
                            position: piece.position,
                            yaw: flight.yaw,
                            tilt: None,
                            scale: 1.,
                        },
                        diffuse,
                        piece.railing,
                    ));
                }
                Ok((index, pieces))
            };
            match build() {
                Err(error) => issues.push(format!("Stair owner {:016X}: {error:#}", flight.owner)),
                Ok((index, pieces)) => {
                    let hideable =
                        index.is_none_or(|i| appearance.hideable.contains(&spec.objects[i].id));
                    for (piece, diffuse, railing) in pieces {
                        let id = piece.id;
                        appearance.stair_parts.insert(id, (flight.owner, railing));
                        appearance.native_ids.insert(id, flight.owner);
                        if hideable {
                            appearance.hideable.insert(id);
                        }
                        if let Some(diffuse) = diffuse {
                            appearance.diffuse.insert(id, diffuse);
                        } else {
                            appearance.diffuse.remove(&id);
                        }
                        if let Some(index) = index.filter(|&i| id == spec.objects[i].id) {
                            spec.objects[index] = piece;
                        } else {
                            last_id = id;
                            spec.objects.push(piece);
                        }
                    }
                }
            }
        }
        for (key, recipe) in self.finishes.into_values() {
            appearance.recipes.entry(key).or_insert(recipe);
        }
        issues
    }
}

#[cfg(test)]
mod tests;
