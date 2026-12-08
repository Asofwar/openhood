use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use oh_assets::{AssetRef, AssetServer, AssetState, Handle, LoadedAsset};
use oh_dbpf::Tgi;
use oh_vfs::Vfs;
use oh_world::{
    lot::LotSpec,
    neighborhood::{CellCoord, LotPlacement, Neighborhood},
};
use serde::{Deserialize, Serialize};

/// The reproducible Cedar Landing town plan and authored lot sources.
pub mod demo;
/// GPU geometry for the current neighborhood working set.
pub mod render;

/// Camera radius in cells, number of concurrent decodes, and resident CPU byte limit.
#[derive(Clone, Copy)]
pub struct StreamSettings {
    pub radius: u8,
    pub workers: usize,
    pub budget_bytes: usize,
}

/// A cell's validated lot data and stable identities.
pub struct LoadedCell {
    pub lots: Vec<LoadedLot>,
}

/// One lot ready for rendering or activation.
pub struct LoadedLot {
    pub placement: LotPlacement,
    pub spec: LotSpec,
}

/// Current demand and decoded payload size for the camera neighborhood.
#[derive(Clone, Copy, Debug, Default)]
pub struct StreamMetrics {
    pub requested_cells: usize,
    pub ready_cells: usize,
    pub failed_cells: usize,
    pub pending_decodes: usize,
    pub resident_bytes: usize,
    pub budget_bytes: usize,
}

struct CellRequest {
    handle: Handle<LoadedCell>,
    distance: f32,
    visible_since: Option<Instant>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LotOverride {
    id: u32,
    source: String,
    lot: LotSpec,
}

/// Requests camera-visible cells and pins any remote cells with active lots.
pub struct CityStream {
    neighborhood: Arc<Neighborhood>,
    storage: PathBuf,
    settings: StreamSettings,
    assets: AssetServer,
    requests: BTreeMap<CellCoord, CellRequest>,
    revisions: BTreeMap<CellCoord, u32>,
}

impl CityStream {
    /// Creates a bounded worker pool with an authored source and a local edit directory.
    pub fn new(
        neighborhood: Neighborhood,
        storage: &Path,
        settings: StreamSettings,
        source: impl Fn(&LotPlacement) -> Result<LotSpec> + Send + Sync + 'static,
    ) -> Result<Self> {
        ensure!(
            settings.budget_bytes > 0,
            "city cell budget must be positive"
        );
        let neighborhood = Arc::new(neighborhood);
        let storage = storage.to_path_buf();
        let mut assets = AssetServer::with_resident_limit(
            Vfs::new(Vec::new())?,
            settings.workers,
            settings.budget_bytes,
        )?;
        let metadata = neighborhood.clone();
        let revisions = storage.clone();
        assets.register(move |_, key| {
            let coord = [(key.instance >> 32) as i32, key.instance as i32];
            let cell = metadata.cell(coord).context("unknown cell address")?;
            let mut lots = Vec::with_capacity(cell.lots.len());
            for placement in &cell.lots {
                let path = override_path(&revisions, placement.id);
                let spec = match oh_save::read::<LotOverride>(&path) {
                    Ok(snapshot) => {
                        ensure!(
                            snapshot.id == placement.id && snapshot.source == placement.source,
                            "edit does not match lot {}",
                            placement.id
                        );
                        snapshot.lot
                    }
                    Err(oh_save::Error::Io(error)) if error.kind() == ErrorKind::NotFound => {
                        source(placement).with_context(|| format!("load lot {}", placement.id))?
                    }
                    Err(error) => {
                        return Err(error)
                            .with_context(|| format!("load lot edit {}", placement.id))
                    }
                };
                spec.validate()
                    .with_context(|| format!("invalid lot {}", placement.id))?;
                lots.push(LoadedLot {
                    placement: placement.clone(),
                    spec,
                });
            }
            validate_bounds(
                metadata.cell_size(),
                lots.iter().map(|lot| (&lot.placement, &lot.spec)),
            )?;
            let bytes = std::mem::size_of::<LoadedCell>()
                + vec_bytes(&lots)
                + lots
                    .iter()
                    .map(|lot| lot.placement.source.capacity() + lot_bytes(&lot.spec))
                    .sum::<usize>();
            Ok(LoadedAsset::new(LoadedCell { lots }, bytes))
        })?;
        Ok(Self {
            neighborhood,
            storage,
            settings,
            assets,
            requests: BTreeMap::new(),
            revisions: BTreeMap::new(),
        })
    }

    /// Returns the stable neighborhood index, including currently unloaded lots.
    pub fn neighborhood(&self) -> &Neighborhood {
        &self.neighborhood
    }

    /// Updates camera demand and the set of lot IDs hosting active simulation.
    pub fn update(&mut self, camera: [f64; 2], active_lots: &[u32]) -> Result<()> {
        let visible = self.neighborhood.nearby(camera, self.settings.radius);
        let visible_set: BTreeSet<_> = visible.iter().copied().collect();
        let active: BTreeSet<_> = active_lots
            .iter()
            .map(|&lot| {
                self.neighborhood
                    .lot(lot)
                    .map(|(cell, _)| cell)
                    .with_context(|| format!("unknown active lot {lot}"))
            })
            .collect::<Result<_>>()?;
        let stale: Vec<_> = self
            .requests
            .keys()
            .copied()
            .filter(|coord| !visible_set.contains(coord) && !active.contains(coord))
            .collect();
        for coord in stale {
            self.release(coord);
        }

        let now = Instant::now();
        for coord in active
            .iter()
            .copied()
            .chain(visible.into_iter().filter(|coord| !active.contains(coord)))
        {
            let distance = if active.contains(&coord) {
                0.
            } else {
                let half = f64::from(self.neighborhood.cell_size()) / 2.;
                let [left, top] = self.neighborhood.cell_origin(coord);
                (left + half - camera[0]).hypot(top + half - camera[1]) as f32
            };
            let key = cell_key(
                coord,
                self.revisions.get(&coord).copied().unwrap_or_default(),
            );
            let visible = visible_set.contains(&coord);
            let request = self.requests.entry(coord).or_insert_with(|| CellRequest {
                handle: self.assets.load_at_distance(key, distance),
                distance,
                visible_since: None,
            });
            if distance < request.distance && matches!(request.handle.state(), AssetState::Loading)
            {
                request.handle = self.assets.load_at_distance(key, distance);
                request.distance = distance;
            }
            if visible {
                request.visible_since.get_or_insert(now);
            } else {
                request.visible_since = None;
            }
        }
        Ok(())
    }

    /// Returns a lease on the current decoded data, when ready and requested.
    pub fn ready(&self, coord: CellCoord) -> Option<AssetRef<LoadedCell>> {
        match self.requests.get(&coord)?.handle.state() {
            AssetState::Ready(cell) => Some(cell),
            _ => None,
        }
    }

    /// Lists the currently requested cells, including those still loading.
    pub fn requested(&self) -> impl Iterator<Item = CellCoord> + '_ {
        self.requests.keys().copied()
    }

    /// Returns the revision of a cell's persisted edits since this stream opened.
    pub fn revision(&self, coord: CellCoord) -> u32 {
        self.revisions.get(&coord).copied().unwrap_or_default()
    }

    /// Removes an errored request so an updated demand can retry it.
    pub fn retry(&mut self, coord: CellCoord) {
        if self.failure(coord).is_some() {
            self.release(coord);
        }
    }

    /// Returns the current storage, validation, or admission failure for a cell.
    pub fn failure(&self, coord: CellCoord) -> Option<Arc<str>> {
        match self.requests.get(&coord)?.handle.state() {
            AssetState::Failed(error) => Some(error),
            _ => None,
        }
    }

    /// Measures elapsed time since this cell entered the camera's current working set.
    pub fn visible_wait(&self, coord: CellCoord) -> Option<Duration> {
        Some(self.requests.get(&coord)?.visible_since?.elapsed())
    }

    /// Returns current counts and cache occupancy.
    pub fn metrics(&self) -> StreamMetrics {
        let assets = self.assets.metrics();
        let mut metrics = StreamMetrics {
            requested_cells: self.requests.len(),
            pending_decodes: assets.pending,
            resident_bytes: assets.resident_bytes,
            budget_bytes: assets.budget_bytes,
            ..StreamMetrics::default()
        };
        for request in self.requests.values() {
            match request.handle.state() {
                AssetState::Loading => {}
                AssetState::Ready(_) => metrics.ready_cells += 1,
                AssetState::Failed(_) => metrics.failed_cells += 1,
            }
        }
        metrics
    }

    /// Persists a valid edit atomically and invalidates the old cell revision.
    pub fn save_lot(&mut self, id: u32, lot: LotSpec) -> Result<()> {
        let (coord, placement) = self.neighborhood.lot(id).context("unknown lot")?;
        let current = self.ready(coord).context("lot cell is not ready")?;
        lot.validate()?;
        validate_bounds(
            self.neighborhood.cell_size(),
            current.lots.iter().map(|entry| {
                (
                    &entry.placement,
                    if entry.placement.id == id {
                        &lot
                    } else {
                        &entry.spec
                    },
                )
            }),
        )?;
        let revision = self
            .revisions
            .get(&coord)
            .copied()
            .unwrap_or_default()
            .checked_add(1)
            .context("cell revisions exhausted")?;
        let snapshot = LotOverride {
            id,
            source: placement.source.clone(),
            lot,
        };
        std::fs::create_dir_all(&self.storage)?;
        oh_save::write(&override_path(&self.storage, id), &snapshot)?;
        drop(current);
        self.release(coord);
        self.revisions.insert(coord, revision);
        Ok(())
    }

    fn release(&mut self, coord: CellCoord) {
        if let Some(request) = self.requests.remove(&coord) {
            request.handle.discard();
        }
    }
}

fn cell_key([x, z]: CellCoord, revision: u32) -> Tgi {
    Tgi {
        type_id: 0,
        group: revision,
        instance: (u64::from(x as u32) << 32) | u64::from(z as u32),
    }
}

fn override_path(directory: &Path, lot: u32) -> PathBuf {
    directory.join(format!("lot-{lot}.ohs"))
}

fn validate_bounds<'a>(
    cell_size: u32,
    lots: impl Iterator<Item = (&'a LotPlacement, &'a LotSpec)>,
) -> Result<()> {
    let mut bounds = Vec::<([f64; 2], [f64; 2], u32)>::new();
    for (placement, lot) in lots {
        let origin = placement.offset.map(f64::from);
        let end = std::array::from_fn(|axis| {
            origin[axis] + f64::from(lot.size[axis]) * f64::from(lot.cell_size)
        });
        ensure!(
            end.iter().all(|&limit| limit <= f64::from(cell_size)),
            "lot {} extends outside its cell",
            placement.id
        );
        for &(left, right, other) in &bounds {
            ensure!(
                (0..2).any(|axis| end[axis] <= left[axis] || right[axis] <= origin[axis]),
                "lots {} and {other} overlap",
                placement.id
            );
        }
        bounds.push((origin, end, placement.id));
    }
    Ok(())
}

fn vec_bytes<T>(values: &Vec<T>) -> usize {
    values.capacity() * std::mem::size_of::<T>()
}

fn lot_bytes(spec: &LotSpec) -> usize {
    vec_bytes(&spec.terrain.heights)
        + vec_bytes(&spec.terrain.layers)
        + spec
            .terrain
            .layers
            .iter()
            .map(|layer| vec_bytes(&layer.coverage))
            .sum::<usize>()
        + vec_bytes(&spec.materials)
        + vec_bytes(&spec.levels)
        + vec_bytes(&spec.rooms)
        + vec_bytes(&spec.walls)
        + spec
            .walls
            .iter()
            .map(|wall| vec_bytes(&wall.openings))
            .sum::<usize>()
        + vec_bytes(&spec.floors)
        + vec_bytes(&spec.roofs)
        + vec_bytes(&spec.objects)
}
