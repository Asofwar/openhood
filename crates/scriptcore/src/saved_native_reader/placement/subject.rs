//! Lot placement shared by searches and single-position queries.

use super::{
    answered,
    areas::{sectors, OwnArea, OwnAreas},
    refuse, Unsupported,
};
use crate::{
    footprints,
    route_search::{
        planner::world_grid::{bounds, overlap},
        world::SavedSearchWorld,
        world_candidate::OtherAreas,
        world_lot::{LotPoint, LotView},
    },
    saved_native_reader::{
        footprints::{scripted, ObjectFootprint},
        lot_state::modes,
        map_tag, Reader,
    },
    special_lot_placement::CatalogPlacement,
};
use oh_formats::{lot, objd, types};
use oh_world::native_objects::{effect::EFFECT_OBJECT, NativeObjectState};

#[derive(Clone, Copy)]
pub(in crate::saved_native_reader) struct PlacementTest<'a> {
    pub(in crate::saved_native_reader) lot: u64,
    pub(in crate::saved_native_reader) local: [f32; 2],
    pub(in crate::saved_native_reader) angle: f32,
    pub(in crate::saved_native_reader) routable: bool,
    /// AllowOffLot: an outline may cross the lot rectangle.
    pub(in crate::saved_native_reader) off_lot: bool,
    /// TemporaryPlacement: other objects are tested with their routing areas.
    pub(in crate::saved_native_reader) temporary: bool,
    /// Height of the tested position above the floor of its level. The lot
    /// search always tests at the floor.
    pub(in crate::saved_native_reader) height: f32,
    pub(in crate::saved_native_reader) ignored: &'a [u64],
}

impl PlacementTest<'_> {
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
    children: Vec<u64>,
    pub(super) level: i32,
    pub(super) sim_outline: bool,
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
        let (areas, extent) = placement_areas(reader, subject)?;
        if areas.is_empty() {
            ordinary_subject(subject, level)?;
            car_build_restriction(reader, subject)?;
        }
        let children = effect_children(reader, subject)?;
        let own = if areas.is_empty() {
            None
        } else {
            own_area_subject(subject, level, &areas)?;
            let model = subject
                .spatial
                .model
                .then(|| map_tag::local_bounds(reader, subject).ok())
                .flatten();
            Some(OwnAreas {
                owner,
                model: model_box(reader, subject),
                heights: model.map(|[low, high]| [low[1], high[1]]),
                // Every corner of a box within `most` of each axis lies
                // within this radius of the origin.
                reach: model.map(|[low, high]| {
                    // The empty box of a model without geometry holds no
                    // area, so the original tests the area alone. Only a
                    // subject with this Location flag always uses the box.
                    let boxed = subject.location.is_some_and(|p| p.flags & 0x20 != 0);
                    let empty = low.iter().zip(&high).all(|(low, high)| low > high);
                    if empty && !boxed {
                        return f32::NEG_INFINITY;
                    }
                    let most = low
                        .iter()
                        .chain(&high)
                        .fold(extent, |most, v| most.max(v.abs()));
                    most * std::f32::consts::SQRT_2
                }),
                clearance_exempt: own_catalog(subject)?.room_categories & 0x800 != 0,
                scripted: scripted(reader, owner),
                restricted_editor: modes::is_restricted() && reader.play_mode.editor(),
                slotted: !children.is_empty(),
                areas,
            })
        };
        Ok(Self {
            owner,
            children,
            level,
            sim_outline: subject.spatial.sim,
            own,
        })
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
            |id| id == self.owner || self.children.contains(&id) || test.ignored.contains(&id);
        if let Some(own) = &self.own {
            return own.refusal(world.reader(), world, lot, test, level, ignore);
        }
        if !self.sim_outline {
            return Ok(None);
        }
        if test.temporary {
            // The Sim outline is tested against other objects with the
            // area mask that TemporaryPlacement changes.
            return refuse("subject_temporary", about);
        }
        let shape = test.outline();
        let support = support_failure(lot, level, &shape, self.owner);
        if let Some(reason) = answered("subject_floor", support, about)? {
            return Ok(Some(reason));
        }
        // No touched sector may hold a pool: water one level down, or a
        // pool bottom on this level. Only on the ground floor does a bottom
        // without a floor pattern count, as terrain.
        let pool = || {
            for (tile, side) in sectors(lot, level, &shape).ok_or(Unsupported)? {
                let water = |at| Ok(matches!(lot.foundation_kind(tile, at)?, Some(3 | 6)));
                if water(level - 1)? && lot.pool_shape_at(tile, level - 1, 1 << side)?
                    || water(level)? && (level != 0 || lot.floor_finish(tile, level, side)? != 0)
                {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        if answered("subject_pool", pool(), about)? {
            return Ok(Some(Refusal::MissingFloor(self.owner)));
        }
        if answered(
            "subject_fountain",
            lot.deck.fountain(test.local, level),
            about,
        )? {
            return refuse("subject_surface", about);
        }
        let blocker = world.sim_placement_blocker(
            test.lot,
            &shape,
            level,
            false,
            OtherAreas::Placement,
            ignore,
        );
        if let Some(guid) = answered("subject_overlap", blocker, about)? {
            return Ok(Some(Refusal::Overlap(guid)));
        }
        // Routable constrains an existing placement polygon. The extra centre
        // probe belongs to the tile search, not a supplied pose.
        if !test.routable {
            return Ok(None);
        }
        let clear = world.placement_shape_clear(test.lot, level, self.owner, &shape);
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
/// The enabled placement areas and the footprint extent of every area.
fn placement_areas(
    reader: &Reader,
    subject: &NativeObjectState,
) -> Result<(Vec<OwnArea>, f32), Unsupported> {
    let fail = |state: &str| {
        refuse("subject_footprint", || {
            format!("object={:016X} state={state}", subject.guid)
        })
    };
    let collect = |state: &footprints::FootprintState| {
        let areas = state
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
            .collect();
        (areas, state.extent())
    };
    let resolved = match reader.footprints.get(&subject.guid) {
        None if !subject.spatial.footprint => return Ok((Vec::new(), 0.)),
        None => return fail("missing"),
        Some(ObjectFootprint::Unavailable) => return fail("unavailable"),
        Some(ObjectFootprint::Saved(state)) => footprints::load(state.clone()),
        Some(ObjectFootprint::Created(keys, _)) => footprints::load_created(*keys),
        Some(ObjectFootprint::Loaded(state)) => return Ok(collect(state)),
    };
    match resolved {
        Ok(Some(state)) => Ok(collect(&state)),
        Ok(None) => fail("unresolved"),
        Err(_) => fail("unreadable"),
    }
}

/// The subject's OBJD. Callers have already required a readable definition.
fn own_catalog(subject: &NativeObjectState) -> Result<objd::Object, Unsupported> {
    subject
        .catalog
        .filter(|key| key.type_id == types::OBJD)
        .and_then(|key| crate::object_factory::saved_or_catalog(key).ok().flatten())
        .and_then(|data| objd::parse(&data).ok())
        .ok_or(Unsupported)
}

/// Whether the Model component has a box, or `None` when it cannot be read.
pub(super) fn model_box(reader: &Reader, subject: &NativeObjectState) -> Option<bool> {
    if !subject.spatial.model {
        return Some(false);
    }
    map_tag::local_bounds(reader, subject).ok().map(|_| true)
}

/// In an editor with the building restriction on, the original sends a car
/// (Steering type 2) through the general zone rule of the whole-object
/// check under an extra condition that is not analysed. Other non-Sim
/// steered models take the any-zone answer.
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

/// Own areas are tested only for the catalog whose placement path is
/// established: the UFO abduction jig and objects with the same placement
/// words. Every other catalog, and every area outside the analysed
/// surface masks and intersection bits, is refused by name.
fn own_area_subject(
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
    if subject.spatial.sim
        || subject.spatial.tree
        || subject.spatial.steering
        || subject.spatial.effect
    {
        return fail("components".into());
    }
    let Ok(profile) = own_catalog(subject) else {
        return fail("unreadable_objd".into());
    };
    // Object flag 17 alone: no wall, stacking, counter, platform or build
    // category rule takes part, and the floor-object check is skipped.
    if profile.object_flags != 0x2_0000
        || profile.secondary_flags != 0
        || profile.wall_placement != 0
        || !profile.wall_cutouts.is_empty()
        || profile.placement_masks != 0
        || profile.build_categories != 0
        || profile.first_subcategories & 0x8000_0000 != 0
    {
        return fail(format!(
            "flags={:#x}/{:#x} wall={:#x} cutouts={} masks={:#x} build={:#x} subcategories={:#x}",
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
        !matches!(a.surface, 0x3 | 0x40)
            || a.intersection & !0x8 != 0
            || a.attributes & !7 != 0
            || a.points.is_empty()
    }) {
        return fail(format!("area={:08X}", area.name));
    }
    Ok(())
}

/// An effect slot has no containment flags. An effect has no OBJD to
/// request a separate placement check, whether saved or created by Swarm.
fn effect_children(reader: &Reader, subject: &NativeObjectState) -> Result<Vec<u64>, Unsupported> {
    let mut children = reader.world.children(subject.guid).peekable();
    if children.peek().is_none() {
        return Ok(Vec::new());
    }
    let Some(key) = subject.slot_resource else {
        return refuse("subject_children", || {
            format!("object={:016X} slots=none", subject.guid)
        });
    };
    let table = crate::slots::read_slot_resource(key, |bytes| Ok(lot::parse_slot_table(bytes)?))
        .map_err(|_| Unsupported)?;
    children
        .map(|child| {
            let parent = child.transform.and_then(|t| t.parent).ok_or(Unsupported)?;
            let slot = parent.slot_hash;
            if !child
                .catalog
                .is_some_and(|key| key.type_id == EFFECT_OBJECT)
                || (!child.spatial.effect && reader.world.effect(child.guid).is_none())
                || child.spatial.footprint
                || reader.world.children(child.guid).next().is_some()
                || !table.effects.iter().any(|s| s.name_hash == slot)
                || table.containment.iter().any(|s| s.name_hash == slot)
            {
                return refuse("subject_children", || {
                    format!(
                        "object={:016X} child={:016X} slot={slot:#010x}",
                        subject.guid, child.guid
                    )
                });
            }
            Ok(child.guid)
        })
        .collect()
}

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
    let ordinary = if subject.spatial.sim {
        profile.object_flags == 2 && matches!(profile.movement_flags, 0 | 0x1c)
    } else {
        // The lot test reads Steering only to waive the building zone check
        // for a non-Sim, so a steered model follows the model rules below.
        // Placement without a model, or of an effect, is not analysed.
        // Own areas still refuse Steering: their per-area checks are
        // analysed only for the abduction jig catalog, not for vehicles.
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
        // apply as for objects placed along lot edges.
        // Movement flags do not create an area or
        // add a constraint without the corresponding placement mask. Above
        // the ground floor secondary flag 1 adds a test of the storey below,
        // and on level 1 the key added in OBJD version 0x19 selects a test
        // that is not analysed. Every installed catalog with that key is
        // already refused by its object flags.
        if !subject.spatial.footprint {
            let catalog = CatalogPlacement {
                object_flags: profile.object_flags,
                secondary_flags: profile.secondary_flags,
                wall_placement: profile.wall_placement,
                wall_cutouts: profile.wall_cutouts.len(),
                build_categories: profile.build_categories,
                placement_masks: profile.placement_masks,
                footprint: subject.spatial.footprint,
            };
            let storey_below = level > 0 && profile.secondary_flags & STOREY_BELOW != 0;
            let level_key = level == 1
                && match objd::has_level_one_key(&data) {
                    Ok(set) => set,
                    Err(_) => return fail("unreadable_objd"),
                };
            if catalog.only_rooms_matter() && !storey_below && !level_key {
                return Ok(());
            }
            return refuse("subject_catalog", || {
                format!(
                    "object={:016X} level={level} objd={:016X} flags={:#x}/{:#x} wall={:#x} cutouts={} masks={:#x} build={:#x} level_key={level_key}",
                    subject.guid,
                    key.instance,
                    profile.object_flags,
                    profile.secondary_flags,
                    profile.wall_placement,
                    profile.wall_cutouts.len(),
                    profile.placement_masks,
                    profile.build_categories
                )
            });
        }
        profile.object_flags == 0 && profile.movement_flags == 0
    };
    if !ordinary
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
