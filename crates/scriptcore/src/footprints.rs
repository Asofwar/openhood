//! Per-object footprint area state behind the World footprint imports.
//!
//! See `docs/scriptcore/World.md`, section «Следы объектов».

use oh_dbpf::Tgi;
use oh_formats::footprint::{Area, Footprint, AREA_ENABLED};
#[cfg(native_stubs)]
use std::{cell::RefCell, collections::HashMap, sync::Arc};

/// Footprint state stored in one saved placement, with its resource keys resolved.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SavedFootprint {
    /// Component registration and the optional lot-local yaw of its Location.
    pub(crate) registered: bool,
    pub(crate) angle: Option<f32>,
    /// Resources of the placement list and the slot list; `None` for an empty key.
    pub(crate) resources: [Option<Tgi>; 2],
    /// Current flag words parallel to the two lists.
    pub(crate) states: [Vec<u32>; 2],
}

impl SavedFootprint {
    /// One of the saved flag words lets its area take part in routing.
    #[cfg(native_stubs)]
    pub(crate) fn routes(&self) -> bool {
        const ROUTING: u32 = AREA_ROUTING | AREA_ENABLED;
        let mut flags = self.states.iter().flatten();
        flags.any(|&flags| flags & ROUTING == ROUTING)
    }
}

/// Area flag bit of placement areas that form the owner's routing obstacle.
///
/// In the P01 save the saved type-4 outline of 6 050 single-shape owners is
/// exactly the set of their placement areas with both this bit and
/// `AREA_ENABLED` set.
pub(crate) const AREA_ROUTING: u32 = 0x2;

/// Moves an enabled area to the second group of the owner's shape.
#[cfg(native_stubs)]
const AREA_SECOND_GROUP: u32 = 0x8;

/// Placement properties of a single object-local outline.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AreaShape {
    pub(crate) points: Vec<[f32; 2]>,
    pub(crate) level: i8,
    pub(crate) bounds: [f32; 4],
    intersection: u32,
    surface_type: u32,
    surface_attributes: u32,
}

#[cfg(native_stubs)]
impl AreaShape {
    pub(crate) fn intersection(&self) -> u32 {
        self.intersection
    }

    pub(crate) fn surface_type(&self) -> u32 {
        self.surface_type
    }

    pub(crate) fn surface_attributes(&self) -> u32 {
        self.surface_attributes
    }
}

/// Area names, authored flags, current flags and object-local outlines of one list.
#[derive(Clone, Debug, Default, PartialEq)]
struct AreaList {
    names: Vec<u32>,
    authored: Vec<u32>,
    states: Vec<u32>,
    shapes: Vec<AreaShape>,
}

/// Both lists of a footprint component after its resources were read.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FootprintState {
    /// Cloning rebuilds authored masks from the keys, even after a live edit.
    pub(crate) resources: [Option<Tgi>; 2],
    pub(crate) registered: bool,
    pub(crate) angle: Option<f32>,
    lists: [AreaList; 2],
    primary_present: bool,
    saved: [Vec<u32>; 2],
    /// No saved shape fits the saved flags and pose.
    outdated: bool,
}

impl FootprintState {
    #[cfg(native_stubs)]
    pub(crate) fn area_states(&self) -> [Vec<u32>; 2] {
        self.lists.each_ref().map(|list| list.states.clone())
    }
    /// Joins saved flags with the placement areas of the first resource and
    /// the slot areas of the second. Returns `None` when the resource is only
    /// the stand-in for areas that the game generates.
    ///
    /// Stairs, platforms, pools and built fountains get their placement
    /// areas from the game at run time. The resource in the package is only
    /// a stand-in of one area for them, which would answer with a wrong
    /// shape. An ordinary object can also have words of another count: a
    /// patch or a mod gave it other areas after it was saved, as the third
    /// area of the pool ladder. The game then takes the new areas with their
    /// own flags. One that is left with a single area looks like a stand-in
    /// here and is refused.
    ///
    /// Slot words of another count only resize to the areas of the resource;
    /// the added words start at 0.
    ///
    /// A missing resource leaves the pointer at `+0x28` or `+0x30` null.
    /// The corresponding list stays empty, so its saved flag words are skipped.
    pub(crate) fn new(saved: SavedFootprint, resources: [Option<&Footprint>; 2]) -> Option<Self> {
        let [placement, slots] = resources;
        let areas: [Option<&[Area]>; 2] = [
            placement.map(|resource| resource.areas.as_slice()),
            slots.map(|resource| resource.slots.as_slice()),
        ];
        let mut lists: [AreaList; 2] = Default::default();
        let mut kept: [Vec<u32>; 2] = Default::default();
        for (index, (((list, areas), mut states), kept)) in lists
            .iter_mut()
            .zip(areas)
            .zip(saved.states)
            .zip(&mut kept)
            .enumerate()
        {
            let Some(areas) = areas else {
                continue;
            };
            if areas.len() != states.len() {
                if index == 1 {
                    states.resize(areas.len(), 0);
                } else if areas.len() == 1 {
                    return None;
                } else {
                    states = areas.iter().map(|area| area.flags).collect();
                }
            }
            *list = AreaList {
                names: areas.iter().map(|area| area.name).collect(),
                authored: areas.iter().map(|area| area.flags).collect(),
                states: states.clone(),
                shapes: areas
                    .iter()
                    .map(|area| AreaShape {
                        points: area.points.clone(),
                        level: area.level_offset,
                        bounds: area.bounds,
                        intersection: area.intersection,
                        surface_type: area.surface_type,
                        surface_attributes: area.surface_attributes,
                    })
                    .collect(),
            };
            *kept = states;
        }
        Some(Self {
            registered: saved.registered,
            resources: saved.resources,
            primary_present: placement.is_some(),
            angle: saved.angle,
            lists,
            saved: kept,
            outdated: false,
        })
    }

    /// New objects inherit the placement flags authored on each area.
    /// The slot list grows from empty, so each flag word starts at 0.
    pub(crate) fn created(
        resources: [Option<Tgi>; 2],
        footprints: [Option<&Footprint>; 2],
    ) -> Option<Self> {
        let [placement, slots] = footprints;
        let states = [
            placement.map_or_else(Vec::new, |resource| {
                resource.areas.iter().map(|area| area.flags).collect()
            }),
            slots.map_or_else(Vec::new, |resource| vec![0; resource.slots.len()]),
        ];
        Self::new(
            SavedFootprint {
                registered: true,
                angle: None,
                resources,
                states,
            },
            footprints,
        )
    }

    /// Sets or clears the enabled bit of every area with the name.
    ///
    /// The slot list is searched only when no placement area has the name.
    /// Returns whether a flag word changed.
    pub(crate) fn enable(&mut self, name: u32, enable: bool) -> bool {
        let Some(list) = self
            .lists
            .iter_mut()
            .find(|list| list.names.contains(&name))
        else {
            return false;
        };
        let mut changed = false;
        for (state, &area) in list.states.iter_mut().zip(&list.names) {
            if area != name {
                continue;
            }
            let previous = *state;
            if enable {
                *state |= AREA_ENABLED;
            } else {
                *state &= !AREA_ENABLED;
            }
            changed |= *state != previous;
        }
        changed
    }

    /// Reports the enabled bit of the first area with the name.
    pub(crate) fn is_enabled(&self, name: u32) -> bool {
        self.lists.iter().find_map(|list| {
            let index = list.names.iter().position(|&area| area == name)?;
            Some(list.states[index] & AREA_ENABLED != 0)
        }) == Some(true)
    }

    /// Whether the flags of an area are not the authored ones.
    #[cfg(native_stubs)]
    pub(crate) fn is_switched(&self) -> bool {
        self.lists.iter().any(|list| list.states != list.authored)
    }

    /// Restores the authored flags. Returns whether a flag word changed.
    pub(crate) fn reset(&mut self) -> bool {
        let mut changed = false;
        for list in &mut self.lists {
            changed |= list.states != list.authored;
            list.states.clone_from(&list.authored);
        }
        changed
    }

    /// The flags still equal those the saved routing shapes were built from.
    ///
    /// Never after [`Self::forget_saved_shapes`].
    pub(crate) fn matches_saved(&self) -> bool {
        let mut lists = self.lists.iter().zip(&self.saved);
        !self.outdated && lists.all(|(list, saved)| &list.states == saved)
    }

    /// The saved shapes of the object do not describe it, so none of them may
    /// come back.
    #[cfg(native_stubs)]
    pub(crate) fn forget_saved_shapes(&mut self) {
        self.outdated = true;
    }

    #[cfg(native_stubs)]
    pub(crate) fn is_outdated(&self) -> bool {
        self.outdated
    }

    /// Object-local outlines of enabled routing placement areas, from the
    /// saved flags or from the current ones.
    pub(crate) fn routing_outlines(&self, saved: bool) -> Vec<&[[f32; 2]]> {
        self.routing_areas(saved).collect()
    }

    /// Every area point in object-local XZ, whatever the flags are.
    #[cfg(native_stubs)]
    pub(crate) fn area_points(&self) -> impl Iterator<Item = &[[f32; 2]]> {
        let shapes = self.lists.iter().flat_map(|list| &list.shapes);
        shapes.map(|shape| shape.points.as_slice())
    }

    /// Visit routing polygons without allocating a list for each point query.
    pub(crate) fn routing_areas(&self, saved: bool) -> impl Iterator<Item = &[[f32; 2]]> {
        let list = &self.lists[0];
        let states = if saved { &self.saved[0] } else { &list.states };
        const ROUTING: u32 = AREA_ROUTING | AREA_ENABLED;
        list.shapes
            .iter()
            .zip(states)
            .filter(|(_, &state)| state & ROUTING == ROUTING)
            .map(|(shape, _)| shape.points.as_slice())
    }

    /// The outlines of all areas for the floor `level`, enabled or not.
    #[cfg(native_stubs)]
    pub(crate) fn floor_outlines(&self, level: i8) -> Vec<&[[f32; 2]]> {
        let shapes = self.lists.iter().flat_map(|list| &list.shapes);
        shapes
            .filter(|shape| shape.level == level)
            .map(|shape| shape.points.as_slice())
            .collect()
    }

    /// An area was enabled since the save for a floor other than `levels`.
    /// The original then gives the owner a shape for that floor.
    #[cfg(native_stubs)]
    pub(crate) fn opens_floor_beyond(&self, levels: &[i8]) -> bool {
        const SHAPED: u32 = AREA_ROUTING | AREA_ENABLED;
        let mut lists = self.lists.iter().zip(&self.saved);
        lists.any(|(list, saved)| {
            let changes = list.states.iter().zip(saved);
            let shapes = list.shapes.iter().zip(changes);
            shapes
                .filter(|(shape, _)| !levels.contains(&shape.level))
                .any(|(_, (&now, &saved))| now & SHAPED == SHAPED && saved & SHAPED != SHAPED)
        })
    }

    /// The outlines that the original puts in the three groups of the owner's
    /// shape for the floor `level` above the object. The third one repeats
    /// what the slot areas add to the first.
    #[cfg(native_stubs)]
    pub(crate) fn shape_outlines(&self, saved: bool, level: i8) -> [Vec<&[[f32; 2]]>; 3] {
        const FIRST: u32 = AREA_ROUTING | AREA_ENABLED;
        const SECOND: u32 = AREA_SECOND_GROUP | AREA_ENABLED;
        let areas = |lists: std::ops::Range<usize>, mask, wanted| {
            let areas = lists.flat_map(|at| {
                let list = &self.lists[at];
                let states = if saved { &self.saved[at] } else { &list.states };
                list.shapes.iter().zip(states)
            });
            areas
                .filter(|(shape, &flags)| shape.level == level && flags & mask == wanted)
                .map(|(shape, _)| shape.points.as_slice())
                .collect()
        };
        [
            areas(0..2, FIRST | AREA_SECOND_GROUP, FIRST),
            areas(0..2, SECOND, SECOND),
            areas(1..2, FIRST | AREA_SECOND_GROUP, FIRST),
        ]
    }

    /// Floors above the object with an enabled routing area, for each of which
    /// the original builds a shape.
    #[cfg(native_stubs)]
    pub(crate) fn shape_levels(&self) -> Vec<i8> {
        const ROUTING: u32 = AREA_ROUTING | AREA_ENABLED;
        let lists = self.lists.iter();
        let mut levels: Vec<i8> = lists
            .flat_map(|list| list.shapes.iter().zip(&list.states))
            .filter(|(_, &flags)| flags & ROUTING == ROUTING)
            .map(|(shape, _)| shape.level)
            .collect();
        levels.sort_unstable();
        levels.dedup();
        levels
    }

    /// Only the primary placement list supplies hashes. Keep first occurrence
    /// order and distinguish a missing resource from one with zero areas.
    #[cfg(any(native_stubs, test))]
    pub(crate) fn primary_names(&self) -> Option<Vec<u32>> {
        if !self.primary_present {
            return None;
        }
        let mut names = Vec::new();
        for &name in &self.lists[0].names {
            if !names.contains(&name) {
                names.push(name)
            }
        }
        Some(names)
    }

    /// The names and the flags of the placement areas and of the slot areas.
    #[cfg(all(native_stubs, test))]
    pub(crate) fn named_flags(&self) -> [Vec<(u32, u32)>; 2] {
        [0, 1].map(|list| {
            let AreaList { names, states, .. } = &self.lists[list];
            names.iter().copied().zip(states.iter().copied()).collect()
        })
    }

    /// Named queries combine both lists in order, even when the
    /// corresponding flags are clear. An empty named polygon still counts.
    #[cfg(native_stubs)]
    pub(crate) fn named_areas(&self, name: u32) -> impl Iterator<Item = &AreaShape> {
        self.lists.iter().flat_map(move |list| {
            list.names
                .iter()
                .zip(&list.shapes)
                .filter(move |(&key, _)| key == name)
                .map(|(_, shape)| shape)
        })
    }

    /// The Sim fallback is used only when neither list contains an
    /// enabled placement area, regardless of registration or floor.
    #[cfg(native_stubs)]
    pub(crate) fn has_placement_area(&self) -> bool {
        const REQUIRED: u32 = AREA_ENABLED | 1;
        self.lists
            .iter()
            .any(|list| list.states.iter().any(|flags| flags & REQUIRED == REQUIRED))
    }

    /// Every enabled placement area in list order with its name, as the
    /// placement test visits them.
    #[cfg(native_stubs)]
    pub(crate) fn active_placement_shapes(&self) -> Vec<(u32, &AreaShape)> {
        const REQUIRED: u32 = AREA_ENABLED | 1;
        self.lists
            .iter()
            .flat_map(|list| list.names.iter().zip(&list.states).zip(&list.shapes))
            .filter(|((_, &flags), _)| flags & REQUIRED == REQUIRED)
            .map(|((&name, _), shape)| (name, shape))
            .collect()
    }

    /// Slope exemptions apply only when at least one active placement
    /// area exists and every such area has the requested surface flag.
    pub(crate) fn all_placement_surfaces(&self, mask: u32) -> bool {
        const ACTIVE_PLACEMENT: u32 = AREA_ENABLED | 1;
        let mut any = false;
        for list in &self.lists {
            for (&flags, shape) in list.states.iter().zip(&list.shapes) {
                if flags & ACTIVE_PLACEMENT == ACTIVE_PLACEMENT {
                    if shape.surface_attributes & mask == 0 {
                        return false;
                    }
                    any = true;
                }
            }
        }
        any
    }

    /// How far any of its areas gets from the owner, whatever their flags.
    #[cfg(native_stubs)]
    pub(crate) fn reach(&self) -> f32 {
        let shapes = self.lists.iter().flat_map(|list| &list.shapes);
        reach(shapes.map(|shape| shape.points.as_slice()))
    }

    /// Whether any active placement area has the requested surface flag.
    #[cfg(native_stubs)]
    pub(crate) fn any_placement_surface(&self, mask: u32) -> bool {
        self.active_placement_shapes()
            .iter()
            .any(|(_, shape)| shape.surface_attributes & mask != 0)
    }

    /// Removing a ground-level floor can expose terrain under any
    /// placement area. Upstairs, every enabled placement area at the
    /// affected offset must accept a surface other than the floor.
    #[cfg(native_stubs)]
    pub(crate) fn allows_floor_removal(&self, offset: Option<i32>) -> bool {
        const ACTIVE: u32 = AREA_ENABLED | 1;
        let mut any = false;
        for list in &self.lists {
            for (&flags, area) in list.states.iter().zip(&list.shapes) {
                if flags & ACTIVE != ACTIVE {
                    continue;
                }
                match offset {
                    None if area.surface_type & 0x21 != 0 => return true,
                    Some(level) if level == i32::from(area.level) => {
                        if area.surface_type & 0x60 == 0 {
                            return false;
                        }
                        any = true;
                    }
                    _ => {}
                }
            }
        }
        any
    }

    /// An intersection exemption on any active placement area applies
    /// to the owner's preliminary whole-tile check.
    #[cfg(native_stubs)]
    pub(crate) fn allows_tile_overlap(&self) -> bool {
        const ACTIVE_PLACEMENT: u32 = AREA_ENABLED | 1;
        self.lists.iter().any(|list| {
            list.shapes.iter().zip(&list.states).any(|(shape, flags)| {
                flags & ACTIVE_PLACEMENT == ACTIVE_PLACEMENT && shape.intersection & 4 != 0
            })
        })
    }

    /// Neighboring slots use all active placement polygons. Height is
    /// checked at the two origins before iterating either component.
    #[cfg(native_stubs)]
    pub(crate) fn slot_obstacles(&self) -> impl Iterator<Item = &AreaShape> {
        const ACTIVE: u32 = AREA_ENABLED | 1;
        self.lists.iter().flat_map(|list| {
            list.shapes
                .iter()
                .zip(&list.states)
                .filter_map(|(shape, flags)| {
                    (flags & ACTIVE == ACTIVE
                        && shape.intersection & 4 == 0
                        && !shape.points.is_empty())
                    .then_some(shape)
                })
        })
    }

    #[cfg(native_stubs)]
    pub(crate) fn placement_levels(&self, mask: u32) -> Vec<i8> {
        let mut out = Vec::new();
        for list in &self.lists {
            for (area, &flags) in list.shapes.iter().zip(&list.states) {
                if flags & mask == mask && !area.points.is_empty() && !out.contains(&area.level) {
                    out.push(area.level)
                }
            }
        }
        out
    }

    /// Outlines of both lists whose current flags share a bit with `mask`,
    /// with their level offsets.
    #[cfg(native_stubs)]
    pub(crate) fn outlines_with_any(&self, mask: u32) -> impl Iterator<Item = (&[[f32; 2]], i8)> {
        self.lists.iter().flat_map(move |list| {
            list.shapes
                .iter()
                .zip(&list.states)
                .filter(move |(_, &flags)| flags & mask != 0)
                .map(|(shape, _)| (shape.points.as_slice(), shape.level))
        })
    }

    /// Both lists are queried with all required bits in their current flags.
    /// The signed floor offset belongs to the area. Each outline comes with
    /// its intersection mask and whether the area only discourages placement.
    pub(crate) fn placement_outlines(
        &self,
        level_delta: i32,
        mask: u32,
    ) -> impl Iterator<Item = (&[[f32; 2]], u32, bool)> {
        self.lists.iter().flat_map(move |list| {
            list.shapes
                .iter()
                .zip(&list.states)
                .filter_map(move |(shape, &flags)| {
                    (!shape.points.is_empty()
                        && level_delta == i32::from(shape.level)
                        && flags & mask == mask)
                        .then_some((shape.points.as_slice(), shape.intersection, flags & 8 != 0))
                })
        })
    }
}

/// The distance of the farthest of these object-local points.
#[cfg(native_stubs)]
pub(crate) fn reach<'a>(outlines: impl Iterator<Item = &'a [[f32; 2]]>) -> f32 {
    let distances = outlines.flatten().map(|[x, z]| x.hypot(*z));
    distances.fold(0., f32::max)
}

/// Reads both FTPT resources, first from the saved world and then from the
/// player's packages, and joins them with the saved flags.
///
/// A resource found nowhere leaves its list empty, as in the original.
/// `Ok(None)` means the game generated the placement areas at run time.
#[cfg(native_stubs)]
pub(crate) fn load(saved: SavedFootprint) -> anyhow::Result<Option<FootprintState>> {
    load_from(&Files::default(), saved)
}

/// [`load`] with the resources already read for the same mounted save.
#[cfg(native_stubs)]
pub(crate) fn load_from(
    files: &Files,
    saved: SavedFootprint,
) -> anyhow::Result<Option<FootprintState>> {
    let [placement, slots] = files.read(saved.resources)?;
    Ok(FootprintState::new(
        saved,
        [placement.as_deref(), slots.as_deref()],
    ))
}

/// [`load_from`] for an object that no generator comes to, though its saved
/// words are those of generated areas. As their count is not that of the
/// resource, the game takes the areas of the resource with their own flags.
#[cfg(native_stubs)]
pub(crate) fn load_ungenerated(
    files: &Files,
    mut saved: SavedFootprint,
) -> anyhow::Result<Option<FootprintState>> {
    let [placement, _] = files.read([saved.resources[0], None])?;
    let areas = placement.iter().flat_map(|resource| &resource.areas);
    saved.states[0] = areas.map(|area| area.flags).collect();
    load_from(files, saved)
}

/// Builds the state of a component created with an object from its OBJK keys.
#[cfg(native_stubs)]
pub(crate) fn load_created(resources: [Option<Tgi>; 2]) -> anyhow::Result<Option<FootprintState>> {
    load_created_from(&Files::default(), resources)
}

/// [`load_created`] with the resources already read for the same mounted save.
#[cfg(native_stubs)]
pub(crate) fn load_created_from(
    files: &Files,
    resources: [Option<Tgi>; 2],
) -> anyhow::Result<Option<FootprintState>> {
    let [placement, slots] = files.read(resources)?;
    Ok(FootprintState::created(
        resources,
        [placement.as_deref(), slots.as_deref()],
    ))
}

#[cfg(native_stubs)]
pub(crate) fn read_resources(keys: [Option<Tgi>; 2]) -> anyhow::Result<[Option<Footprint>; 2]> {
    let mut loaded: [Option<Footprint>; 2] = Default::default();
    for (slot, key) in loaded.iter_mut().zip(keys) {
        if let Some(key) = key {
            *slot = read_resource(key)?;
        }
    }
    Ok(loaded)
}

#[cfg(native_stubs)]
fn read_resource(key: Tgi) -> anyhow::Result<Option<Footprint>> {
    use anyhow::{ensure, Context};

    ensure!(
        key.type_id == oh_formats::footprint::TYPE_ID,
        "footprint key {key} has the wrong type"
    );
    let decode = |bytes: &[u8]| {
        oh_formats::footprint::parse(bytes).with_context(|| format!("footprint {key}"))
    };
    crate::object_factory::saved_or_catalog(key)?
        .map(|bytes| decode(&bytes))
        .transpose()
}

/// Footprint resources by key, `None` for a key no package holds. A failed
/// read is not kept, so a later query tries again.
#[cfg(native_stubs)]
#[derive(Default)]
pub(crate) struct Files(RefCell<HashMap<Tgi, Option<Arc<Footprint>>>>);

#[cfg(native_stubs)]
impl Files {
    pub(crate) fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    fn read(&self, keys: [Option<Tgi>; 2]) -> anyhow::Result<[Option<Arc<Footprint>>; 2]> {
        let mut loaded: [Option<Arc<Footprint>>; 2] = Default::default();
        for (slot, key) in loaded.iter_mut().zip(keys) {
            let Some(key) = key else { continue };
            let known = self.0.borrow().get(&key).cloned();
            *slot = match known {
                Some(known) => known,
                None => {
                    let read = read_resource(key)?.map(Arc::new);
                    self.0.borrow_mut().insert(key, read.clone());
                    read
                }
            };
        }
        Ok(loaded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(name: u32, flags: u32) -> Area {
        Area {
            name,
            priority: 0,
            flags,
            points: Vec::new(),
            intersection: 0,
            surface_type: 0,
            extra_mask: None,
            surface_attributes: 0,
            level_offset: 0,
            height: None,
            bounds: [0.0; 4],
        }
    }

    fn resource(areas: Vec<Area>, slots: Vec<Area>) -> Footprint {
        Footprint {
            version: 6,
            areas,
            slots,
        }
    }

    fn saved(primary: Vec<u32>, secondary: Vec<u32>) -> SavedFootprint {
        SavedFootprint {
            registered: true,
            angle: None,
            resources: [None; 2],
            states: [primary, secondary],
        }
    }

    #[cfg(native_stubs)]
    #[test]
    fn removing_the_floor_needs_every_enabled_area_only_on_the_affected_upper_level() {
        let mut a = area(1, 5);
        a.surface_type = 0x40;
        let mut b = area(2, 5);
        b.surface_type = 1;
        let mut c = area(3, 5);
        c.level_offset = 1;
        c.surface_attributes = 0x60;
        let primary = resource(vec![a, b, c], vec![]);
        let mut state = FootprintState::created([None; 2], [Some(&primary), None]).unwrap();
        assert!(state.allows_floor_removal(None));
        assert!(!state.allows_floor_removal(Some(0)));
        assert!(!state.allows_floor_removal(Some(1)));
        assert!(state.enable(2, false));
        assert!(!state.allows_floor_removal(None));
        assert!(state.allows_floor_removal(Some(0)));
        assert!(!state.allows_floor_removal(Some(-1)));
    }

    #[cfg(native_stubs)]
    #[test]
    fn active_placement_shapes_list_only_enabled_placement_areas_with_their_masks() {
        let mut jig = area(0x0583_6EF7, 5);
        (jig.intersection, jig.surface_type) = (8, 0x40);
        let mut route = area(2, 6);
        route.surface_type = 3;
        let primary = resource(vec![jig, route, area(4, 1), area(3, 5)], vec![]);
        let mut state = FootprintState::created([None; 2], [Some(&primary), None]).unwrap();
        let masks = |state: &FootprintState| {
            state
                .active_placement_shapes()
                .into_iter()
                .map(|(name, a)| [name, a.intersection(), a.surface_type()])
                .collect::<Vec<_>>()
        };
        assert_eq!(masks(&state), [[0x0583_6EF7, 8, 0x40], [3, 0, 0]]);
        assert!(state.enable(0x0583_6EF7, false));
        assert_eq!(masks(&state), [[3, 0, 0]]);
        assert!(state.has_placement_area());
    }

    #[test]
    fn hashes_keep_the_primary_list_order_including_zero_and_disabled_areas() {
        let primary = resource(
            vec![area(10, 0), area(0, 1), area(10, 4), area(7, 0)],
            vec![],
        );
        let slots = resource(vec![], vec![area(99, 0)]);
        let make = |first: Option<&Footprint>| {
            FootprintState::created([None; 2], [first, Some(&slots)])
                .unwrap()
                .primary_names()
        };
        assert_eq!(make(Some(&primary)), Some(vec![10, 0, 7]));
        assert_eq!(make(Some(&slots)), Some(Vec::new()));
        assert_eq!(make(None), None);
    }
    #[test]
    fn placement_surface_checks_require_a_nonempty_set_of_current_areas() {
        let mut raised = area(1, 5);
        raised.surface_attributes = 0x24;
        let body = resource(vec![raised, area(2, 2)], vec![]);
        let slots = resource(vec![], vec![area(3, 5)]);
        let mut state =
            FootprintState::new(saved(vec![5, 6], vec![5]), [Some(&body), Some(&slots)]).unwrap();
        assert!(!state.all_placement_surfaces(4));
        state.enable(3, false);
        assert!(state.all_placement_surfaces(4));
        assert!(!state.all_placement_surfaces(8));
        state.enable(1, false);
        assert!(!state.all_placement_surfaces(4));
    }

    #[test]
    fn placement_outlines_use_both_lists_and_respect_signed_floors() {
        let mut outline = area(1, 5);
        outline.points = vec![[1., 2.], [2., 3.], [3., 1.]];
        outline.level_offset = -1;
        let mut slot = outline.clone();
        slot.level_offset = 1;
        slot.points.reverse();
        let body = resource(vec![outline.clone(), outline.clone(), area(3, 5)], vec![]);
        let rack = resource(vec![], vec![slot.clone()]);
        let mut state =
            FootprintState::new(saved(vec![5, 3, 5], vec![0x15]), [Some(&body), Some(&rack)])
                .unwrap();
        assert_eq!(
            state.placement_outlines(-1, 5).collect::<Vec<_>>(),
            [(outline.points.as_slice(), 0, false)]
        );
        assert_eq!(
            state.placement_outlines(1, 5).collect::<Vec<_>>(),
            [(slot.points.as_slice(), 0, false)]
        );
        assert_eq!(state.placement_outlines(0, 5).count(), 0);
        assert_eq!(state.placement_outlines(255, 5).count(), 0);
        state.enable(1, false);
        assert_eq!(state.placement_outlines(-1, 5).count(), 0);
        assert_eq!(state.placement_outlines(-1, 0x14).count(), 0);
        assert_eq!(state.placement_outlines(1, 0x14).count(), 1);
    }

    #[test]
    fn toggles_every_matching_placement_area_and_leaves_slots_alone() {
        let placement = resource(vec![area(1, 0x7), area(2, 0x3), area(1, 0x3)], vec![]);
        let slots = resource(vec![], vec![area(1, 0x4)]);
        let mut state = FootprintState::new(
            saved(vec![0x7, 0x3, 0x3], vec![0x4]),
            [Some(&placement), Some(&slots)],
        )
        .expect("matching lists");
        assert!(state.is_enabled(1));
        assert!(state.enable(1, false));
        assert_eq!(state.lists[0].states, [0x3, 0x3, 0x3]);
        assert_eq!(state.lists[1].states, [0x4]);
        assert!(!state.is_enabled(1));
        assert!(!state.enable(1, false));
        assert!(state.enable(1, true));
        assert_eq!(state.lists[0].states, [0x7, 0x3, 0x7]);
    }

    #[test]
    fn falls_back_to_slot_areas_and_reports_unknown_names_as_disabled() {
        let slots = resource(vec![], vec![area(9, 0x0)]);
        let mut state =
            FootprintState::new(saved(vec![], vec![0x4]), [None, Some(&slots)]).expect("lists");
        assert!(state.is_enabled(9));
        assert!(state.enable(9, false));
        assert!(!state.is_enabled(9));
        assert!(!state.enable(5, true));
        assert!(!state.is_enabled(5));
    }

    #[test]
    fn reset_restores_authored_flags_and_reports_a_change_once() {
        let placement = resource(vec![area(1, 0x6), area(2, 0x2)], vec![]);
        let mut state =
            FootprintState::new(saved(vec![0x2, 0x2], vec![]), [Some(&placement), None])
                .expect("lists");
        assert!(state.reset());
        assert_eq!(state.lists[0].states, [0x6, 0x2]);
        assert!(!state.reset());
        assert!(state.enable(1, false));
    }

    #[test]
    fn routing_outlines_follow_enabled_routing_areas() {
        let mut first = area(1, 0x6);
        first.points = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]];
        let mut second = area(2, 0x2);
        second.points = vec![[2.0, 2.0], [3.0, 2.0], [3.0, 3.0]];
        let mut third = area(3, 0x4);
        third.points = vec![[5.0, 5.0], [6.0, 5.0], [6.0, 6.0]];
        let placement = resource(vec![first, second, third], vec![]);
        let mut state =
            FootprintState::new(saved(vec![0x6, 0x2, 0x4], vec![]), [Some(&placement), None])
                .expect("lists");
        assert_eq!(
            state.routing_outlines(false),
            [&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]][..]]
        );
        assert!(state.enable(1, false));
        assert!(state.enable(2, true));
        assert_eq!(
            state.routing_outlines(false),
            [&[[2.0, 2.0], [3.0, 2.0], [3.0, 3.0]][..]]
        );
        assert!(!state.matches_saved());
        assert_eq!(state.routing_outlines(true).len(), 1);
        assert_eq!(state.routing_outlines(true)[0][0], [0.0, 0.0]);
        assert!(state.reset());
        assert!(state.matches_saved());
    }

    #[test]
    fn flags_of_another_length_belong_to_old_areas_or_to_generated_ones() {
        let placement = resource(vec![area(1, 0x6), area(2, 0x3)], vec![]);
        let slots = resource(vec![], vec![area(7, 0x4), area(8, 0x4)]);
        let states = |placed: Vec<u32>, slotted: Vec<u32>| {
            let resources = [Some(&placement), Some(&slots)];
            FootprintState::new(saved(placed, slotted), resources)
                .map(|state| state.lists.map(|list| list.states))
        };
        let words = |slotted: Vec<u32>| Some([vec![0x2, 0x7], slotted]);
        assert_eq!(states(vec![0x2, 0x7], vec![0x4]), words(vec![0x4, 0]));
        assert_eq!(states(vec![0x2, 0x7], vec![0x4; 3]), words(vec![0x4; 2]));
        let patched = Some([vec![0x6, 0x3], vec![0x4; 2]]);
        assert_eq!(states(vec![0x7; 3], vec![0x4; 2]), patched);
        assert_eq!(states(vec![], vec![0x4; 2]), patched);
        let stand_in = resource(vec![area(1, 0x6)], vec![]);
        let state = |placed| FootprintState::new(saved(placed, vec![]), [Some(&stand_in), None]);
        assert!(state(vec![0x6; 3]).is_none());
        assert!(state(vec![0x2]).is_some());
        assert!(FootprintState::new(saved(vec![], vec![]), [None, None]).is_some());
    }

    #[test]
    fn a_created_component_takes_authored_placement_flags_and_zero_slot_flags() {
        let placement = resource(vec![area(1, 0x6), area(2, 0x2)], vec![]);
        let slots = resource(vec![], vec![area(7, 0x4)]);
        let mut state =
            FootprintState::created([None, None], [Some(&placement), Some(&slots)]).expect("lists");
        assert_eq!(state.lists[0].states, [0x6, 0x2]);
        assert_eq!(state.lists[1].states, [0]);
        assert!(state.is_enabled(1) && !state.is_enabled(7));
        assert!(!state.clone().enable(2, false));
        // A reset gives the slot area its authored flag.
        assert!(state.clone().reset());
        assert!(state.enable(1, false));
        assert!(FootprintState::created([None, None], [None, None])
            .is_some_and(|mut state| !state.reset()));
    }

    #[test]
    fn a_list_without_its_resource_is_empty_and_ignores_its_saved_flags() {
        let slots = resource(vec![], vec![area(7, 0x4)]);
        let mut state = FootprintState::new(saved(vec![0x6, 0x2], vec![0x4]), [None, Some(&slots)])
            .expect("lists");
        assert!(state.matches_saved());
        assert!(state.routing_outlines(true).is_empty());
        assert!(!state.enable(1, false));
        assert!(!state.is_enabled(1));
        assert!(state.enable(7, false));
        assert!(!state.matches_saved());
        assert!(state.reset());
        assert!(state.matches_saved());
    }
}
