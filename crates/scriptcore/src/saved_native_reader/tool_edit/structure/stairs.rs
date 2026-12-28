//! A staircase owns a logical object, one portal per lane and independently
//! replaceable stair/rail styles. Stage them before publishing a command.
use super::super::{history, Gesture};
use super::{
    bytes, ensure, lot, price::RETURNED, types, Context, Reader, Result, Tgi, Workspace, READERS,
};
use crate::{
    catalog_products::lists,
    design::swap,
    object_factory,
    resources::read_installed_resource,
    route_search::world_lot::on_lot,
    save_resource_scope::active_package,
    saved_native_reader::{add_object_to_managers, routes::slot_portals::edit_flight},
    saved_world_routing::SavedWorldRouting,
    user_tools::funds,
};
use oh_formats::{
    lot::{
        ModularRailing as Railing, ModularStairGroup as Group, ModularStairPlacement as Flight,
        ModularStairPoint as Point, ModularStyle as Style,
    },
    objd,
};

const EMPTY: Tgi = Tgi {
    type_id: 0,
    group: 0,
    instance: 0,
};
const STEP: f32 = 0.1875;
type Face = (u32, [f32; 3], [Tgi; 3], Option<Vec<u16>>);

/// What a gesture did to the flights.
#[derive(Default)]
struct Rows {
    face: Option<Face>,
    owner: Option<u64>,
    created: bool,
}

pub(super) struct Path {
    stair: Flight,
    /// A hidden flight has no passages and comes back without them.
    open: bool,
    created: bool,
}

impl Path {
    pub(super) fn update(&self, reader: &mut Reader, lot: u64, redo: bool) -> Option<()> {
        edit_flight(reader, lot, self.stair, redo == self.created, self.open)
    }
}

pub(super) fn axes(orientation: u32) -> Option<[[f32; 2]; 2]> {
    let across = match orientation {
        0 => [0., -1.],
        2 => [-1., 0.],
        4 => [0., 1.],
        6 => [1., 0.],
        _ => return None,
    };
    Some([across, [-across[1], across[0]]])
}

fn delta([x, z]: [f32; 2], [u, v]: [f32; 2], n: f32) -> [f32; 2] {
    [x + u * n, z + v * n]
}
fn dot([x, z]: [f32; 2], [u, v]: [f32; 2]) -> f32 {
    x * u + z * v
}
fn origin(stair: Flight) -> [f32; 2] {
    [stair.from.x, stair.from.z]
}
fn end(stair: Flight) -> [f32; 2] {
    [stair.to.x, stair.to.z]
}

fn selected(stair: Flight, at: [f32; 2], level: i32) -> Option<[f32; 2]> {
    if !(stair.to.level..=stair.from.level).contains(&level) {
        return None;
    }
    let [across, down] = axes(stair.orientation)?;
    let span = delta(end(stair), origin(stair), -1.);
    let hit = delta(at, origin(stair), -1.);
    let lateral = dot(hit, across);
    let width = dot(span, across);
    let run = dot(span, down);
    if width <= 0.
        || run <= 0.
        || !(-0.25..=width + 0.25).contains(&lateral)
        || !(-0.25..=run + 0.25).contains(&dot(hit, down))
    {
        return None;
    }
    Some(delta(
        origin(stair),
        across,
        lateral.round().clamp(0., width),
    ))
}

fn write_style(data: &mut Vec<u8>, style: Style, version: u32, null: u16) {
    data.extend(style.catalog.to_le_bytes());
    if version >= 5 {
        for index in style.finishes.unwrap_or([null; 3]) {
            data.extend(index.to_le_bytes());
        }
    }
}

fn encode(
    groups: &[Group],
    original: &[u8],
    count: usize,
    removed: Option<u32>,
    null: u16,
) -> Result<Vec<u8>> {
    let version = u32::from_le_bytes(original[..4].try_into()?);
    let mut data = version.to_le_bytes().to_vec();
    data.extend(u32::try_from(groups.len())?.to_le_bytes());
    for group in groups {
        let p = group.placement;
        data.extend(p.id.to_le_bytes());
        write_style(&mut data, group.style, version, null);
        data.extend(p.owner.to_le_bytes());
        data.extend(p.orientation.to_le_bytes());
        for pt in [p.from, p.to] {
            data.extend(pt.x.to_le_bytes());
            data.extend(pt.z.to_le_bytes());
            data.extend(pt.level.to_le_bytes());
        }
        data.extend(u32::try_from(group.railings.len())?.to_le_bytes());
        for rail in &group.railings {
            data.extend(rail.id.to_le_bytes());
            write_style(&mut data, rail.style, version, null);
            for x in rail.anchor {
                data.extend(x.to_le_bytes());
            }
        }
    }
    if version >= 4 {
        let tail = original.get(count..).context("missing stair state table")?;
        let mut rows = Vec::new();
        let size = if version == 6 { 5 } else { 4 };
        for record in tail
            .get(4..)
            .context("invalid stair states")?
            .chunks_exact(size)
        {
            if Some(u32::from_le_bytes(record[..4].try_into()?)) != removed {
                rows.extend_from_slice(record);
            }
        }
        data.extend(u32::try_from(rows.len() / size)?.to_le_bytes());
        data.extend(rows);
    }
    Ok(data)
}

pub(super) fn tail_offset(groups: &[Group], bytes: &[u8]) -> Result<usize> {
    let version = u32::from_le_bytes(bytes[..4].try_into()?);
    let prefix = if version >= 5 { 12 } else { 6 };
    Ok(8 + groups
        .iter()
        .map(|g| prefix + 40 + g.railings.len() * (prefix + 8))
        .sum::<usize>())
}

fn next_rail(groups: &[Group]) -> Result<u32> {
    groups
        .iter()
        .flat_map(|g| &g.railings)
        .map(|r| r.id)
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .context("railing IDs exhausted")
}

impl Workspace {
    fn stair_style(&mut self, key: Tgi, kind: u32) -> Result<Style> {
        ensure!(key.type_id == kind, "wrong stair product");
        objd::parse_modular_models(kind, &read_installed_resource(key)?)?;
        Ok(Style {
            catalog: self.ordinal(key)?,
            finishes: Some([self.ordinal(EMPTY)?; 3]),
        })
    }

    fn layout(&self, gesture: &Gesture, points: [[f32; 2]; 2], level: i32) -> Result<Flight> {
        let width = gesture.stairs.0;
        ensure!(
            (1..=self.size[0].max(self.size[1])).contains(&width),
            "invalid flight width"
        );
        let [start, end] = points;
        let [x, z] = delta(end, start, -1.);
        let orientation = if x.abs().max(z.abs()) < 0.5 {
            gesture.turn.rem_euclid(8) as u32
        } else if x.abs() >= z.abs() {
            if x > 0. {
                0
            } else {
                4
            }
        } else if z > 0. {
            6
        } else {
            2
        };
        let [across, down] = axes(orientation).context("invalid flight orientation")?;
        let from = start.map(f32::round);
        let top = if level < self.levels[1] {
            level + 1
        } else {
            level
        };
        let bottom = top - 1;
        let upper = self.point(from, top)?[1];
        let lower = self.point(from, bottom)?[1];
        let steps = ((upper - lower) / STEP).round();
        ensure!(
            steps >= 1. && steps <= 4. * self.size[0].max(self.size[1]) as f32,
            "invalid stair rise"
        );
        let to = delta(delta(from, across, width as f32), down, steps * 0.25);
        for p in [from, to] {
            ensure!(
                p.into_iter()
                    .zip(self.size)
                    .all(|(n, max)| (0. ..=max as f32).contains(&n)),
                "stair outside lot"
            );
        }
        let path = Flight {
            id: 0,
            owner: 0,
            orientation,
            from: Point {
                x: from[0],
                z: from[1],
                level: top,
            },
            to: Point {
                x: to[0],
                z: to[1],
                level: bottom,
            },
            state: None,
        };
        for lane in 0..width {
            let p = delta(from, across, lane as f32 + 0.5);
            let q = delta(p, down, steps * 0.25);
            ensure!(
                (self.point(p, top)?[1] - self.point(q, bottom)?[1] - STEP * steps).abs()
                    <= STEP * 0.5,
                "stair does not reach lower floor"
            );
        }
        Ok(path)
    }

    /// The first bottom slot can lie past the lot's edge. It then takes the
    /// height of the edge.
    fn stair_pose(&self, path: &Flight) -> Result<([f32; 3], [f32; 3])> {
        let lanes = SavedWorldRouting::stair_lanes(path).context("invalid stair width")?;
        let start = lanes.first().context("stair without lanes")?.start;
        let height = lot::floors::HeightGrid::parse(&self.heights)?
            .height(
                on_lot([start.x, start.z], self.size),
                self.layer(start.level)?,
            )
            .context("point outside elevation grid")? as f32;
        SavedWorldRouting::stair_pose(path, height, |at| self.plot.local_to_world(at))
            .context("invalid stair direction")
    }

    fn rail_edit(
        &mut self,
        groups: &mut [Group],
        gesture: &Gesture,
        at: [f32; 2],
        level: i32,
    ) -> Result<Option<Face>> {
        let next = next_rail(groups)?;
        let (index, anchor) = groups
            .iter()
            .enumerate()
            .find_map(|(i, g)| selected(g.placement, at, level).map(|p| (i, p)))
            .context("no flight at pick")?;
        let group = &mut groups[index];
        let position = group.railings.iter().position(|r| r.anchor == anchor);
        if gesture.modifiers & 1 != 0 {
            group
                .railings
                .remove(position.context("no railing on selected lane")?);
            return Ok(None);
        }
        let style = self.stair_style(gesture.keys[0], types::RAILING_STYLE)?;
        if let Some(index) = position {
            group.railings[index].style = style;
        } else {
            group.railings.push(Railing {
                id: next,
                style,
                anchor,
            });
        }
        let p = group.placement;
        let down = axes(p.orientation).context("invalid railing orientation")?[1];
        let point = self.point(delta(anchor, down, 0.25), p.from.level)?;
        Ok(Some((6, point, gesture.keys, gesture.xml.clone())))
    }

    fn register_stair(
        &mut self,
        rows: &mut Vec<Group>,
        gesture: &Gesture,
        mut path: Flight,
        owner: u64,
    ) -> Result<Face> {
        path.id = rows
            .iter()
            .map(|g| g.placement.id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .context("stair IDs exhausted")?;
        path.owner = owner;
        let [across, down] = axes(path.orientation).context("invalid turn")?;
        SavedWorldRouting::stair_lanes(&path).context("invalid stair width")?;
        let style = self.stair_style(gesture.keys[0], types::STAIR_STYLE)?;
        let mut railings = Vec::new();
        if gesture.stairs.1 {
            let catalog = read_installed_resource(gesture.keys[0])?;
            if let Some(product) = objd::build::stair_railing(&catalog)? {
                let rail = self.stair_style(product, types::RAILING_STYLE)?;
                let first = next_rail(rows)?;
                for (i, lane) in [0., gesture.stairs.0 as f32].into_iter().enumerate() {
                    railings.push(Railing {
                        id: first
                            .checked_add(i as u32)
                            .context("railing IDs exhausted")?,
                        anchor: delta(origin(path), across, lane),
                        style: rail,
                    });
                }
            }
        }
        self.stair = Some(Path {
            stair: path,
            open: true,
            created: true,
        });
        rows.push(Group {
            placement: path,
            style,
            railings,
        });
        let at = delta(delta(origin(path), across, 0.5), down, 0.25);
        Ok((
            5,
            self.point(at, path.from.level)?,
            gesture.keys,
            gesture.xml.clone(),
        ))
    }

    fn remove_stair(&mut self, rows: &mut Vec<Group>, index: usize) -> Result<Flight> {
        let path = rows.remove(index).placement;
        let readers = READERS
            .lock()
            .map_err(|_| anyhow::anyhow!("reader unavailable"))?;
        let routing = readers
            .active
            .as_ref()
            .and_then(|r| r.routing.as_ref())
            .context("missing routes")?;
        let open = routing
            .portals_for_owner(self.lot, path.owner)
            .next()
            .is_some();
        self.stair = Some(Path {
            stair: path,
            open,
            created: false,
        });
        Ok(path)
    }

    /// The lot after the gesture, without an object for a new flight.
    pub(in crate::saved_native_reader::tool_edit) fn staged_stair(
        mut self,
        gesture: &Gesture,
        points: [[f32; 2]; 2],
        level: i32,
    ) -> Result<Option<super::Change>> {
        self.stair_rows(gesture, points, level, |_, _| Ok(0))?;
        self.finish()
    }

    /// Stages the table of the flights. `owner` makes the object of a new one.
    fn stair_rows(
        &mut self,
        gesture: &Gesture,
        points: [[f32; 2]; 2],
        level: i32,
        owner: impl FnOnce(&Self, &Flight) -> Result<u64>,
    ) -> Result<Rows> {
        let key = self.key(lot::MODULAR_STAIRS_TYPE, 0);
        let original = bytes(&self.package, key)?.unwrap_or_else(|| {
            [6u32, 0, 0]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect()
        });
        let mut groups = lot::parse_modular_stair_groups(&original)?;
        let count = tail_offset(&groups, &original)?;
        let mut removed = None;
        let mut edit = Rows::default();
        if gesture.tool == 17 {
            edit.face = self.rail_edit(&mut groups, gesture, points[1], level)?;
        } else if gesture.modifiers & 1 != 0 || matches!(gesture.tool, 12 | 50) {
            let index = groups
                .iter()
                .position(|g| selected(g.placement, points[1], level).is_some())
                .context("no flight to remove")?;
            let path = self.remove_stair(&mut groups, index)?;
            removed = Some(path.id);
            edit.owner = Some(path.owner);
        } else {
            let path = self.layout(gesture, points, level)?;
            ensure!(
                !groups.iter().any(|g| {
                    let old = g.placement;
                    old.to.level == path.to.level
                        && (0..2).all(|i| {
                            let a = origin(path)[i];
                            let b = end(path)[i];
                            let c = origin(old)[i];
                            let d = end(old)[i];
                            a.min(b) < c.max(d) && c.min(d) < a.max(b)
                        })
                }),
                "stair intersects another flight"
            );
            let id = owner(self, &path)?;
            edit.face = Some(self.register_stair(&mut groups, gesture, path, id)?);
            edit.created = true;
            edit.owner = Some(id);
        }
        let empty = self.ordinal(EMPTY)?;
        self.streams
            .insert(key, encode(&groups, &original, count, removed, empty)?);
        Ok(edit)
    }

    pub(in crate::saved_native_reader::tool_edit) fn stair(
        mut self,
        gesture: &Gesture,
        points: [[f32; 2]; 2],
        level: i32,
    ) -> Result<bool> {
        let lot_id = self.lot;
        // Hold a cleanup guard until the helper is referenced by an undoable command.
        let mut helper = PendingHelper(None);
        let Rows {
            face,
            owner,
            created,
        } = self.stair_rows(gesture, points, level, |work, path| {
            let product =
                lists::stair_owner().context("no staircase helper in the installed catalog")?;
            let id = object_factory::create_pinned(product, &[]);
            ensure!(id != 0, "failed to create stair owner");
            helper.0 = Some(id);
            let (position, facing) = work.stair_pose(path)?;
            ensure!(
                add_object_to_managers(id, lot_id, position, facing) != 0,
                "stair helper placement failed"
            );
            Ok(id)
        })?;
        let mut change = self.finish()?;
        let face = face
            .filter(|face| face.3.as_ref().is_some_and(|s| !s.is_empty()) || face.2[1] != EMPTY);
        if owner.is_none() && face.is_none() {
            // Railings have no price.
            return Ok(change.is_some_and(|change| history::structure(change, 0.)));
        }
        let Some(edit) = &change else {
            return Ok(false);
        };
        let Some(paid) = funds::charge(gesture.end, |cost| edit.price(RETURNED, cost)) else {
            return Ok(false);
        };
        edit.publish(true)?;
        let mut material = match face {
            Some(face) => {
                let package = active_package()?.context("missing save")?;
                let paint = swap::blueprint_paint(&package, lot_id, vec![face]);
                let Some(change) = paint.and_then(|paint| paint.install()) else {
                    edit.publish(false)?;
                    return Ok(false);
                };
                Some(change)
            }
            _ => None,
        };
        if let Some(owner) = owner {
            if history::flight(lot_id, owner, created, &mut change, &mut material, paid) {
                helper.0 = None;
                return Ok(true);
            }
            if let Some(finish) = material {
                if let Some(reader) = READERS.lock().ok().as_mut().and_then(|r| r.active.as_mut()) {
                    finish.apply(reader, false);
                }
            }
            if let Some(edit) = change {
                edit.publish(false)?;
            }
            Ok(false)
        } else {
            Ok(history::surfaces(
                change,
                material.context("missing railing finish")?,
                paid,
            ))
        }
    }
}

struct PendingHelper(Option<u64>);
impl Drop for PendingHelper {
    fn drop(&mut self) {
        if let Some(id) = self.0.take() {
            object_factory::destroy(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn flight() -> Flight {
        Flight {
            id: 125,
            owner: 1001,
            orientation: 0,
            from: Point {
                x: 3.,
                z: 6.,
                level: 1,
            },
            to: Point {
                x: 7.,
                z: 4.,
                level: 0,
            },
            state: None,
        }
    }
    #[test]
    fn nearest_rail_and_directed_portals_follow_the_same_width() {
        let path = flight();
        assert_eq!(selected(path, [4., 4.05], 0), Some([3., 4.]));
        assert_eq!(selected(path, [5., 5.9], 1), Some([3., 6.]));
        assert_eq!(selected(path, [6., 3.], 0), None);
        let portals = SavedWorldRouting::stair_lanes(&path).unwrap();
        assert_eq!(portals.len(), 2);
        assert_eq!(portals[0].start.level, 0);
        assert_eq!(portals[1].end.level, 1);
    }

    #[test]
    fn rows_retain_independent_state_and_rail_keys() -> Result<()> {
        let style = Style {
            catalog: 7,
            finishes: Some([8, 9, 10]),
        };
        let group = Group {
            placement: flight(),
            style,
            railings: vec![Railing {
                id: 3,
                style,
                anchor: [3., 4.],
            }],
        };
        let mut bytes: Vec<_> = [6u32, 0, 1, 125]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        bytes.push(0);
        let result = encode(std::slice::from_ref(&group), &bytes, 8, None, 0)?;
        let mut decoded = lot::parse_modular_stair_groups(&result)?.remove(0);
        assert_eq!(decoded.placement.state.take(), Some(false));
        assert_eq!(decoded, group);
        let stripped = encode(&[], &result, tail_offset(&[group], &result)?, Some(125), 1)?;
        assert_eq!(
            stripped,
            [6u32, 0, 0]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
        );
        Ok(())
    }
}
