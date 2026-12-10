//! Routing resources inherited by an active saved world from its installed world.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot_routing, types, world_bounds, world_heightmap, world_routing};

use crate::{save_slot::IndexedSaveSlot, world_load};

mod walk;

pub(crate) struct SavedWorldRouting {
    pub(crate) graph: world_routing::Graph,
    pub(crate) bounds: world_bounds::WorldBounds,
    pub(crate) heightmap: world_heightmap::WorldHeightmap,
    pub(crate) lots: Vec<lot_routing::LotPlacement>,
    portals: HashMap<u64, Vec<lot_routing::PortalCost>>,
}

impl SavedWorldRouting {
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

    pub(super) fn plan_walk(
        &self,
        start: [f32; 3],
        goal: &oh_formats::save_native::route::RouteGoal,
    ) -> Option<walk::WalkPlan> {
        walk::plan(self, start, goal)
    }

    pub(crate) fn open(slot: &IndexedSaveSlot) -> Result<Self> {
        let installed = world_load::open_saved_world_base(slot)?;
        let load = |type_id| resource(slot.active_world(), &installed, type_id);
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
            graph,
            bounds,
            heightmap,
            lots,
            portals,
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
