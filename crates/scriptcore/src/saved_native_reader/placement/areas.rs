//! Placement of a subject that carries its own placement areas.
//!
//! The original tests every enabled area of the subject in list order and
//! then the whole object. A position is accepted only when every check
//! passes, so one established failure anywhere decides the answer. A check
//! that is not established here becomes an exact refusal, which wins only
//! when no other check fails. See `docs/scriptcore/WorldPlacement.md`,
//! section «Собственные области объекта».

use super::{refuse, subject::inside, trace, PlacementTest, Refusal, Unsupported};
use crate::{
    route_search::{
        planner::world_grid::{bounds, overlap},
        world::SavedSearchWorld,
        world_candidate::OtherAreas,
        world_lot::{AreaSector, LotPoint, LotView},
    },
    saved_native_reader::Reader,
};

/// Surface masks with established sector rules.
const GROUND: u32 = 0x3;
const AIR: u32 = 0x40;
/// Area surface attributes: inside a room, outside rooms.
const INSIDE: u32 = 1;
const OUTSIDE: u32 = 2;

/// One enabled placement area in the subject's own frame.
pub(super) struct OwnArea {
    pub(super) name: u32,
    pub(super) points: Vec<[f32; 2]>,
    pub(super) offset: i32,
    pub(super) intersection: u32,
    pub(super) surface: u32,
    pub(super) attributes: u32,
}

/// Inputs of the own-area test that do not depend on the position.
pub(super) struct OwnAreas {
    pub(super) owner: u64,
    pub(super) areas: Vec<OwnArea>,
    /// Whether the Model component has a box; `None` when it is unreadable.
    pub(super) model: Option<bool>,
    /// Catalog room flag that exempts the subject from the height check.
    pub(super) clearance_exempt: bool,
    /// The subject's Script component allows a managed overlap exception.
    pub(super) scripted: bool,
    /// The editor build restriction is active in an editor mode.
    pub(super) restricted_editor: bool,
    /// The subject carries children in slots.
    pub(super) slotted: bool,
}

/// Collects the outcome of every check in the original order.
#[derive(Default)]
struct Verdict {
    /// The first failure and whether no refusal precedes it.
    fail: Option<(Option<(u64, u64)>, bool)>,
    unknown: Option<(&'static str, String)>,
}

impl Verdict {
    /// `code` is the diagnostic pair, when both its type and data are known.
    fn fail(
        &mut self,
        code: Option<(u64, u64)>,
        stage: &'static str,
        detail: impl FnOnce() -> String,
    ) {
        if self.fail.is_none() {
            trace(stage, detail);
            self.fail = Some((code, self.unknown.is_none()));
        }
    }

    fn unknown(&mut self, stage: &'static str, detail: impl FnOnce() -> String) {
        if self.unknown.is_none() {
            self.unknown = Some((stage, detail()));
        }
    }

    fn finish(self, owner: u64) -> Result<Option<Refusal>, Unsupported> {
        match (self.fail, self.unknown) {
            (Some((code, first)), _) => Ok(Some(Refusal::Area {
                code: code.filter(|_| first),
                owner,
            })),
            (None, Some((stage, detail))) => refuse(stage, || detail),
            (None, None) => Ok(None),
        }
    }
}

/// Sector rule of one surface mask. `None` is an unestablished case.
pub(super) fn surface_passes(
    mask: u32,
    level: i32,
    special: bool,
    sector: &AreaSector,
) -> Option<bool> {
    let pool = matches!(sector.kind, Some(3 | 6));
    let floor = sector.finish != 0 && !pool && !sector.pool_below;
    match mask {
        // Sea water on a special lot is also read one level up.
        _ if special && (0..=1).contains(&level) => None,
        GROUND => {
            let terrain = level == 0
                && sector.finish == 0
                && !sector.pond
                && !sector.sea
                && !sector.pool_below
                && !sector.outside_ring;
            Some(terrain || floor)
        }
        AIR if level >= 1 => Some(!floor && !sector.pool_here),
        _ => None,
    }
}

/// Room rule of the area attributes for the room of definition 0. A room
/// sector can still admit an outside area, but only for catalogs that the
/// subject gate excludes.
pub(super) fn room_passes(attributes: u32, room: i16) -> bool {
    attributes & (INSIDE | OUTSIDE) == INSIDE | OUTSIDE
        || (room != 0 && attributes & INSIDE != 0)
        || (room == 0 && attributes & OUTSIDE != 0)
}

/// Tile triangles of the lot that the outline touches, within the lot.
fn sectors(lot: &LotView, level: i32, shape: &[[f32; 2]]) -> Option<Vec<([i32; 2], usize)>> {
    let limits = bounds(shape)?;
    let [left, top, right, bottom] = limits;
    let [w, d] = lot.dimensions().map(|v| v as i32);
    let mut out = Vec::new();
    if lot.layer(level).is_none() {
        return Some(out);
    }
    for i in (left.floor() as i32).max(0)..(right.ceil() as i32).min(w) {
        for j in (top.floor() as i32).max(0)..(bottom.ceil() as i32).min(d) {
            let [x, z] = [i as f32, j as f32];
            let corners = [[x, z], [x + 1., z], [x + 1., z + 1.], [x, z + 1.]];
            for side in 0..4 {
                let triangle = [corners[(side + 1) & 3], corners[side], [x + 0.5, z + 0.5]];
                if overlap(&triangle, bounds(&triangle)?, shape, limits) {
                    out.push(([i, j], side));
                }
            }
        }
    }
    Some(out)
}

impl OwnAreas {
    pub(super) fn refusal(
        &self,
        reader: Option<&Reader>,
        world: &SavedSearchWorld<'_>,
        lot: &LotView,
        test: PlacementTest<'_>,
        level: i32,
        ignore: impl Fn(u64) -> bool + Copy,
    ) -> Result<Option<Refusal>, Unsupported> {
        let mut verdict = Verdict::default();
        let owner = self.owner;
        let [lowest, highest] = lot.level_range();
        let sea = world.sea_height();
        for area in &self.areas {
            let name = area.name;
            let at = level.wrapping_add(area.offset);
            if at < lowest || at > highest {
                // An air area above the top storey has nothing to collide with.
                if !(area.offset > 0 && area.surface & AIR != 0 && at > highest) {
                    verdict.fail(Some((2, 0)), "area_level", || {
                        format!("object={owner:016X} area={name:08X} level={at}")
                    });
                }
                continue;
            }
            let shape =
                world.hypothetical_outline(owner, &area.points, test.local, test.angle, 0)?;
            let detail = |what: &str| {
                format!(
                    "object={owner:016X} lot={:016X} area={name:08X} level={at} local={:?} angle={} {what}",
                    test.lot, test.local, test.angle
                )
            };
            // AllowOffLot skips the bounds test for catalogs without the
            // counter rule (object flag 20, build bits 1, 3, 8 and 30).
            if !test.off_lot && !inside(lot, &shape)? {
                verdict.fail(Some((2, 0)), "area_outside", || detail(""));
                continue;
            }
            let Some(sectors) = sectors(lot, at, &shape) else {
                return Err(Unsupported);
            };
            self.surface(
                &mut verdict,
                world,
                lot,
                test,
                area,
                at,
                sea,
                &sectors,
                &detail,
            )?;
            self.contents(
                &mut verdict,
                reader,
                world,
                lot,
                test,
                area,
                at,
                &shape,
                &sectors,
                ignore,
                &detail,
            )?;
        }
        if self.restricted_editor {
            verdict.unknown("whole_build_restriction", || {
                format!("object={owner:016X} lot={:016X}", test.lot)
            });
        }
        if self.slotted {
            verdict.unknown("whole_slots", || format!("object={owner:016X}"));
        }
        verdict.finish(owner)
    }

    /// Sector checks: surface masks, rooms, foundations and platforms.
    #[allow(clippy::too_many_arguments)]
    fn surface(
        &self,
        verdict: &mut Verdict,
        world: &SavedSearchWorld<'_>,
        lot: &LotView,
        test: PlacementTest<'_>,
        area: &OwnArea,
        at: i32,
        sea: f32,
        sectors: &[([i32; 2], usize)],
        detail: &dyn Fn(&str) -> String,
    ) -> Result<(), Unsupported> {
        let mut facts = Vec::with_capacity(sectors.len());
        for &(tile, side) in sectors {
            facts.push(lot.area_sector(tile, at, side, sea)?);
        }
        for (&(tile, side), sector) in sectors.iter().zip(&facts) {
            match surface_passes(area.surface, at, lot.special, sector) {
                Some(true) => {}
                Some(false) => {
                    let code = None;
                    verdict.fail(code, "area_surface", || {
                        detail(&format!("tile={tile:?} sector={side} {sector:?}"))
                    });
                    break;
                }
                None => {
                    verdict.unknown("area_surface", || {
                        detail(&format!(
                            "tile={tile:?} sector={side} mask={:#x}",
                            area.surface
                        ))
                    });
                    break;
                }
            }
        }
        for &(tile, side) in sectors {
            let room = world.sector_room(test.lot, tile, at, side, 0)?;
            if !room_passes(area.attributes, room) {
                verdict.fail(None, "area_room", || {
                    detail(&format!("tile={tile:?} sector={side} room={room}"))
                });
                break;
            }
        }
        if at >= 0 {
            if let Some((&(tile, side), _)) = sectors
                .iter()
                .zip(&facts)
                .find(|(_, sector)| sector.sector_kind == Some(2))
            {
                verdict.fail(None, "area_foundation", || {
                    detail(&format!("tile={tile:?} sector={side}"))
                });
            }
        }
        // Platform sectors must match the platform under the centre.
        let [x, z] = test.local;
        let centre = lot.fountain(LotPoint { x, y: 0., z }, at.wrapping_sub(area.offset))?;
        if centre || facts.iter().any(|sector| sector.sector_kind == Some(5)) {
            verdict.unknown("area_platform", || detail(&format!("centre={centre}")));
        }
        Ok(())
    }

    /// Walls, objects, height, stairs, routing and the pool table.
    #[allow(clippy::too_many_arguments)]
    fn contents(
        &self,
        verdict: &mut Verdict,
        reader: Option<&Reader>,
        world: &SavedSearchWorld<'_>,
        lot: &LotView,
        test: PlacementTest<'_>,
        area: &OwnArea,
        at: i32,
        shape: &[[f32; 2]],
        sectors: &[([i32; 2], usize)],
        ignore: impl Fn(u64) -> bool + Copy,
        detail: &dyn Fn(&str) -> String,
    ) -> Result<(), Unsupported> {
        let hit = area.intersection;
        let others = if test.temporary {
            OtherAreas::Temporary
        } else {
            OtherAreas::Placement
        };
        match world.area_wall_hits(test.lot, shape, at) {
            Ok(0) => {}
            Ok(n) => verdict.unknown("area_wall", || detail(&format!("segments={n}"))),
            Err(Unsupported) => verdict.unknown("area_wall", || detail("graph")),
        }
        if hit & 4 == 0 {
            match self.model {
                Some(false) => {}
                None => verdict.unknown("area_object", || detail("model bounds")),
                Some(true) if reader.is_none() => {
                    verdict.unknown("area_object", || detail("no reader"));
                }
                Some(true) => {
                    let reader = reader.ok_or(Unsupported)?;
                    match world.area_placement_hits(test.lot, shape, at, others, ignore) {
                        Ok(hits) => {
                            // The candidate order of the original is not known, so
                            // name the object only when it is the only one.
                            let single = hits.len() == 1;
                            for id in hits {
                                if self.scripted
                                    && crate::saved_native_reader::footprints::scripted(reader, id)
                                {
                                    // HandToolAllowIntersection decides in managed code.
                                    verdict.unknown("area_object", || {
                                        detail(&format!("other={id:016X} script"))
                                    });
                                } else {
                                    let code = single.then_some((0x11, id));
                                    verdict.fail(code, "area_object", || {
                                        detail(&format!("other={id:016X}"))
                                    });
                                }
                            }
                        }
                        Err(Unsupported) => verdict.unknown("area_object", || detail("placements")),
                    }
                    let mut sims = Vec::new();
                    let limits = bounds(shape).ok_or(Unsupported)?;
                    match crate::saved_native_reader::footprints::tile_sims(
                        reader, lot, at, limits, &mut sims,
                    ) {
                        Ok(()) => {
                            if let Some(&id) = sims.iter().find(|&&id| !ignore(id)) {
                                verdict.unknown("area_sim", || detail(&format!("sim={id:016X}")));
                            }
                        }
                        Err(Unsupported) => verdict.unknown("area_sim", || detail("bodies")),
                    }
                    verdict.unknown("area_world_objects", || detail("world index"));
                }
            }
        }
        if !(hit & 0x10 != 0 || self.clearance_exempt || self.model == Some(false)) {
            verdict.unknown("area_clearance", || detail("roof and storey height"));
        }
        if hit & 0x40 == 0 {
            match self.model {
                Some(false) => {
                    verdict.fail(Some((0xe8, 0)), "area_stairs", || detail("no model bounds"))
                }
                _ => verdict.unknown("area_stairs", || detail("stair flights")),
            }
        }
        if test.routable {
            match world.placement_shape_clear(test.lot, at, self.owner, shape) {
                Ok(true) => {}
                Ok(false) => verdict.fail(Some((0xe8, 0)), "area_route", || detail("")),
                Err(Unsupported) => verdict.unknown("area_route", || detail("selector 18")),
            }
        }
        if area.surface & 0x24 == 0 {
            for &(tile, _) in sectors {
                let below = at.wrapping_sub(1);
                if matches!(lot.foundation_kind(tile, below)?, Some(3 | 6)) {
                    verdict.unknown("area_pool_table", || detail(&format!("tile={tile:?}")));
                    break;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sector() -> AreaSector {
        AreaSector::default()
    }

    #[test]
    fn ground_areas_accept_bare_dry_terrain_or_a_painted_floor() {
        let dry = sector();
        assert_eq!(surface_passes(GROUND, 0, false, &dry), Some(true));
        for wet in [
            AreaSector { pond: true, ..dry },
            AreaSector { sea: true, ..dry },
            AreaSector {
                pool_below: true,
                ..dry
            },
            AreaSector {
                outside_ring: true,
                ..dry
            },
        ] {
            assert_eq!(surface_passes(GROUND, 0, false, &wet), Some(false));
        }
        let painted = AreaSector {
            finish: 3,
            sea: true,
            ..dry
        };
        assert_eq!(surface_passes(GROUND, 0, false, &painted), Some(true));
        let pool = AreaSector {
            kind: Some(3),
            ..painted
        };
        assert_eq!(surface_passes(GROUND, 0, false, &pool), Some(false));
        assert_eq!(surface_passes(GROUND, 1, false, &dry), Some(false));
        assert_eq!(surface_passes(GROUND, 0, true, &dry), None);
    }

    #[test]
    fn air_areas_need_open_space_on_an_upper_storey() {
        let open = sector();
        assert_eq!(surface_passes(AIR, 1, false, &open), Some(true));
        let floor = AreaSector { finish: 1, ..open };
        assert_eq!(surface_passes(AIR, 2, false, &floor), Some(false));
        let pool = AreaSector {
            kind: Some(6),
            pool_here: true,
            ..open
        };
        assert_eq!(surface_passes(AIR, 1, false, &pool), Some(false));
        assert_eq!(surface_passes(AIR, 0, false, &open), None);
        assert_eq!(surface_passes(AIR, 1, true, &open), None);
        assert_eq!(surface_passes(0x8, 1, false, &open), None);
    }

    #[test]
    fn outside_areas_reject_room_sectors() {
        assert!(room_passes(OUTSIDE, 0));
        assert!(!room_passes(OUTSIDE, 4));
        assert!(room_passes(INSIDE, 4));
        assert!(!room_passes(INSIDE, 0));
        assert!(room_passes(INSIDE | OUTSIDE, 0));
        assert!(!room_passes(0, 0));
    }

    /// Sector, room and wall stages of the UFO abduction jig at the mailbox
    /// of the P01 home lot, for the 16 poses of the live run. Objects,
    /// heights and stairs need the mounted reader and are not probed here.
    #[test]
    #[ignore = "requires OPENHOOD_SAVED_LOT_NHD pointing to the Aurora Skies P01 save"]
    fn saved_jig_poses_at_the_home_mailbox() {
        use oh_dbpf::Package;
        use oh_formats::{lot, types};
        use oh_world::native_objects::NativeObjects;

        const HOME: u64 = 0xAE66_0050_4969_0AF0;
        let package = Package::open(std::env::var_os("OPENHOOD_SAVED_LOT_NHD").unwrap()).unwrap();
        let entry = package
            .entries()
            .iter()
            .find(|e| e.tgi.type_id == types::LDES && e.tgi.instance == HOME)
            .unwrap();
        let heading = lot::parse_description(&package.read(entry).unwrap())
            .unwrap()
            .heading;
        let objects = NativeObjects::from_saved([]).unwrap();
        let world = SavedSearchWorld::new(&objects, &package, [HOME], None, &|_, _| None).unwrap();
        let lot = world.lot(HOME).unwrap();
        let centre = lot.local([979.9283, 10.973_114, 1677.6536]);
        let level = lot.nearest_level(centre, false).unwrap();
        println!(
            "lot range={:?} local={centre:?} level={level} heading={heading}",
            lot.level_range()
        );
        let square = [[-3., -3.], [3., -3.], [3., 3.], [-3., 3.]];
        let areas = [
            (0x0583_6EF7u32, 1, AIR),
            (0x4908_3CC4, 2, AIR),
            (0xF048_CDA7, 0, GROUND),
        ];
        for step in 0..16 {
            let angle =
                std::f32::consts::FRAC_PI_2 + step as f32 * std::f32::consts::FRAC_PI_8 - heading;
            let (s, c) = f64::from(angle).sin_cos();
            let (s, c) = (s as f32, c as f32);
            let shape: Vec<[f32; 2]> = square
                .iter()
                .map(|&[x, z]| [x * c + z * s + centre.x, z * c - x * s + centre.z])
                .collect();
            let mut row = format!("step={step:2} inside={}", inside(lot, &shape).unwrap());
            for (name, offset, mask) in areas {
                let at = level + offset;
                if at > lot.level_range()[1] {
                    row += &format!(" {name:08X}:above");
                    continue;
                }
                let sectors = sectors(lot, at, &shape).unwrap();
                let (mut fails, mut unknown, mut rooms) = (0, 0, true);
                for &(tile, side) in &sectors {
                    let facts = lot.area_sector(tile, at, side, world.sea_height()).unwrap();
                    match surface_passes(mask, at, lot.special, &facts) {
                        Some(true) => {}
                        Some(false) => fails += 1,
                        None => unknown += 1,
                    }
                    rooms &=
                        room_passes(OUTSIDE, world.sector_room(HOME, tile, at, side, 0).unwrap());
                }
                let walls = world.area_wall_hits(HOME, &shape, at);
                row += &format!(
                     " {name:08X}:sectors={} surface_fail={fails} surface_unknown={unknown} rooms={rooms} walls={walls:?}",
                    sectors.len()
                );
            }
            println!("{row}");
        }
    }
}
