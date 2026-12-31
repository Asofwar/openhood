//! Realization replaces placed room previews with a single reversible edit.
//! Leave the source previews in the manager until every new object and
//! material is ready, including scripted construction and slot attachment.

mod read;

use self::read::{Plan, Style};
use super::{
    blueprint_candidates, funds, history, is_blueprint,
    structure::{price::RETURNED, Workspace},
    READERS,
};
use crate::{catalog_products::lists, design, object_factory, saved_native_reader};
use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_world::native_objects::NativeWorldPose;
use std::collections::BTreeMap;

type Face = (u32, [f32; 3], [Tgi; 3], Option<Vec<u16>>);
const EMPTY: Tgi = Tgi {
    type_id: 0,
    group: 0,
    instance: 0,
};

struct Frame {
    anchor: [f32; 2],
    quarter: u32,
    level: i32,
    pose: NativeWorldPose,
}

impl Frame {
    fn read(work: &Workspace, id: u64) -> Result<Self> {
        let pose = READERS
            .lock()
            .ok()
            .and_then(|readers| readers.active.as_ref()?.world.world_pose(id))
            .context("missing blueprint transform")?;
        let [x, _, z] = work.plot.world_to_local(pose.position);
        let [rx, _, rz] = work.plot.world_to_local(pose.transform_point([1., 0., 0.]));
        let turn = (rz - z).atan2(rx - x) / std::f32::consts::FRAC_PI_2;
        ensure!(
            turn.is_finite() && (turn - turn.round()).abs() < 0.001,
            "non-cardinal blueprint"
        );
        let quarter = (turn.round() as i32).rem_euclid(4) as u32;
        let level = work.level_at(pose.position)?;
        // Avoid dropping a cell when the rotated lot frame round-trips an
        // integral anchor a few floating-point units below its original value.
        let anchor = [x, z].map(|value| {
            if (value - value.round()).abs() < 0.0001 {
                value.round()
            } else {
                value.floor()
            }
        });
        Ok(Self {
            anchor,
            quarter,
            level,
            pose,
        })
    }

    fn point(&self, [x, z]: [f32; 2]) -> [f32; 2] {
        let [u, v] = match self.quarter {
            0 => [x, z],
            1 => [-z, x],
            2 => [-x, -z],
            _ => [z, -x],
        };
        [self.anchor[0] + u, self.anchor[1] + v]
    }

    fn tile(&self, at: [f32; 2], size: [u32; 2]) -> Result<[u32; 2]> {
        let [x, z] = self.point(at.map(|v| v + 0.5));
        ensure!(
            (0. ..size[0] as f32).contains(&x) && (0. ..size[1] as f32).contains(&z),
            "blueprint floor outside lot"
        );
        Ok([x.floor() as u32, z.floor() as u32])
    }

    fn facing(&self, angle: f32) -> [f32; 3] {
        let (sin, cos) = angle.sin_cos();
        let x = self.pose.x_axis();
        let z = self.pose.z_axis();
        std::array::from_fn(|i| sin * x[i] + cos * z[i])
    }
}

struct Object {
    key: Tgi,
    point: [f32; 3],
    facing: [f32; 3],
    shifted: bool,
    parent: Option<(usize, u32)>,
    xml: Option<Vec<u16>>,
}

fn diagonal_flags(flags: u32, shifted: bool) -> u32 {
    const DIAGONAL_SHIFT: u32 = 1 << 2;
    (flags & !DIAGONAL_SHIFT) | if shifted { DIAGONAL_SHIFT } else { 0 }
}

fn place_diagonal(id: u64, shifted: bool) -> Result<()> {
    let mut readers = READERS
        .lock()
        .ok()
        .context("blueprint reader unavailable")?;
    let world = &mut readers
        .active
        .as_mut()
        .context("missing blueprint world")?
        .world;
    let state = world
        .handle_for_guid(id)
        .and_then(|handle| world.get(handle))
        .context("missing blueprint object")?;
    let Some(mut at) = state.location else {
        return Ok(());
    };
    let group = state.group;
    let flags = diagonal_flags(at.flags, shifted);
    if at.flags != flags {
        at.flags = flags;
        world
            .set_placement(id, group, at)
            .context("blueprint diagonal placement refused")?;
    }
    Ok(())
}

#[derive(Eq, PartialEq, Ord, PartialOrd)]
struct Brush {
    quarter: u8,
    keys: [Tgi; 3],
    xml: Option<Vec<u16>>,
}

type Cells = BTreeMap<[u32; 2], u8>;

// Resolve overlaps in placement order before batching by material. A later
// room can replace one triangle without repainting the rest of the tile.
#[derive(Default)]
struct Floors {
    palette: BTreeMap<(i32, Brush), usize>,
    tiles: BTreeMap<(i32, [u32; 2]), [Option<usize>; 4]>,
}

impl Floors {
    fn put(&mut self, level: i32, tile: [u32; 2], mask: u8, brush: Option<Brush>) {
        let index = brush.map(|brush| {
            let next = self.palette.len();
            *self.palette.entry((level, brush)).or_insert(next)
        });
        let owners = self.tiles.entry((level, tile)).or_default();
        for (sector, owner) in owners.iter_mut().enumerate() {
            if mask & (1 << sector) != 0 {
                *owner = index;
            }
        }
    }

    fn batches(self) -> impl Iterator<Item = (i32, Brush, Cells)> {
        let mut cells = vec![Cells::new(); self.palette.len()];
        for ((_, tile), owners) in self.tiles {
            for (sector, owner) in owners.into_iter().enumerate() {
                if let Some(index) = owner {
                    *cells[index].entry(tile).or_default() |= 1 << sector;
                }
            }
        }
        self.palette
            .into_iter()
            .filter_map(move |((level, brush), index)| {
                let batch = std::mem::take(&mut cells[index]);
                (!batch.is_empty()).then_some((level, brush, batch))
            })
    }
}

#[derive(Default)]
struct Contents {
    sources: Vec<u64>,
    items: Vec<Object>,
    faces: Vec<Face>,
    floors: Floors,
}

fn text(plan: &Plan, style: Style) -> Option<Vec<u16>> {
    if let Some(index) = style.custom {
        return plan.presets.get(index).cloned();
    }
    if style.preset == 0 {
        return None;
    }
    crate::design_presets::xml_for(style.product, style.preset)
}

fn finish(plan: &Plan, kind: u32, style: Style) -> Option<([Tgi; 3], Option<Vec<u16>>)> {
    if style.product == EMPTY {
        return None;
    }
    Some(if style.custom.is_some() {
        ([style.product, EMPTY, EMPTY], text(plan, style))
    } else {
        design::swap::preset(kind, style.product, style.preset)
            .unwrap_or(([style.product, EMPTY, EMPTY], None))
    })
}

impl Contents {
    fn stage(&mut self, work: &mut Workspace, id: u64, plan: &Plan) -> Result<()> {
        let frame = Frame::read(work, id)?;
        let base = self.items.len();
        let standard = lists::tool_default(0);
        // The walls of a pool come before its water and need its level too.
        for floor in plan.floors.iter().filter(|floor| floor.style.is_none()) {
            let level = frame.level.checked_add(floor.level);
            work.water_level(level.context("blueprint pool level")?)?;
        }
        for part in &plan.partitions {
            let floor = frame
                .level
                .checked_add(part.level)
                .context("blueprint level overflow")?;
            let [start, end] =
                [part.start, part.end].map(|p| frame.point(p).map(|x| x.round() as i32));
            let product = part
                .style
                .map(|s| s.product)
                .or(standard)
                .context("missing wall product")?;
            if part.post {
                work.post(start, floor, product)?;
                continue;
            }
            work.wall(start, end, floor, Some(product))?;
            let [dx, dz] = [(end[0] - start[0]) as f32, (end[1] - start[1]) as f32];
            let length = dx.hypot(dz);
            if length == 0. {
                continue;
            }
            for (side, style) in part.sides.iter().enumerate() {
                let Some(style) = *style else {
                    continue;
                };
                let normal = if side == 0 { 0.125 } else { -0.125 };
                let at = [
                    start[0] as f32 + dx * 0.5 - dz * normal / length,
                    start[1] as f32 + dz * 0.5 + dx * normal / length,
                ];
                let mut point = work.point(at, floor)?;
                point[1] += 0.5;
                if let Some((keys, xml)) = finish(plan, 3, style) {
                    self.faces.push((3, point, keys, xml));
                }
            }
        }
        for floor in &plan.floors {
            let level = frame
                .level
                .checked_add(floor.level)
                .context("blueprint floor level")?;
            let tile = frame.tile(floor.at, work.size)?;
            let (mask, quarter) = floor.rotated(frame.quarter);
            if let Some(style) = floor.style {
                work.floor(tile, level, mask, Some(style.product))?;
                let brush = finish(plan, 2, style).map(|(keys, xml)| Brush { quarter, keys, xml });
                self.floors.put(level, tile, mask, brush);
            } else {
                let product = lists::foundation_product(3).context("missing pool product")?;
                // The plan names the level of the water surface. Its walls and
                // the curves of the pool already stand one level below.
                let dug = work.water_level(level)?;
                work.deck(tile, dug, mask, Some(product))?;
                if floor.cutout {
                    work.cut_floor(tile, level, mask)?;
                    self.floors.put(level, tile, mask, None);
                }
            }
        }
        for curve in &plan.curves {
            let anchor = frame.point(curve.at);
            let angle = (u32::from(curve.rotation) + 2 * frame.quarter) % 8;
            let floor = frame
                .level
                .checked_add(curve.level)
                .context("blueprint pool level")?;
            work.curve(anchor, curve.size, floor, angle, curve.key, curve.convex)?;
        }
        for object in &plan.objects {
            let level = frame
                .level
                .checked_add(object.level)
                .context("blueprint object level")?;
            let [x, y, z] = object.position;
            let parent = object.parent.map(|(n, slot)| (base + n, slot));
            let point = if let Some((owner, _)) = parent {
                self.items
                    .get(owner)
                    .context("invalid blueprint parent")?
                    .point
            } else {
                let mut p = work.point(frame.point([x, z]), level)?;
                p[1] += y;
                p
            };
            self.items.push(Object {
                key: object.style.product,
                point,
                facing: frame.facing(object.facing),
                shifted: object.shifted,
                parent,
                xml: text(plan, object.style),
            });
        }
        ensure!(
            !plan.partitions.is_empty()
                || !plan.floors.is_empty()
                || !plan.objects.is_empty()
                || !plan.curves.is_empty(),
            "empty blueprint"
        );
        self.sources.push(id);
        Ok(())
    }

    fn spawn(&self, lot: u64, created: &mut Vec<u64>) -> Result<()> {
        for item in &self.items {
            let id = object_factory::create_pinned(item.key, &[]);
            ensure!(id != 0, "missing blueprint object");
            created.push(id);
            place_diagonal(id, item.shifted)?;
            if let Some(xml) = item.xml.as_ref().filter(|xml| !xml.is_empty()) {
                design::set_object_preset(id, Some(xml.clone()));
                design::reset_object_texture(id);
            }
            ensure!(
                saved_native_reader::add_object_to_managers(id, lot, item.point, item.facing) != 0,
                "blueprint placement refused"
            );
            if let Some((index, slot)) = item.parent {
                let parent = *created.get(index).context("missing blueprint parent")?;
                let status =
                    saved_native_reader::slot_links::attach_to_slot(id, parent, slot, 1, 0);
                ensure!(matches!(status, 0 | 1), "blueprint slot unavailable");
            }
        }
        Ok(())
    }
}

pub(super) fn realize(lot: u64) -> Result<bool> {
    let mut work = Workspace::open(lot)?;
    let mut room = Contents::default();
    for source in blueprint_candidates(lot).into_iter().filter(is_blueprint) {
        let xml_key = source
            .key
            .and_then(lists::blueprint_key)
            .context("blueprint product has no room XML")?;
        let xml = crate::resources::read_installed_resource(xml_key)?;
        room.stage(&mut work, source.id, &Plan::parse(&xml)?)?;
    }
    if room.sources.is_empty() {
        return Ok(false);
    }
    let current = work.package();
    let lowest = work.levels[0];
    let mut structure = work.finish()?;
    let built = match &structure {
        Some(change) => change.staged(&current)?,
        None => current,
    };
    let faces = std::mem::take(&mut room.faces);
    let faces = (!faces.is_empty())
        .then(|| design::swap::blueprint_paint(&built, lot, faces))
        .map(|paint| paint.context("blueprint material assignment refused"))
        .transpose()?;
    let point = READERS.lock().ok().and_then(|readers| {
        let pose = readers.active.as_ref()?.world.world_pose(room.sources[0])?;
        Some(pose.position)
    });
    let Some(paid) = funds::charge(point.unwrap_or_default(), |cost| {
        let objects: f32 = room.items.iter().map(|item| cost(item.key)).sum();
        let faces = faces
            .as_ref()
            .map_or(Ok(0.), |paint| paint.price(&built, cost))?;
        let structure = structure
            .as_ref()
            .map_or(Ok(0.), |change| change.price(RETURNED, cost))?;
        Ok(objects + faces + structure)
    }) else {
        return Ok(false);
    };
    if let Some(edit) = &structure {
        edit.publish(true)?;
    }
    let mut created = Vec::new();
    let mut materials = None;
    let result = (|| -> Result<()> {
        room.spawn(lot, &mut created)?;
        materials = faces.and_then(|paint| paint.install());
        for (level, brush, cells) in std::mem::take(&mut room.floors).batches() {
            let layer = u32::try_from(level - lowest)?;
            let change =
                design::swap::floor_paint(lot, layer, &cells, brush.keys, brush.xml, brush.quarter)
                    .and_then(|paint| paint.install())
                    .context("blueprint floor assignment refused")?;
            // Accumulate immediately so a failed later batch rolls back all
            // preceding finishes with the room geometry and objects.
            if let Some(current) = &mut materials {
                current.extend(change);
            } else {
                materials = Some(change);
            }
        }
        ensure!(
            super::lot() == Some(lot)
                && super::user_tools::running()
                && history::realized(
                    lot,
                    &room.sources,
                    &created,
                    &mut structure,
                    &mut materials,
                    paid
                ),
            "blueprint lot changed during construction"
        );
        Ok(())
    })();
    if let Err(error) = result {
        if let Some(change) = materials {
            if let Ok(mut readers) = READERS.lock() {
                if let Some(reader) = readers.active.as_mut() {
                    change.apply(reader, false);
                }
            }
        }
        for id in created.into_iter().rev() {
            object_factory::destroy(id);
        }
        if let Some(edit) = &structure {
            edit.publish(false)?;
        }
        return Err(error);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagonal_shift_only_changes_the_location_shift_bit() -> Result<()> {
        let plan = Plan::parse(
            br#"<Blueprint><Objects>
            <Door ResourceKey="1,2,3,0" X="2" Z="3" IsDiagonalShifted="1"/>
            <Window ResourceKey="1,2,4,0" X="1" Z="3"/>
        </Objects></Blueprint>"#,
        )?;
        let flags = diagonal_flags(0x8041, plan.objects[0].shifted);
        assert_eq!(flags, 0x8045);
        assert_eq!(diagonal_flags(flags, plan.objects[0].shifted), flags);
        assert_eq!(diagonal_flags(flags, plan.objects[1].shifted), 0x8041);
        Ok(())
    }

    /// The price of a plan in the catalog was summed up by hand, so it checks
    /// the rules: a wall costs its length, a side its covering, a floor or a
    /// pool a quarter of its price for each sector.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with the installed object catalog"]
    fn an_installed_room_plan_costs_the_sum_of_its_parts() -> Result<()> {
        use crate::{catalog_products, resources};
        extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
            std::ptr::null_mut()
        }
        // Another test in this process may have mounted the packages.
        resources::oh_xml_enable(Some(no_xml));
        let index = resources::catalog_index().context("installed packages")?;
        let cost = |key: Tgi| {
            let price = catalog_products::object_price(key);
            price.with_context(|| format!("no price for {key}"))
        };
        let wall = lists::tool_default(0).context("no wall")?;
        let pool = cost(lists::foundation_product(3).context("no pool")?)?;
        let (mut plans, mut pools) = (0, 0);
        let (mut unlike, mut worst) = (Vec::new(), 0_f32);
        let mut sums = [0_f64; 2];
        for product in index.iter_type(oh_formats::types::OBJD).map(|r| r.tgi()) {
            let Some(key) = lists::blueprint_key(product) else {
                continue;
            };
            let plan = Plan::parse(&resources::read_installed_resource(key)?)?;
            let dug = plan.floors.iter().any(|floor| floor.style.is_none());
            // Every pool comes with walls under its water. So the lot has to get
            // that level before the first wall.
            for pool in plan.floors.iter().filter(|floor| floor.style.is_none()) {
                let mut parts = plan.partitions.iter();
                let below = parts.any(|part| part.level < pool.level);
                ensure!(below, "{product} has no walls under the water");
            }
            let mut sum = 0.;
            for part in plan.partitions.iter().filter(|part| !part.post) {
                let [dx, dz] = [0, 1].map(|i| (part.end[i] - part.start[i]).abs());
                let length = dx.max(dz);
                let style = part.style.map(|style| style.product);
                // The walls without a name below the water are sides of the
                // pool, which has them for nothing.
                if style.is_some() || !dug || part.level >= 0 {
                    sum += length * cost(style.unwrap_or(wall))?;
                }
                for side in part.sides.iter().flatten() {
                    if side.product != EMPTY {
                        sum += length * cost(side.product)?;
                    }
                }
            }
            for floor in &plan.floors {
                let price = floor.style.map_or(Ok(pool), |style| cost(style.product))?;
                sum += price * 0.25 * floor.rotated(0).0.count_ones() as f32;
            }
            for object in &plan.objects {
                sum += cost(object.style.product)?;
            }
            let shown = cost(product)?;
            if dug {
                eprintln!("POOL {product} asks {shown}, its parts {sum}");
                pools += 1;
                worst = worst.max((shown - sum).abs() / shown);
            } else if shown != sum {
                eprintln!("ODD {product} asks {shown}, its parts {sum}");
                unlike.push(product.instance);
            }
            sums[0] += f64::from(shown);
            sums[1] += f64::from(sum);
            plans += 1;
        }
        eprintln!("PLANS {plans} with a pool {pools}, {sums:?}, worst pool {worst}");
        assert_eq!((plans, pools), (138, 40));
        // Nothing is known about these two, 12 above and 20 below their parts.
        assert_eq!(unlike, [0x98_B1B2, 0x98_B4F6]);
        assert!(worst < 0.05, "{worst}");
        Ok(())
    }

    #[test]
    fn rotated_pattern_and_sector_share_the_room_turn() -> Result<()> {
        let plan = Plan::parse(
            br#"<Blueprint><Floors>
            <Floor PresetProductKey="1,2,3,0" X="0" Z="0" Quadrant="8" Rotation="3"/>
            <Floor PresetProductKey="1,2,3,0" X="1" Z="0" Quadrant="15"/>
        </Floors></Blueprint>"#,
        )?;
        let turns = [0, 1, 2, 3].map(|q| plan.floors[0].rotated(q));
        assert_eq!(turns, [(8, 3), (1, 0), (2, 1), (4, 2)]);
        assert_eq!(plan.floors[1].rotated(3), (15, 3));
        Ok(())
    }

    #[test]
    fn overlapping_brushes_and_cutouts_only_replace_touched_sectors() {
        let brush = |quarter| {
            Some(Brush {
                quarter,
                keys: [EMPTY; 3],
                xml: None,
            })
        };
        let mut floors = Floors::default();
        let tile = [2, 3];
        floors.put(0, tile, 15, brush(3));
        floors.put(1, tile, 15, brush(3));
        floors.put(0, tile, 2, brush(1));
        floors.put(0, tile, 4, None);
        let batches = floors
            .batches()
            .map(|(layer, brush, cells)| ((layer, brush.quarter), cells[&tile]))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            batches,
            BTreeMap::from([((0, 3), 9), ((0, 1), 2), ((1, 3), 15)])
        );
    }
}
