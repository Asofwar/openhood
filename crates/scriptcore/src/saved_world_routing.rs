//! Routing resources inherited by an active saved world from its installed world.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot_routing, types, world_bounds, world_heightmap, world_routing};

use crate::save_slot::IndexedSaveSlot;

mod blocker;
mod shape_spaces;
mod stairs;
mod walk;
use shape_spaces::LotShapeSpaces;

pub(crate) struct SavedWorldRouting {
    pub(crate) graph: world_routing::Graph,
    pub(crate) bounds: world_bounds::WorldBounds,
    pub(crate) heightmap: world_heightmap::WorldHeightmap,
    pub(crate) lots: Vec<lot_routing::LotPlacement>,
    portals: HashMap<u64, Vec<lot_routing::PortalCost>>,
    shape_spaces: HashMap<u64, LotShapeSpaces>,
    stairs: HashMap<(u64, u64), oh_formats::lot::ModularStairPlacement>,
    /// Owners whose footprint flags differ from those their saved shapes were built from.
    stale_shapes: HashSet<u64>,
}

impl SavedWorldRouting {
    /// Records whether the owner's saved object shapes still describe its footprint.
    pub(crate) fn set_shapes_current(&mut self, owner: u64, current: bool) {
        if current {
            self.stale_shapes.remove(&owner);
        } else {
            self.stale_shapes.insert(owner);
        }
    }

    pub(super) fn confirms_placement_level(&self, lot: u64, owner: u64, level: i32) -> bool {
        self.shape_spaces
            .get(&lot)
            .is_some_and(|space| space.confirms_placement_level(owner, level))
    }

    pub(super) fn modular_stair(
        &self,
        lot: u64,
        owner: u64,
    ) -> Option<&oh_formats::lot::ModularStairPlacement> {
        self.stairs.get(&(lot, owner))
    }

    pub(super) fn portals_for_owner(
        &self,
        lot: u64,
        owner: u64,
    ) -> impl Iterator<Item = &lot_routing::PortalCost> {
        self.portals
            .get(&lot)
            .into_iter()
            .flatten()
            .filter(move |portal| portal.owner == owner)
    }

    pub(super) fn stair_portals_unchanged(&self, lot: u64, owner: u64) -> bool {
        self.modular_stair(lot, owner)
            .is_some_and(|stair| stairs::unchanged(stair, self.portals_for_owner(lot, owner)))
    }

    pub(super) fn update_saved_footprint_lock(
        &mut self,
        lot: u64,
        owner: u64,
        created: bool,
    ) -> bool {
        self.shape_spaces
            .get_mut(&lot)
            .is_some_and(|spaces| spaces.update_lock(owner, created))
    }

    pub(super) fn set_portal_cost(&mut self, lot: u64, owner: u64, cost: f32) -> bool {
        let Some(portals) = self.portals.get_mut(&lot) else {
            return false;
        };
        let mut changed = false;
        for portal in portals.iter_mut().filter(|portal| portal.owner == owner) {
            portal.cost = cost;
            changed = true;
        }
        changed
    }

    pub(super) fn remove_portals(&mut self, lot: u64, owner: u64) -> bool {
        let Some(portals) = self.portals.get_mut(&lot) else {
            return false;
        };
        let before = portals.len();
        let mut index = 0;
        while index < portals.len() {
            if portals[index].owner == owner {
                portals.swap_remove(index);
            } else {
                index += 1;
            }
        }
        portals.len() != before
    }

    pub(super) fn plan_walk(
        &self,
        start: [f32; 3],
        goal: &oh_formats::save_native::route::RouteGoal,
    ) -> Option<walk::WalkPlan> {
        walk::plan(self, start, goal)
    }

    pub(crate) fn open(slot: &IndexedSaveSlot) -> Result<Self> {
        let installed = slot.installed_base()?;
        let load = |type_id| resource(slot.active_world(), installed, type_id);
        let graph = world_routing::parse(&load(world_routing::TYPE_ID)?)?;
        let bounds = world_bounds::parse(&load(world_bounds::TYPE_ID)?)?;
        let heightmap = world_heightmap::WorldHeightmap::parse(&load(world_heightmap::TYPE_ID)?)?;
        ensure!(
            graph.dimensions.map(|tiles| tiles as usize * 32) == bounds.dimensions()
                && heightmap.dimensions() == bounds.dimensions().map(|size| size + 1)
                && heightmap.spacing() == 1.0,
            "unsupported alignment of saved world routing resources"
        );
        let saved = slot.active_world();
        let mut lot_ids: HashSet<_> = saved
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == types::LDES)
            .map(|entry| entry.tgi.instance)
            .collect();
        let mut lots = Vec::with_capacity(lot_ids.len());
        let mut portals = HashMap::with_capacity(lot_ids.len());
        let mut shape_spaces = HashMap::with_capacity(lot_ids.len());
        for entry in saved
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == types::LOT_LOCATION)
        {
            let bytes = saved.read(entry)?;
            let routing = lot_routing::parse(&bytes)
                .with_context(|| format!("read saved lot routing {}", entry.tgi))?;
            let lot = routing.placement();
            ensure!(
                lot.id() == entry.tgi.instance && lot_ids.remove(&lot.id()),
                "unexpected or duplicate routing lot {}",
                entry.tgi
            );
            lots.push(lot);
            match LotShapeSpaces::read(&routing) {
                Ok(spaces) => {
                    shape_spaces.insert(lot.id(), spaces);
                }
                Err(error) => eprintln!(
                    "Saved lot {} routing shapes unavailable: {error:#}",
                    entry.tgi
                ),
            }
            portals.insert(
                lot.id(),
                routing
                    .portal_costs()
                    .with_context(|| format!("read saved portals {}", entry.tgi))?,
            );
        }
        ensure!(
            lot_ids.is_empty(),
            "saved lots are missing routing locations"
        );
        Ok(Self {
            stairs: stairs::read(saved),
            graph,
            bounds,
            heightmap,
            lots,
            portals,
            shape_spaces,
            stale_shapes: HashSet::new(),
        })
    }
}

fn resource<'a>(saved: &'a Package, installed: &'a Package, type_id: u32) -> Result<Cow<'a, [u8]>> {
    let key = Tgi {
        type_id,
        group: 0,
        instance: 1,
    };
    for package in [saved, installed] {
        let mut entries = package.entries().iter().filter(|entry| entry.tgi == key);
        if let Some(entry) = entries.next() {
            ensure!(entries.next().is_none(), "duplicate routing resource {key}");
            return package.read(entry).with_context(|| format!("read {key}"));
        }
    }
    anyhow::bail!("missing routing resource {key}")
}
