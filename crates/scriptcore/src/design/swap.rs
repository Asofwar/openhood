//! Independent design transfers. The editor can keep composing while one
//! or more swaps are waiting for their material pass.

use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
};

use super::{
    managed_key_bytes,
    materials::{self, Material},
    native::rooms::design as geometry,
    programs::Programs,
    world,
};

mod finishes;
#[cfg(test)]
pub(crate) use finishes::lay_floor;
pub(super) use finishes::{applied, saved, texture};
pub(crate) use finishes::{
    blueprint_paint, changed as finishes_moved, first_designs, floor_finish, floor_paint,
    floor_product, has_floor_changes, lift_tiles, paint, pick, preset, wall_product, FinishChange,
    Paint,
};
pub(crate) use finishes::{finish_key, has_finish, snapshot};

#[derive(Clone, Copy)]
enum Destination {
    Object(u64),
    Construction(u32, [u8; 12]),
}

#[derive(Default)]
enum Build {
    #[default]
    Empty,
    Waiting {
        xml: Vec<u16>,
        programs: Programs,
        subsort: u32,
    },
    Finished(Option<Arc<Material>>),
}

#[derive(Default)]
struct Swap {
    source: Option<Destination>,
    flood: bool,
    disabled: bool,
    deferred: Vec<FinishChange>,
    recipes: Programs,
    build: Build,
}

impl Swap {
    fn set_source(&mut self, destination: Destination) {
        self.source = Some(destination);
        self.build = Build::Empty;
    }

    fn start(&mut self, xml: Vec<u16>) -> bool {
        let Some(source) = self.source else {
            return false;
        };
        if self.recipes.channels.is_empty() {
            return false;
        }
        self.build = Build::Waiting {
            xml,
            programs: self.recipes.clone(),
            subsort: 0,
        };
        // The construction service supplies the style directly for these
        // classes. Ordinary scene surfaces finish on the next material pass.
        if matches!(source, Destination::Construction(4..=6 | 9, _)) {
            self.complete();
        }
        true
    }

    fn complete(&mut self) {
        if !matches!(self.build, Build::Waiting { .. }) {
            return;
        }
        let Build::Waiting {
            xml,
            programs,
            subsort,
        } = std::mem::take(&mut self.build)
        else {
            return;
        };
        self.build = Build::Finished(programs.build().and_then(|textures| {
            let mut design = Material::new(xml, &programs, &textures)?;
            design.subsort = subsort;
            Some(Arc::new(design))
        }));
    }

    fn disable(&mut self, value: bool) -> Vec<FinishChange> {
        if std::mem::replace(&mut self.disabled, value) && !value {
            std::mem::take(&mut self.deferred)
        } else {
            Vec::new()
        }
    }
}

#[derive(Default)]
struct Handles {
    active: BTreeMap<u32, Swap>,
    retired: Vec<Swap>,
}

static HANDLES: LazyLock<Mutex<Handles>> = LazyLock::new(Default::default);

fn handles() -> MutexGuard<'static, Handles> {
    HANDLES.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn reset() {
    *handles() = Handles::default();
    finishes::reset();
}

pub(crate) fn create() -> u32 {
    let Some(handle) = crate::catalog_products::next_design_handle() else {
        return 0;
    };
    handles().active.insert(handle, Swap::default());
    handle
}

pub(crate) fn release(handle: u32) {
    let mut table = handles();
    if let Some(entry) = table.active.remove(&handle) {
        table.retired.push(entry);
    }
}

pub(crate) fn flood(handle: u32, value: bool) -> bool {
    let mut table = handles();
    let Some(swap) = table.active.get_mut(&handle) else {
        return false;
    };
    swap.flood = value;
    true
}

pub(crate) fn disable(handle: u32, value: bool) {
    let changes = {
        let mut table = handles();
        let Some(swap) = table.active.get_mut(&handle) else {
            return;
        };
        swap.disable(value)
    };
    for change in changes {
        crate::user_tools::submit_finish(change, 0.);
    }
}

pub(crate) fn subsort(handle: u32, value: u32) {
    let mut table = handles();
    let Some(swap) = table.active.get_mut(&handle) else {
        return;
    };
    if !matches!(swap.source, Some(Destination::Construction(..))) {
        return;
    }
    match &mut swap.build {
        Build::Waiting { subsort, .. } => *subsort = value,
        Build::Finished(Some(design)) => {
            let design = Arc::make_mut(design);
            design.subsort = value;
            materials::set_material_subsort(design.key, value);
        }
        _ => (),
    }
}

fn select(handle: u32, destination: Destination) -> bool {
    let mut table = handles();
    let Some(swap) = table.active.get_mut(&handle) else {
        return false;
    };
    swap.set_source(destination);
    true
}

pub(crate) fn set_object(handle: u32, guid: u64) -> bool {
    if !handles().active.contains_key(&handle) || !world::has_model(guid) {
        return false;
    }
    select(handle, Destination::Object(guid))
}

pub(crate) fn set_build_buy(handle: u32, kind: u32, point: [u8; 12]) -> bool {
    if !handles().active.contains_key(&handle) || geometry::source(kind, point, false).is_none() {
        return false;
    }
    select(handle, Destination::Construction(kind, point))
}

pub(crate) fn clear(handle: u32) {
    if let Some(swap) = handles().active.get_mut(&handle) {
        swap.recipes = Programs::default();
    }
}

pub(crate) fn pattern_key(handle: u32, id: u32) -> [u8; 16] {
    managed_key_bytes(
        handles()
            .active
            .get_mut(&handle)
            .and_then(|swap| swap.recipes.reserve(id)),
    )
}

pub(crate) fn set_program(handle: u32, id: u32, data: &[u8], fabric: bool) -> bool {
    let mut table = handles();
    let Some(swap) = table.active.get_mut(&handle) else {
        return false;
    };
    if fabric {
        swap.recipes.pattern(id, data)
    } else {
        swap.recipes.channel(id, data)
    }
}

pub(crate) fn start(handle: u32, xml: Option<Vec<u16>>) -> bool {
    let Some(xml) = xml else {
        return false;
    };
    handles()
        .active
        .get_mut(&handle)
        .is_some_and(|swap| swap.start(xml))
}

pub(crate) fn built(handle: u32) -> bool {
    handles()
        .active
        .get(&handle)
        .map_or(true, |swap| matches!(swap.build, Build::Finished(_)))
}

pub(super) fn advance() {
    let mut table = handles();
    table.retired.clear();
    for swap in table.active.values_mut() {
        swap.complete();
    }
}

pub(crate) fn apply(handle: u32) {
    let (destination, flood, material) = {
        let table = handles();
        let Some(swap) = table.active.get(&handle) else {
            return;
        };
        let (Some(source), Build::Finished(Some(design))) = (swap.source, &swap.build) else {
            return;
        };
        (source, swap.flood, design.clone())
    };
    match destination {
        Destination::Object(guid) => {
            materials::apply_object(guid, (*material).clone());
        }
        Destination::Construction(kind, point) => {
            let Some(source) = geometry::source(kind, point, flood) else {
                return;
            };
            let Some(change) = finishes::commit(source, None, Some(material)) else {
                return;
            };
            {
                let mut table = handles();
                if let Some(swap) = table.active.get_mut(&handle).filter(|s| s.disabled) {
                    if let Some(last) = swap
                        .deferred
                        .last_mut()
                        .filter(|last| last.same_operation(&change))
                    {
                        last.extend(change);
                    } else {
                        swap.deferred.push(change);
                    }
                    return;
                }
            }
            crate::user_tools::submit_finish(change, 0.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_handles_are_complete_but_never_usable() {
        assert!(built(0));
        assert!(!flood(0, true));
        assert!(!set_program(0, 1, &[], false));
        assert_eq!(pattern_key(0, 1), [0; 16]);
        assert!(!start(0, Some(Vec::new())));
    }

    #[test]
    fn new_swaps_own_no_source_or_pending_programs() {
        let mut swap = Swap::default();
        assert!(!swap.start(vec![1]));
        swap.set_source(Destination::Object(42));
        assert!(!swap.start(vec![2]));
        assert!(matches!(swap.build, Build::Empty));
        assert!(swap.disable(true).is_empty());
        assert!(swap.disabled);
        assert!(swap.disable(false).is_empty());
        assert!(!swap.disabled);
    }
}
