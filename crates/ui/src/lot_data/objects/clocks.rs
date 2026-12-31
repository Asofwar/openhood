//! Per-instance animation bindings for saved lot placements.
use std::{collections::BTreeMap, sync::Arc};

use anyhow::{ensure, Context, Result};
use glam::Mat4;
use oh_anim::ObjectSkin;
use oh_dbpf::Tgi;
use oh_formats::{rcol, rig, types};
use oh_render::preview::Influence;
use oh_vfs::Vfs;

use crate::viewer_data::ColorLod;

/// Local bone rotations sampled from one saved object's live clock controller.
#[derive(Clone, Debug)]
pub struct ClockPose {
    pub guid: u64,
    pub rig: Tgi,
    pub rotations: Vec<(u32, [f32; 4])>,
    pub translations: Vec<(u32, [f32; 3])>,
}

pub(super) struct PosedClock {
    pub(super) guid: u64,
    pub(super) rig: Tgi,
    pub(super) skin: Arc<ObjectSkin>,
    pub(super) palette: Vec<Mat4>,
}

impl PosedClock {
    pub(super) fn weights(&self) -> Result<Vec<Influence>> {
        self.skin
            .influences()
            .iter()
            .map(|&(joints, weights)| Influence::new(joints, weights, self.palette.len()))
            .collect()
    }
}

/// `None` for a model that cannot follow the rig. It is drawn at rest.
type Binding = Option<Arc<ObjectSkin>>;

#[derive(Clone, Default)]
pub(super) struct ClockBindings {
    by_guid: BTreeMap<u64, ClockPose>,
    by_lod: BTreeMap<(Tgi, Tgi, u32, Tgi), Binding>,
}

impl ClockBindings {
    pub(super) fn set(&mut self, poses: &[ClockPose]) {
        self.by_guid.clear();
        self.by_guid
            .extend(poses.iter().map(|pose| (pose.guid, pose.clone())));
        self.by_lod
            .retain(|key, _| self.by_guid.values().any(|pose| pose.rig == key.3));
    }

    pub(super) fn pose(
        &mut self,
        vfs: &Vfs,
        lod: &ColorLod,
        guid: Option<u64>,
    ) -> Result<Option<PosedClock>, Arc<str>> {
        let Some(pose) = guid.and_then(|id| self.by_guid.get(&id)) else {
            return Ok(None);
        };
        let key = (lod.source, lod.key, lod.id, pose.rig);
        let skin = self
            .by_lod
            .entry(key)
            .or_insert_with(|| {
                let skin = load_skin(vfs, lod, pose.rig).map(Arc::new);
                skin.map_err(|error| {
                    eprintln!("{} stays at rest on {}: {error:#}", lod.key, pose.rig);
                })
                .ok()
            })
            .clone();
        let Some(skin) = skin else {
            return Ok(None);
        };
        let matrices = skin
            .palette_with_positions(&pose.rotations, &pose.translations)
            .map_err(|error| Arc::from(format!("Clock pose {:016X}: {error:#}", pose.guid)))?;
        Ok(Some(PosedClock {
            guid: pose.guid,
            rig: pose.rig,
            skin,
            palette: matrices.iter().map(Mat4::from_cols_array_2d).collect(),
        }))
    }
}

fn load_skin(vfs: &Vfs, lod: &ColorLod, rig_key: Tgi) -> Result<ObjectSkin> {
    let read = |key| vfs.read(&vfs.find(&key).with_context(|| format!("missing {key}"))?);
    let bytes = read(lod.source)?;
    let model = rcol::parse(&bytes)?;
    let weights = if lod.source.type_id == types::MLOD {
        model.decode_mesh_skin()?
    } else {
        let descriptor = model
            .lods()?
            .into_iter()
            .find(|child| child.target == lod.key && child.id == lod.id)
            .context("model has no matching rendered LOD")?;
        model.decode_lod_skin(&descriptor, |key| read(key).ok())?
    };
    let rig_bytes = read(rig_key)?;
    let rig = rig::parse(&rig_bytes)?;
    let float_weights = weights.float_weights;
    let skin = ObjectSkin::bind(weights, &rig)?;
    ensure!(
        skin.influences().len() == lod.mesh.vertices.len(),
        "mesh/weight vertex counts differ"
    );
    ensure!(
        !float_weights || skin.rests_at(lod.mesh.vertices.iter().map(|v| v.position))?,
        "the rest pose of the rig differs from the mesh"
    );
    Ok(skin)
}
