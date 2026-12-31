//! Lot placement shared by searches and single-position queries.

use super::{
    answered,
    areas::{
        floor_cut, idle_in_slot, sectors, side_box, surface_passes, Holder, OwnArea, OwnAreas,
        FLOOR_CUT, FREE_SIDES, GROUND,
    },
    options::{IGNORE_DISCOURAGED, IN_FRONT_OF_DOORS, IN_SEA, PLATFORM_WALLS, TEMPORARY, TUNNELS},
    product::Product,
    refuse, trace, trace_rejected,
    wall_fit::WallObject,
    Unsupported, ALLOW_OFF_LOT, ROUTABLE,
};
use crate::{
    footprints,
    route_search::{
        planner::world_grid::{bounds, overlap},
        world::SavedSearchWorld,
        world_candidate::{Crossing, OtherAreas, Skip},
        world_lot::{LotPoint, LotView},
    },
    saved_native_reader::{
        component_queries::on_roof,
        footprints::{scripted, ObjectFootprint},
        lot_state::modes,
        map_tag::{self, Bounds},
        rooms::changes::Placement,
        wall_placement, Reader,
    },
    special_lot_placement::CatalogPlacement,
};
use oh_formats::{lot, objd, types};
use oh_world::native_objects::{
    rotate_vector, slot_rotation, DynamicFootprintKind, NativeObjectState, NativeTransform,
};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

#[derive(Clone, Copy)]
pub(in crate::saved_native_reader) struct PlacementTest<'a> {
    pub(in crate::saved_native_reader) lot: u64,
    pub(in crate::saved_native_reader) local: [f32; 2],
    pub(in crate::saved_native_reader) angle: f32,
    /// Bits of TestObjectPlacementBooleans; see `placement::options`.
    pub(in crate::saved_native_reader) options: u32,
    /// Height of the tested position above the floor of its level. The lot
    /// search always tests at the floor.
    pub(in crate::saved_native_reader) height: f32,
    pub(in crate::saved_native_reader) ignored: &'a [u64],
}

impl PlacementTest<'_> {
    pub(super) fn has(&self, option: u32) -> bool {
        self.options & option != 0
    }

    /// AllowOffLot: an outline may cross the lot rectangle.
    pub(super) fn off_lot(&self) -> bool {
        self.has(ALLOW_OFF_LOT)
    }

    /// The areas of other objects that the outline meets.
    pub(super) fn others(&self) -> OtherAreas {
        if self.has(TEMPORARY) {
            OtherAreas::Temporary
        } else {
            OtherAreas::Placement
        }
    }

    pub(super) fn skip(&self) -> Skip {
        Skip {
            doors: self.has(IN_FRONT_OF_DOORS),
            discouraged: self.has(IGNORE_DISCOURAGED),
            but_rugs: false,
            subject: None,
        }
    }

    /// Whether routing shapes leave the outline free. Only Routable asks.
    pub(super) fn route_clear(
        &self,
        world: &SavedSearchWorld<'_>,
        level: i32,
        owner: u64,
        shape: &[[f32; 2]],
    ) -> Result<bool, Unsupported> {
        Ok(!self.has(ROUTABLE)
            || world.placement_shape_clear(self.lot, level, owner, shape, self.has(TUNNELS))?)
    }

    /// Whether every touched sector lies on the same side of a platform edge
    /// as the centre. The platform (foundation kind 5) is read on the
    /// subject's level.
    pub(super) fn on_one_platform(
        &self,
        lot: &LotView,
        level: i32,
        sectors: &[([i32; 2], usize)],
    ) -> Result<bool, Unsupported> {
        if self.has(PLATFORM_WALLS) {
            return Ok(true);
        }
        let centre = lot.deck.fountain(self.local, level)?;
        for &(tile, side) in sectors {
            let kind = lot.deck.sector_material(tile, level, 1 << side, false)?;
            if (kind == Some(5)) != centre {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(in crate::saved_native_reader) fn outline(&self) -> [[f32; 2]; 8] {
        let [x, z] = self.local;
        let (s, c) = f64::from(self.angle).sin_cos();
        let (s, c) = (s as f32, c as f32);
        let mut t = 0f32;
        std::array::from_fn(|_| {
            let (v, u) = f64::from(t).sin_cos();
            t += std::f32::consts::FRAC_PI_4;
            let (u, v) = ((u * 0.25) as f32, (v * 0.25) as f32);
            [u * c + v * s + x, v * c - u * s + z]
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::saved_native_reader) enum Refusal {
    InvalidInput,
    Outside,
    MissingLevel,
    MissingFloor(u64),
    Overlap(u64),
    NoRoute,
    Slope,
    Follower(u64),
    Pond,
    Material,
    /// An own placement area fails. The diagnostic pair is known only when
    /// no unanswered check precedes the failure.
    Area {
        code: Option<(u64, u64)>,
        owner: u64,
    },
}

impl Refusal {
    /// The name of the rule in the trace, or `None` for an area failure:
    /// many rules end in it, and each names itself.
    pub(super) fn rule(&self) -> Option<&'static str> {
        Some(match self {
            Self::InvalidInput => "subject_input",
            Self::Outside => "subject_outside",
            Self::MissingLevel => "subject_no_level",
            Self::MissingFloor(_) => "subject_no_floor",
            Self::Overlap(_) => "subject_occupied",
            Self::NoRoute => "subject_no_route",
            Self::Slope => "subject_slope",
            Self::Follower(_) => "subject_follower",
            Self::Pond => "subject_pond",
            Self::Material => "subject_material",
            Self::Area { .. } => return None,
        })
    }
}

/// Keep the catalog and attachment checks out of the per-facing loop.
pub(in crate::saved_native_reader) struct PlacementSubject {
    owner: u64,
    /// Everything attached to the subject, at any depth.
    contents: Vec<u64>,
    pub(super) level: i32,
    pub(super) sim_outline: bool,
    /// The catalog keeps the subject off platforms.
    off_platforms: bool,
    /// The catalog has cutouts for a wall. Walls between such an object and
    /// what it holds do not count.
    pub(super) wall_cutouts: bool,
    own: Option<OwnAreas>,
    /// The attached objects with a test of their own, each with its pose in
    /// the subject's frame.
    held: Vec<(u64, NativeTransform)>,
    /// Their subjects by object and level.
    held_subjects: RefCell<HashMap<(u64, i32), Rc<PlacementSubject>>>,
}

impl PlacementSubject {
    pub(in crate::saved_native_reader) fn new(
        reader: &Reader,
        owner: u64,
        level: i32,
    ) -> Result<Self, Unsupported> {
        let mut subject = Self::without_held(reader, owner, level)?;
        subject.held = tested_children(reader, owner)?;
        Ok(subject)
    }

    /// The subject whose slots ask for no test.
    fn without_held(reader: &Reader, owner: u64, level: i32) -> Result<Self, Unsupported> {
        let subject = reader
            .world
            .handle_for_guid(owner)
            .and_then(|h| reader.world.get(h))
            .ok_or(Unsupported)?;
        let mut areas = placement_areas(reader, subject)?;
        let side_box = side_box(&areas);
        areas.extend(contour_area(reader, owner)?);
        // An object without areas and without words of its own meets the lot
        // rules alone. Any other one takes the checks of the whole object.
        let ordinary = areas.is_empty() && (subject.spatial.sim || !has_own_rules(subject, level));
        if ordinary {
            ordinary_subject(subject, level)?;
            car_build_restriction(reader, subject)?;
        }
        let mut off_platforms = false;
        // A Sim without areas of its own is refused with any cutout.
        let mut wall_cutouts = false;
        let own = if ordinary {
            if !subject.spatial.sim {
                let (catalog, _) = own_catalog(subject)?;
                off_platforms = catalog.object_flags & NO_PLATFORM != 0;
                wall_cutouts = !catalog.wall_cutouts.is_empty();
            }
            None
        } else {
            own_area_subject(subject, level, &areas)?;
            let (catalog, _) = own_catalog(subject)?;
            let product = Product::of(&catalog);
            let tree = subject.spatial.tree;
            let corners = if tree {
                plant_box(reader, subject)
            } else {
                joined_corners(reader, subject)?
            };
            let corners = corners.map(|corners| off_the_wall(corners, &product));
            let on_walls = (product.hangs() || product.cuts) && !product.either();
            let wall = if on_walls {
                let own = areas.iter().filter(|area| area.offset == 0);
                let points: Vec<_> = own.flat_map(|area| area.points.iter().copied()).collect();
                let wall = WallObject::within(reader, bounds(&points), owner);
                answered("subject_wall", wall, || format!("object={owner:016X}"))?
            } else {
                None
            };
            off_platforms = catalog.object_flags & NO_PLATFORM != 0;
            wall_cutouts = !catalog.wall_cutouts.is_empty();
            Some(OwnAreas {
                owner,
                model: if tree {
                    corners.map(|_| true)
                } else {
                    model_box(reader, subject)
                },
                corners,
                clearance_exempt: catalog.room_categories & 0x800 != 0,
                flat_exempt: catalog.object_flags & (0x2_0000 | WATER_OBJECT) != 0,
                uneven: false,
                product,
                wall,
                hung: wall_placement::hangs(&catalog, subject.location),
                held_only: subject.transform.map_or(true, |at| at.parent.is_none())
                    && in_slots_only(subject, &catalog)?,
                covers_floor: catalog.routing().covers_floor(),
                plant: tree,
                stood: Placement::read(reader, owner).map(Placement::octant),
                overlap_code: (catalog.placement_masks & OWN_CODES == 0).then_some(0x11),
                water: catalog.object_flags & WATER_OBJECT != 0,
                on_roof: on_roof(subject.location),
                off_platforms,
                floor_cut: own_floor_cut(subject, &catalog)?,
                cuts: Default::default(),
                free_sides: catalog.wall_placement & FREE_SIDES,
                side_box,
                scripted: scripted(reader, owner),
                restricted_editor: modes::is_restricted()
                    && reader.play_mode.editor()
                    && !any_zone(subject, &catalog),
                roofs: Default::default(),
                stairs: Default::default(),
                exterior: Default::default(),
                areas,
            })
        };
        Ok(Self {
            owner,
            contents: contents(reader, owner),
            level,
            sim_outline: subject.spatial.sim && own.is_none(),
            off_platforms,
            wall_cutouts,
            own,
            held: Vec::new(),
            held_subjects: RefCell::default(),
        })
    }

    /// The subject of the search for a lot's mailbox or trash can. That
    /// search tests the lot rules alone, on level 0. The building restriction
    /// of an editor and the objects in the subject's slots, which belong to
    /// the callers of the other searches, are not tested.
    pub(in crate::saved_native_reader) fn for_special_lot(
        reader: &Reader,
        owner: u64,
    ) -> Result<Self, Unsupported> {
        let mut subject = Self::without_held(reader, owner, 0)?;
        if let Some(own) = &mut subject.own {
            own.restricted_editor = false;
        }
        Ok(subject)
    }

    /// The later stages of that search take an uneven floor.
    pub(in crate::saved_native_reader) fn allow_uneven(&mut self, uneven: bool) {
        if let Some(own) = &mut self.own {
            own.uneven = uneven;
        }
    }

    /// How far over the floor of its level the object stands at a place that
    /// a search found.
    pub(super) fn lift(
        &self,
        world: &SavedSearchWorld<'_>,
        lot: &LotView,
        test: &PlacementTest<'_>,
    ) -> Result<f32, Unsupported> {
        const PLATFORM: f32 = 0.1875;
        if let Some(own) = &self.own {
            return own.lift(world, lot, test, self.level);
        }
        let platform = lot.deck.fountain(test.local, self.level)?;
        Ok(if platform { PLATFORM } else { 0. })
    }

    pub(in crate::saved_native_reader) fn can_place(
        &self,
        world: &SavedSearchWorld<'_>,
        test: PlacementTest<'_>,
    ) -> Result<bool, Unsupported> {
        Ok(self.refusal(world, test)?.is_none())
    }

    /// A Sim octagon can cross the lot rectangle while its centre stays
    /// inside. A model without placement areas has no outline to test.
    /// Earlier centre and level refusals take precedence.
    pub(in crate::saved_native_reader) fn leaves_lot(
        &self,
        world: &SavedSearchWorld<'_>,
        test: PlacementTest<'_>,
    ) -> Result<bool, Unsupported> {
        let about = || self.about(&test);
        let lot = answered("subject_lot", world.lot(test.lot).ok_or(Unsupported), about)?;
        let [x, z] = test.local;
        if !self.sim_outline
            || !lot.contains(LotPoint { x, y: 0., z })
            || lot.layer(self.level).is_none()
        {
            return Ok(false);
        }
        Ok(!answered(
            "subject_outline",
            inside(lot, &test.outline()),
            about,
        )?)
    }

    fn about(&self, test: &PlacementTest<'_>) -> String {
        format!(
            "object={:016X} lot={:016X} level={} local={:?} angle={}",
            self.owner, test.lot, self.level, test.local, test.angle
        )
    }

    /// The subject itself, then what its slots hold.
    pub(in crate::saved_native_reader) fn refusal(
        &self,
        world: &SavedSearchWorld<'_>,
        test: PlacementTest<'_>,
    ) -> Result<Option<Refusal>, Unsupported> {
        self.refusal_from(world, test, None)
    }

    fn refusal_from(
        &self,
        world: &SavedSearchWorld<'_>,
        test: PlacementTest<'_>,
        holder: Option<Holder>,
    ) -> Result<Option<Refusal>, Unsupported> {
        match self.refusal_alone(world, test, holder)? {
            None => self.held_refusal(world, test),
            Some(refusal) => {
                // An area failure was named where its rule is known.
                if let Some(rule) = refusal.rule() {
                    trace_rejected(rule, || format!("{} {refusal:?}", self.about(&test)));
                }
                Ok(Some(refusal))
            }
        }
    }

    /// Tests each attached object that asks for it where it lands with the
    /// subject, in the order of the slots: the lot and the objects to leave
    /// out are the subject's, and no option of the call reaches it.
    fn held_refusal(
        &self,
        world: &SavedSearchWorld<'_>,
        test: PlacementTest<'_>,
    ) -> Result<Option<Refusal>, Unsupported> {
        if self.held.is_empty() {
            return Ok(None);
        }
        let about = || self.about(&test);
        let lot = answered("subject_lot", world.lot(test.lot).ok_or(Unsupported), about)?;
        let [x, z] = test.local;
        let floor = lot.floor(LotPoint { x, y: 0., z }, self.level);
        let floor = answered("held_floor", floor, about)? as f32;
        let (sin, cos) = test.angle.sin_cos();
        let subject = NativeTransform {
            position: [x, floor + test.height, z],
            rotation: slot_rotation([cos, 0., -sin], [0., 1., 0.], [sin, 0., cos]),
            parent: None,
        };
        let mut ignored = test.ignored.to_vec();
        ignored.push(self.owner);
        ignored.extend(&self.contents);
        let holder = (!self.wall_cutouts).then_some(Holder {
            local: test.local,
            level: self.level,
        });
        for &(guid, pose) in &self.held {
            let pose = subject.compose_child(pose);
            let [x, y, z] = pose.position;
            let point = LotPoint { x, y, z };
            if !lot.contains(point) {
                trace_rejected("held_outside", || {
                    format!("{} held={guid:016X}", self.about(&test))
                });
                return Ok(Some(Refusal::Outside));
            }
            let level = answered("held_level", lot.floor_level(point), about)?;
            let held = self.held_subject(world, guid, level)?;
            let test = PlacementTest {
                lot: test.lot,
                local: [x, z],
                angle: held_angle(pose.rotation),
                options: 0,
                height: test.height,
                ignored: &ignored,
            };
            let refusal = held.refusal_from(world, test, holder)?;
            if refusal.is_some() {
                return Ok(refusal);
            }
        }
        Ok(None)
    }

    fn held_subject(
        &self,
        world: &SavedSearchWorld<'_>,
        guid: u64,
        level: i32,
    ) -> Result<Rc<Self>, Unsupported> {
        if let Some(subject) = self.held_subjects.borrow().get(&(guid, level)) {
            return Ok(Rc::clone(subject));
        }
        let reader = world.reader().ok_or(Unsupported);
        let reader = answered("held_reader", reader, || format!("object={guid:016X}"))?;
        let subject = Rc::new(Self::new(reader, guid, level)?);
        let mut known = self.held_subjects.borrow_mut();
        known.insert((guid, level), Rc::clone(&subject));
        Ok(subject)
    }

    fn refusal_alone(
        &self,
        world: &SavedSearchWorld<'_>,
        test: PlacementTest<'_>,
        holder: Option<Holder>,
    ) -> Result<Option<Refusal>, Unsupported> {
        let about = || self.about(&test);
        let lot = answered("subject_lot", world.lot(test.lot).ok_or(Unsupported), about)?;
        let [x, z] = test.local;
        let point = LotPoint { x, y: 0., z };
        let level = self.level;
        if !lot.contains(point) {
            return Ok(Some(Refusal::Outside));
        }
        if lot.layer(level).is_none() {
            return Ok(Some(Refusal::MissingLevel));
        }
        if !test.angle.is_finite() {
            return refuse("subject_angle", about);
        }
        let ignore =
            |id| id == self.owner || self.contents.contains(&id) || test.ignored.contains(&id);
        if let Some(own) = &self.own {
            return own.refusal(world, lot, test, holder, level, ignore);
        }
        if !self.sim_outline {
            let platform = self.off_platforms && {
                let platform = lot.deck.fountain(test.local, level);
                answered("whole_platform", platform, about)?
            };
            if platform {
                trace_rejected("whole_platform", about);
            }
            return Ok(platform.then_some(Refusal::Area {
                code: Some((0xf2, 0)),
                owner: self.owner,
            }));
        }
        let shape = test.outline();
        let support = support_failure(lot, level, &shape, self.owner);
        let support = answered("subject_floor", support, about)?;
        if support == Some(Refusal::Outside) {
            return Ok(support);
        }
        let touched = sectors(lot, level, &shape).ok_or(Unsupported);
        let touched = answered("subject_sectors", touched, about)?;
        let sea = world.sea_height();
        let (mut firm, mut wet, mut afloat) = (true, false, test.has(IN_SEA));
        for &(tile, side) in &touched {
            let facts = lot.area_sector(tile, level, side, sea);
            let facts = answered("subject_surface", facts, about)?;
            firm &= surface_passes(GROUND, level, test.has(IN_SEA), &facts);
            wet |= level == 0 && facts.sea;
            // The storey above a diving lot is open sea and has no floor. A
            // diver who comes up is placed there.
            afloat &= level == 1 && facts.sea;
        }
        let support = support.filter(|_| !afloat);
        if firm && support.is_some() && wet && test.has(IN_SEA) {
            // The original does not read the floor mask. Whether a hole in
            // it can lie in the sea that AllowInSea accepts is not known.
            return refuse("subject_sea", about);
        }
        if !firm || support.is_some() {
            return Ok(Some(Refusal::MissingFloor(self.owner)));
        }
        let platform = test.on_one_platform(lot, level, &touched);
        if !answered("subject_platform", platform, about)? {
            trace_rejected("subject_on_platform", about);
            return Ok(Some(Refusal::Area {
                code: None,
                owner: self.owner,
            }));
        }
        if let Some(holder) = holder.filter(|holder| holder.level == level) {
            let code = match world.line_wall(test.lot, [holder.local, test.local], level) {
                Ok(Crossing::Clear) => None,
                Ok(Crossing::Blocked(_, code)) => Some(code.map(|code| (code, 0))),
                Ok(Crossing::Unread(_)) | Err(Unsupported) => return refuse("subject_held", about),
            };
            if let Some(code) = code {
                trace_rejected("subject_behind_wall", about);
                let owner = self.owner;
                return Ok(Some(Refusal::Area { code, owner }));
            }
        }
        let blocker = world.sim_placement_blocker(
            test.lot,
            &shape,
            level,
            false,
            test.others(),
            test.skip(),
            ignore,
        );
        if let Some(guid) = answered("subject_overlap", blocker, about)? {
            return Ok(Some(Refusal::Overlap(guid)));
        }
        // Routable constrains an existing placement polygon. The extra centre
        // probe belongs to the tile search, not a supplied pose.
        let clear = test.route_clear(world, level, self.owner, &shape);
        Ok((!answered("subject_route", clear, about)?).then_some(Refusal::NoRoute))
    }
}

/// Tile centres cover a full tile mask. Free positions, including those
/// straddling a tile edge, test only the triangles the polygon touches.
pub(in crate::saved_native_reader) fn support_failure(
    lot: &LotView,
    level: i32,
    shape: &[[f32; 2]],
    owner: u64,
) -> Result<Option<Refusal>, Unsupported> {
    let limits = bounds(shape).ok_or(Unsupported)?;
    let [left, top, right, bottom] = limits;
    if !inside(lot, shape)? {
        return Ok(Some(Refusal::Outside));
    }
    for i in left.floor() as i32..right.ceil() as i32 {
        for j in top.floor() as i32..bottom.ceil() as i32 {
            let x = i as f32;
            let z = j as f32;
            let corners = [[x, z], [x + 1., z], [x + 1., z + 1.], [x, z + 1.]];
            let mut required = 0;
            for side in 0..4 {
                let triangle = [corners[(side + 1) & 3], corners[side], [x + 0.5, z + 0.5]];
                if overlap(
                    &triangle,
                    bounds(&triangle).ok_or(Unsupported)?,
                    shape,
                    limits,
                ) {
                    required |= 1 << side;
                }
            }
            if required != 0 && !lot.placement_floor([i, j], level, required)? {
                return Ok(Some(Refusal::MissingFloor(owner)));
            }
        }
    }
    Ok(None)
}

/// Both corners of the outline's bounding box lie within the lot, edges included.
pub(super) fn inside(lot: &LotView, shape: &[[f32; 2]]) -> Result<bool, Unsupported> {
    let [left, top, right, bottom] = bounds(shape).ok_or(Unsupported)?;
    Ok(lot.contains(LotPoint {
        x: left,
        y: 0.,
        z: top,
    }) && lot.contains(LotPoint {
        x: right,
        y: 0.,
        z: bottom,
    }))
}

/// A missing component and a resolved component with no enabled placement
/// areas both select the fallback. A missing component record is ambiguous.
/// The enabled placement areas.
fn placement_areas(
    reader: &Reader,
    subject: &NativeObjectState,
) -> Result<Vec<OwnArea>, Unsupported> {
    let fail = |state: &str| {
        refuse("subject_footprint", || {
            format!("object={:016X} state={state}", subject.guid)
        })
    };
    let resolved = match reader.footprints.get(&subject.guid) {
        None if !subject.spatial.footprint => return Ok(Vec::new()),
        None => return fail("missing"),
        Some(ObjectFootprint::Unavailable) => return fail("unavailable"),
        Some(ObjectFootprint::Saved(state)) => footprints::load(state.clone()),
        Some(ObjectFootprint::Created(keys, _)) => footprints::load_created(*keys),
        Some(ObjectFootprint::Loaded(state)) => return Ok(own_areas(state)),
    };
    match resolved {
        Ok(Some(state)) => Ok(own_areas(&state)),
        Ok(None) => fail("unresolved"),
        Err(_) => fail("unreadable"),
    }
}

/// The enabled placement areas of a footprint.
pub(super) fn own_areas(state: &footprints::FootprintState) -> Vec<OwnArea> {
    state
        .active_placement_shapes()
        .into_iter()
        .map(|(name, shape)| OwnArea {
            name,
            points: shape.points.clone(),
            offset: i32::from(shape.level),
            intersection: shape.intersection(),
            surface: shape.surface_type(),
            attributes: shape.surface_attributes(),
        })
        .collect()
}

/// The area a script gave the object for a placement test, as on a lane of
/// a platform. The original adds it to the areas of the footprint: floor or
/// terrain, inside or outside a room, and no exempt intersections.
fn contour_area(reader: &Reader, owner: u64) -> Result<Option<OwnArea>, Unsupported> {
    let Some(contour) = reader.world.dynamic_footprint(owner, false) else {
        return Ok(None);
    };
    if !matches!(contour.kind, DynamicFootprintKind::Discourage { placement, .. } if placement) {
        return Ok(None);
    }
    let Some(offset) = contour.level_offset else {
        return refuse("subject_contour", || {
            format!("object={owner:016X} level unknown")
        });
    };
    Ok(Some(OwnArea {
        name: 0,
        points: contour.points.clone(),
        offset: offset.into(),
        intersection: 0,
        surface: 3,
        attributes: 3,
    }))
}

/// Object flag of a catalog that also stands on water.
const WATER_OBJECT: u32 = 0x8_0000;

/// The subject's OBJD and whether it has the key of version 0x19.
fn own_catalog(subject: &NativeObjectState) -> Result<(objd::Object, bool), Unsupported> {
    subject
        .catalog
        .filter(|key| key.type_id == types::OBJD)
        .and_then(|key| crate::object_factory::saved_or_catalog(key).ok().flatten())
        .and_then(|data| {
            let level_key = objd::has_level_one_key(&data).ok()?;
            Some((objd::parse(&data).ok()?, level_key))
        })
        .ok_or(Unsupported)
}

/// What the subject cuts out of a floor.
fn own_floor_cut(
    subject: &NativeObjectState,
    catalog: &objd::Object,
) -> Result<Option<objd::FloorCutout>, Unsupported> {
    let key = subject
        .catalog
        .filter(|_| catalog.object_flags & FLOOR_CUT != 0);
    key.map_or(Ok(None), floor_cut)
}

/// Whether the Model component has a box, or `None` when it cannot be read.
pub(super) fn model_box(reader: &Reader, subject: &NativeObjectState) -> Option<bool> {
    if !subject.spatial.model {
        let found = plant_box(reader, subject).is_some();
        if !found {
            if let Some(detail) = missing_plant(reader, subject) {
                super::trace("neighbour_plant", || detail);
            }
        }
        return Some(found);
    }
    map_tag::local_bounds(reader, subject).ok().map(|_| true)
}

/// Names a plant that is in nobody's way because its template gives no box.
pub(super) fn missing_plant(reader: &Reader, object: &NativeObjectState) -> Option<String> {
    if !object.spatial.tree || plant_box(reader, object).is_some() {
        return None;
    }
    let tree = reader
        .components
        .get(&object.guid)
        .and_then(|own| own.tree.as_ref());
    Some(format!(
        "object={:016X} plant={:?} reason=template",
        object.guid,
        tree.map(|tree| tree.key)
    ))
}

/// The box around all plants of a Tree component, in the frame of its owner.
pub(super) fn plant_box(reader: &Reader, object: &NativeObjectState) -> Option<Bounds> {
    let bounds = reader.tree_bounds.get(&object.guid);
    bounds
        .filter(|_| object.spatial.tree)
        .and_then(|plants| plants.local_bounds())
}

/// The building restriction of an editor lets a steered object into any zone
/// of a lot. Only a Sim and a stroller, a car (Steering type 2) with a
/// subcategory of its own, follow the zone rule of every other object.
fn any_zone(subject: &NativeObjectState, catalog: &objd::Object) -> bool {
    let spatial = &subject.spatial;
    let stroller = spatial.steering_kind == 2 && catalog.first_subcategories & STROLLER != 0;
    spatial.steering && !spatial.sim && !stroller
}

/// First subcategory of a stroller; see `objd::catalog_is_stroller`.
const STROLLER: u64 = 1 << 55;

/// In an editor with the building restriction on, a stroller follows the
/// general zone rule of the whole-object check, which is not implemented.
/// Other non-Sim steered models take the any-zone answer.
pub(super) fn car_build_restriction(
    reader: &Reader,
    subject: &NativeObjectState,
) -> Result<(), Unsupported> {
    let spatial = &subject.spatial;
    if spatial.steering
        && spatial.steering_kind == 2
        && !spatial.sim
        && modes::is_restricted()
        && reader.play_mode.editor()
        && !own_catalog(subject).is_ok_and(|(catalog, _)| any_zone(subject, &catalog))
    {
        return refuse("subject_catalog", || {
            format!(
                "object={:016X} objd={:?} reason=car_build_restriction",
                subject.guid,
                subject.catalog.map(|key| key.instance)
            )
        });
    }
    Ok(())
}

/// Subcategories in whose way some objects are reported with another code.
const OWN_CODES: u64 = 1 << 1 | 1 << 4 | 1 << 25;

fn catalog_placement(profile: &objd::Object) -> CatalogPlacement {
    CatalogPlacement {
        object_flags: profile.object_flags,
        secondary_flags: profile.secondary_flags,
        wall_placement: profile.wall_placement,
        wall_cutouts: profile.wall_cutouts.len(),
        build_categories: profile.build_categories,
        placement_masks: profile.placement_masks,
        // The caller knows whether any area is tested.
        footprint: false,
    }
}

/// Whether no unmodelled catalog rule of the whole object applies on this
/// level. Above the ground floor secondary flag 1 tests the storey below,
/// and on level 1 the key added in OBJD version 0x19 selects a test that is
/// not analysed. The rule of [`NO_PLATFORM`] is tested at each position, and
/// so are the [`FREE_SIDES`], which an object without areas does not have.
fn plain_catalog(catalog: &CatalogPlacement, level: i32, level_key: bool) -> bool {
    let known = CatalogPlacement {
        object_flags: catalog.object_flags & !NO_PLATFORM,
        wall_placement: catalog.wall_placement & !FREE_SIDES,
        ..*catalog
    };
    known.only_rooms_matter()
        && !(level > 0 && catalog.secondary_flags & STOREY_BELOW != 0)
        && !(level == 1 && level_key)
}

/// Whether an object without areas has a word that the original reads.
fn has_own_rules(subject: &NativeObjectState, level: i32) -> bool {
    subject.spatial.tree
        || own_catalog(subject).is_ok_and(|(catalog, level_key)| {
            !plain_catalog(&catalog_placement(&catalog), level, level_key)
        })
}

/// The original keeps the model box of an object on a wall from reaching into
/// the wall behind it by a small step.
fn off_the_wall([mut low, high]: Bounds, product: &Product) -> Bounds {
    const ON_WALL: u32 = 0x4002;
    const WALL: f32 = -0.5;
    let clamped =
        product.wall & ON_WALL != 0 && !product.opening() && !product.finish() && !product.cuts;
    if clamped && low[2] > -0.575 {
        low[2] = low[2].max(WALL);
    }
    [low, high]
}

/// Whether the object fits a slot of another one only, as a sink in a
/// counter.
fn in_slots_only(subject: &NativeObjectState, catalog: &objd::Object) -> Result<bool, Unsupported> {
    /// The masks of the catalog with the slots that they go with.
    const HELD: [(u64, u32); 2] = [(0x200_0000, 0x400), (4, 0x2000)];
    if HELD
        .iter()
        .all(|(mask, _)| catalog.placement_masks & mask == 0)
    {
        return Ok(false);
    }
    let data = subject
        .catalog
        .and_then(|key| crate::object_factory::saved_or_catalog(key).ok().flatten());
    let slots = data
        .ok_or(Unsupported)
        .and_then(|data| objd::slot_placement_flags(&data).map_err(|_| Unsupported));
    let slots = answered("subject_slots", slots, || {
        format!("object={:016X}", subject.guid)
    })?;
    Ok(HELD
        .iter()
        .any(|&(mask, slot)| catalog.placement_masks & mask != 0 && slots & slot != 0))
}

/// Own areas are tested only for catalogs without a set word that the
/// original reads and OpenHood does not model. Every other catalog, and
/// every area outside the analysed surface masks and intersection bits, is
/// refused by name.
pub(super) fn own_area_subject(
    subject: &NativeObjectState,
    level: i32,
    areas: &[OwnArea],
) -> Result<(), Unsupported> {
    let on_roof = on_roof(subject.location);
    let list = || {
        areas
            .iter()
            .map(|a| {
                format!(
                    "{:08X}/{:+}/{:#x}/{:#x}/{:#x}",
                    a.name, a.offset, a.intersection, a.surface, a.attributes
                )
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    let fail = |reason: String| {
        refuse("subject_area", || {
            format!(
                "object={:016X} catalog={:?} level={level} sim={} reason={reason} areas={}",
                subject.guid,
                subject.catalog.map(|key| key.instance),
                subject.spatial.sim,
                list()
            )
        })
    };
    // The area checks read neither Steering nor Effect of the subject, and a
    // Sim with own areas takes the same checks as an object.
    let Ok((profile, level_key)) = own_catalog(subject) else {
        return fail("unreadable_objd".into());
    };
    let mut objects = profile.object_flags;
    // A cut in another storey has more rules, which are not analysed.
    if own_floor_cut(subject, &profile).is_ok_and(|cut| cut.is_some_and(|cut| cut.storey == 0)) {
        objects &= !FLOOR_CUT;
    }
    // Stairs, stacked parts and wall finishes ask for more than is analysed,
    // as does a building shell.
    const FLAGS: u32 = FLOOR_CUT | 0x400_0000;
    const CATEGORIES: u32 = 0x1_0000 | 0x2_0000 | 0x4_0000;
    let categories = Product::of(&profile).categories;
    if objects & FLAGS != 0
        || (level < 0 && objects & 0x800_0000 != 0)
        || categories & CATEGORIES != 0
        || (level > 0 && profile.secondary_flags & STOREY_BELOW != 0)
        || (level == 1 && level_key)
    {
        return fail(format!(
            "flags={:#x}/{:#x} wall={:#x} cutouts={} masks={:#x} build={:#x} subcategories={:#x} level_key={level_key}",
            profile.object_flags,
            profile.secondary_flags,
            profile.wall_placement,
            profile.wall_cutouts.len(),
            profile.placement_masks,
            profile.build_categories,
            profile.first_subcategories
        ));
    }
    if let Some(area) = areas.iter().find(|area| !area.known(on_roof)) {
        return fail(format!("area={:08X}", area.name));
    }
    Ok(())
}

/// Everything attached to an object, at any depth. No test of the object
/// meets it, whatever its slot says.
fn contents(reader: &Reader, owner: u64) -> Vec<u64> {
    let mut found: Vec<u64> = reader.world.children(owner).map(|c| c.guid).collect();
    let mut next = 0;
    while let Some(&holder) = found.get(next) {
        found.extend(reader.world.children(holder).map(|c| c.guid));
        next += 1;
    }
    found
}

/// The objects in the containment slots of `holder`, in the order of its slot
/// table, then those on its bones. A child of a routing or an effect slot is
/// not among them. With each comes whether its place is known: without a
/// table no slot has one.
fn slot_children<'r>(
    reader: &'r Reader,
    holder: &NativeObjectState,
) -> Vec<(&'r NativeObjectState, bool)> {
    let children: Vec<_> = reader.world.children(holder.guid).collect();
    if children.is_empty() {
        return Vec::new();
    }
    let table = holder.slot_resource.and_then(|key| {
        crate::slots::read_slot_resource(key, |bytes| Ok(lot::parse_slot_table(bytes)?)).ok()
    });
    let mut placed = Vec::new();
    for child in children {
        let Some(parent) = child.transform.and_then(|t| t.parent) else {
            continue;
        };
        if parent.flags[1] != 0 {
            placed.push((usize::MAX, child, true));
            continue;
        }
        let Some(table) = &table else {
            placed.push((0, child, false));
            continue;
        };
        let mut rows = table.containment.iter();
        if let Some(row) = rows.position(|slot| slot.name_hash == parent.slot_hash) {
            placed.push((row, child, true));
        }
    }
    placed.sort_by_key(|&(row, ..)| row);
    placed
        .into_iter()
        .map(|(_, child, known)| (child, known))
        .collect()
}

/// The box of an object's model in its own frame, joined with the boxes of
/// everything its slots hold, whatever the slots say. An object without a box
/// adds nothing, nor does what it holds. The error names the object whose box
/// or slot cannot be read.
pub(super) fn joined_box(
    reader: &Reader,
    object: &NativeObjectState,
) -> Result<Option<Bounds>, u64> {
    let spatial = &object.spatial;
    let own = match (spatial.model, spatial.tree) {
        (true, _) => map_tag::local_bounds(reader, object).ok(),
        (false, true) => plant_box(reader, object),
        (false, false) => return Ok(None),
    };
    let own = own.ok_or(object.guid)?;
    let [mut low, mut high] = own;
    for (child, known) in slot_children(reader, object) {
        let Some([from, to]) = joined_box(reader, child)? else {
            continue;
        };
        if !known {
            return Err(child.guid);
        }
        let pose = reader.world.held_transform(child.guid).ok_or(child.guid)?;
        for corner in 0..8 {
            let point = std::array::from_fn(|i| if corner >> i & 1 == 0 { from } else { to }[i]);
            let turned = rotate_vector(pose.rotation, point);
            for i in 0..3 {
                let at = turned[i] + pose.position[i];
                low[i] = low[i].min(at);
                high[i] = high[i].max(at);
            }
        }
    }
    Ok(Some([low, high]))
}

/// The box the height, stairs and overlap checks take for the subject. One
/// that cannot be read refuses a Sim, a steered object and an effect; any
/// other subject is then tested with the box of its own model.
fn joined_corners(
    reader: &Reader,
    subject: &NativeObjectState,
) -> Result<Option<Bounds>, Unsupported> {
    let child = match joined_box(reader, subject) {
        Ok(corners) => return Ok(corners),
        Err(id) if id == subject.guid => return Ok(None),
        Err(child) => child,
    };
    let about = || {
        format!(
            "object={:016X} reason=components=slot child={child:016X}",
            subject.guid
        )
    };
    let spatial = &subject.spatial;
    if spatial.sim || spatial.steering || spatial.effect {
        return refuse("subject_area", about);
    }
    trace("subject_box", about);
    Ok(map_tag::local_bounds(reader, subject).ok())
}

/// The attached objects that are tested on their own after the subject: the
/// slot or the object's catalog asks for it, as in the overlap check. They
/// come in the order of the slots, each with its pose in the subject's frame.
fn tested_children(
    reader: &Reader,
    owner: u64,
) -> Result<Vec<(u64, NativeTransform)>, Unsupported> {
    let world = &reader.world;
    let Some(holder) = world.handle_for_guid(owner).and_then(|h| world.get(h)) else {
        return Ok(Vec::new());
    };
    let mut held = Vec::new();
    for (child, known) in slot_children(reader, holder) {
        let fail = |reason: &str| {
            refuse("subject_children", || {
                let parent = child.transform.and_then(|t| t.parent);
                let slot = parent.map_or(0, |parent| parent.slot_hash);
                format!(
                    "object={owner:016X} child={:016X} slot={slot:#010x} reason={reason}",
                    child.guid
                )
            })
        };
        match idle_in_slot(reader, child.guid) {
            Some(true) => continue,
            Some(false) if child.location.is_none() => continue,
            Some(false) if known => {}
            Some(false) => return fail("slot"),
            None => return fail("flags"),
        }
        let Some(pose) = world.held_transform(child.guid) else {
            return fail("pose");
        };
        held.push((child.guid, pose));
    }
    Ok(held)
}

/// The angle at which an attached object is tested. The original takes it
/// from the scalar part of the rotation alone, so a turn by a negative angle
/// becomes the positive one. Rounding past one leaves no angle.
pub(super) fn held_angle([_, _, _, w]: [f32; 4]) -> f32 {
    (f64::from(w).acos() as f32) * 2.
}

/// Object flag of a catalog that may not stand on a platform, as bookcases.
const NO_PLATFORM: u32 = 0x4000_0000;

/// Secondary OBJD flag that tests the storey below a point above level 0.
const STOREY_BELOW: u32 = 0x2;

pub(super) fn ordinary_subject(subject: &NativeObjectState, level: i32) -> Result<(), Unsupported> {
    let fail = |reason: &str| {
        refuse("subject_catalog", || {
            format!("object={:016X} level={level} reason={reason}", subject.guid)
        })
    };
    let Some(key) = subject.catalog.filter(|key| key.type_id == types::OBJD) else {
        return fail("no_objd");
    };
    let Some(data) = crate::object_factory::saved_or_catalog(key).ok().flatten() else {
        return fail("unreadable_objd");
    };
    let Ok(profile) = objd::parse(&data) else {
        return fail("unreadable_objd");
    };
    if !subject.spatial.sim {
        // The lot test reads Steering only to waive the building zone check
        // for a non-Sim, so a steered model follows the model rules below. An
        // object without a model, or an effect, does so too.
        // On every storey, basements included, the same catalog conditions
        // apply as for objects placed along lot edges. A Footprint component
        // without an enabled placement area adds none. Movement flags do
        // not create an area or add a constraint without the corresponding
        // placement mask.
        let Ok(level_key) = objd::has_level_one_key(&data) else {
            return fail("unreadable_objd");
        };
        if plain_catalog(&catalog_placement(&profile), level, level_key) {
            return Ok(());
        }
        return refuse("subject_catalog", || {
            format!(
                "object={:016X} level={level} objd={:016X} footprint={} flags={:#x}/{:#x} wall={:#x} cutouts={} masks={:#x} build={:#x} level_key={level_key}",
                subject.guid,
                key.instance,
                subject.spatial.footprint,
                profile.object_flags,
                profile.secondary_flags,
                profile.wall_placement,
                profile.wall_cutouts.len(),
                profile.placement_masks,
                profile.build_categories
            )
        });
    }
    if profile.object_flags != 2
        || !matches!(profile.movement_flags, 0 | 0x1c)
        || profile.secondary_flags != 0
        || profile.wall_placement != 0
        || !profile.wall_cutouts.is_empty()
        || profile.placement_masks != 0
        || profile.build_categories != 0
    {
        return refuse("subject_catalog", || {
            format!(
                "object={:016X} level={level} objd={:016X} sim={} footprint={} flags={:#x}/{:#x} movement={:#x} wall={:#x} cutouts={} masks={:#x} build={:#x}",
                subject.guid,
                key.instance,
                subject.spatial.sim,
                subject.spatial.footprint,
                profile.object_flags,
                profile.secondary_flags,
                profile.movement_flags,
                profile.wall_placement,
                profile.wall_cutouts.len(),
                profile.placement_masks,
                profile.build_categories
            )
        });
    }
    Ok(())
}
