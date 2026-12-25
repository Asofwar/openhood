//! Lot placement shared by searches and single-position queries.

use super::{
    answered,
    areas::{
        floor_cut, idle_in_slot, known_surface, sectors, side_box, surface_passes, OwnArea,
        OwnAreas, FLOOR_CUT, FREE_SIDES, GROUND,
    },
    options::{IGNORE_DISCOURAGED, IN_FRONT_OF_DOORS, IN_SEA, PLATFORM_WALLS, TEMPORARY, TUNNELS},
    refuse, Unsupported, ALLOW_OFF_LOT, ROUTABLE,
};
use crate::{
    footprints,
    route_search::{
        planner::world_grid::{bounds, overlap},
        world::SavedSearchWorld,
        world_candidate::{OtherAreas, Skip},
        world_lot::{LotPoint, LotView},
    },
    saved_native_reader::{
        component_queries::on_roof,
        footprints::{scripted, ObjectFootprint},
        lot_state::modes,
        map_tag, Reader,
    },
    special_lot_placement::CatalogPlacement,
};
use oh_formats::{objd, types};
use oh_world::native_objects::{DynamicFootprintKind, NativeObjectState};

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

/// Keep the catalog and attachment checks out of the per-facing loop.
pub(in crate::saved_native_reader) struct PlacementSubject {
    owner: u64,
    /// Everything attached to the subject, at any depth.
    contents: Vec<u64>,
    pub(super) level: i32,
    pub(super) sim_outline: bool,
    /// The catalog keeps the subject off platforms.
    off_platforms: bool,
    own: Option<OwnAreas>,
}

impl PlacementSubject {
    pub(in crate::saved_native_reader) fn new(
        reader: &Reader,
        owner: u64,
        level: i32,
    ) -> Result<Self, Unsupported> {
        let subject = reader
            .world
            .handle_for_guid(owner)
            .and_then(|h| reader.world.get(h))
            .ok_or(Unsupported)?;
        let mut areas = placement_areas(reader, subject)?;
        let side_box = side_box(&areas);
        areas.extend(contour_area(reader, owner)?);
        if areas.is_empty() {
            ordinary_subject(subject, level)?;
            car_build_restriction(reader, subject)?;
        }
        idle_children(reader, subject)?;
        let mut off_platforms = false;
        let own = if areas.is_empty() {
            if !subject.spatial.sim {
                let (catalog, _) = own_catalog(subject)?;
                off_platforms = catalog.object_flags & NO_PLATFORM != 0;
            }
            None
        } else {
            own_area_subject(subject, level, &areas)?;
            slot_boxes(reader, subject)?;
            let (catalog, _) = own_catalog(subject)?;
            off_platforms = catalog.object_flags & NO_PLATFORM != 0;
            let model = subject
                .spatial
                .model
                .then(|| map_tag::local_bounds(reader, subject).ok())
                .flatten();
            Some(OwnAreas {
                owner,
                model: model_box(reader, subject),
                corners: model,
                clearance_exempt: catalog.room_categories & 0x800 != 0,
                flat_exempt: catalog.object_flags & (0x2_0000 | WATER_OBJECT) != 0,
                uneven: false,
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
                areas,
            })
        };
        Ok(Self {
            owner,
            contents: contents(reader, owner),
            level,
            sim_outline: subject.spatial.sim && own.is_none(),
            off_platforms,
            own,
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
        let mut subject = Self::new(reader, owner, 0)?;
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

    pub(in crate::saved_native_reader) fn refusal(
        &self,
        world: &SavedSearchWorld<'_>,
        test: PlacementTest<'_>,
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
            return own.refusal(world.reader(), world, lot, test, level, ignore);
        }
        if !self.sim_outline {
            let platform = self.off_platforms && {
                let platform = lot.deck.fountain(test.local, level);
                answered("whole_platform", platform, about)?
            };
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
        let (mut firm, mut wet) = (true, false);
        for &(tile, side) in &touched {
            let facts = lot.area_sector(tile, level, side, sea);
            let facts = answered("subject_surface", facts, about)?;
            // A special lot differs only above water, which is no floor.
            let passes = surface_passes(GROUND, level, false, test.has(IN_SEA), &facts);
            firm &= passes == Some(true);
            wet |= facts.sea;
        }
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
            return Ok(Some(Refusal::Area {
                code: None,
                owner: self.owner,
            }));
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
        return Some(false);
    }
    map_tag::local_bounds(reader, subject).ok().map(|_| true)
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

/// Own areas are tested only for catalogs without a set word that the
/// original reads and OpenHood does not model. Every other catalog, and
/// every area outside the analysed surface masks and intersection bits, is
/// refused by name.
pub(super) fn own_area_subject(
    subject: &NativeObjectState,
    level: i32,
    areas: &[OwnArea],
) -> Result<(), Unsupported> {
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
    // Sim with own areas takes the same checks as an object. A Tree brings a
    // box of its own, another one against stairs and a lift of the found
    // place, which are not implemented.
    if subject.spatial.tree {
        return fail("components=tree".into());
    }
    let Ok((profile, level_key)) = own_catalog(subject) else {
        return fail("unreadable_objd".into());
    };
    let mut catalog = catalog_placement(&profile);
    // A cut in another storey has more rules, which are not analysed.
    if own_floor_cut(subject, &profile).is_ok_and(|cut| cut.is_some_and(|cut| cut.storey == 0)) {
        catalog.object_flags &= !FLOOR_CUT;
    }
    // The area checks read these beside the words of the whole object.
    const FLAGS: u32 = 0x100_0000 | 0x2000_0000;
    const CATEGORIES: u32 = 0x1004_0ed0;
    if !plain_catalog(&catalog, level, level_key)
        || catalog.object_flags & FLAGS != 0
        || (level < 0 && catalog.object_flags & 0x800_0000 != 0)
        || catalog.categories() & CATEGORIES != 0
        || profile.first_subcategories & 0x8000_0000 != 0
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
    if let Some(area) = areas.iter().find(|a| {
        !known_surface(a.surface)
            || a.intersection & !0x8 != 0
            || a.attributes & !7 != 0
            || a.points.is_empty()
    }) {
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

/// The original adds the boxes of what the subject's slots hold to the box of
/// its model. That is not implemented, so a Sim, a steered object or an
/// effect that holds a model is refused.
fn slot_boxes(reader: &Reader, subject: &NativeObjectState) -> Result<(), Unsupported> {
    let spatial = &subject.spatial;
    if !spatial.model || !(spatial.sim || spatial.steering || spatial.effect) {
        return Ok(());
    }
    let mut children = reader.world.children(subject.guid);
    match children.find(|child| child.spatial.model || child.spatial.tree) {
        None => Ok(()),
        Some(child) => refuse("subject_area", || {
            format!(
                "object={:016X} reason=components=slot child={:016X}",
                subject.guid, child.guid
            )
        }),
    }
}

/// The original places an object in a slot of the subject on its own only
/// when the slot or the object's catalog asks for it, as the overlap check
/// does. What a Sim carries, and an effect, never do. The separate test of
/// a child that counts is not implemented.
fn idle_children(reader: &Reader, subject: &NativeObjectState) -> Result<(), Unsupported> {
    for child in reader.world.children(subject.guid) {
        if idle_in_slot(reader, child.guid) != Some(true) {
            return refuse("subject_children", || {
                let parent = child.transform.and_then(|t| t.parent);
                let slot = parent.map_or(0, |parent| parent.slot_hash);
                format!(
                    "object={:016X} child={:016X} slot={slot:#010x}",
                    subject.guid, child.guid
                )
            });
        }
    }
    Ok(())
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
    if subject.spatial.tree {
        return fail("tree");
    }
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
        // for a non-Sim, so a steered model follows the model rules below.
        // Placement without a model, or of an effect, is not analysed.
        let unanalysed = if !subject.spatial.model {
            Some("no_model")
        } else if subject.spatial.effect {
            Some("effect")
        } else {
            None
        };
        if let Some(reason) = unanalysed {
            return refuse("subject_catalog", || {
                format!(
                    "object={:016X} level={level} objd={:016X} reason={reason} steering={}/{}",
                    subject.guid,
                    key.instance,
                    subject.spatial.steering,
                    subject.spatial.steering_kind
                )
            });
        }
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
