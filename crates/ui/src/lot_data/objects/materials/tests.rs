use super::super::{
    AssetServer, CameraView, LoadedAsset, LotObjects, ObjectFrame, ObjectImage, ObjectModel,
    ObjectStatus, Vfs,
};
use super::*;
use crate::lot_data::demo;
use anyhow::{ensure, Context, Result};
use oh_formats::types;
use std::time::{Duration, Instant};

mod gpu;

const FIRST: u64 = (1 << 56) + 12;
const SECOND: u64 = (2 << 56) + 12;

struct Pair {
    objects: LotObjects,
    assets: AssetServer,
    near: CameraView,
    far: CameraView,
    keys: [Tgi; 2],
}

fn texture(lod: Tgi, instance: u64) -> Tgi {
    Tgi {
        type_id: types::DDS,
        group: lod.group,
        instance,
    }
}

impl Pair {
    fn new() -> Result<Self> {
        let mut lot = demo::courtyard();
        let mut first = lot
            .objects
            .iter()
            .find(|o| o.model.0.instance == 2)
            .unwrap()
            .clone();
        first.position = [4., 0., 5.];
        first.yaw = 0.;
        let mut second = first.clone();
        second.id = u32::MAX;
        second.position[0] = 6.;
        let model = first.model.0;
        let ids = BTreeMap::from([(first.id, FIRST), (second.id, SECOND)]);
        let keys = demo::model(model)?
            .unwrap()
            .into_iter()
            .map(|lod| lod.key)
            .collect::<Vec<_>>();
        let keys: [Tgi; 2] = keys.try_into().unwrap();
        let presets = BTreeMap::from([
            (first.id, texture(model, 2)),
            (second.id, texture(model, 2)),
        ]);
        lot.objects = vec![first, second];
        let mut objects = LotObjects::new(&lot, 10.)?;
        objects.bind_native_ids(&ids, &Default::default());
        objects.apply_placement_appearance(&presets, &Default::default());
        let mut assets = AssetServer::new(Vfs::new(Vec::new())?, 1, 8 << 20)?;
        assets.register(|_, key| {
            let mut lods = demo::model(key)?.unwrap();
            for lod in &mut lods {
                lod.source_groups = vec![Some(3), Some(7)].into();
                lod.placement_diffuse[0] = true;
                lod.colors[0][0].type_id = types::TXTC;
            }
            Ok(LoadedAsset::new(ObjectModel { lods, radius: 2. }, 1))
        })?;
        assets.register(|_, key| {
            let image = demo::texture(key).context("unexpected texture key")?;
            Ok(LoadedAsset::new(ObjectImage::Static(image), 4))
        })?;
        let view = |z| CameraView::look_at([5., 1.2, z], [5., 0.5, 5.], 1., [0.1, 50.]);
        Ok(Self {
            objects,
            assets,
            near: view(10.)?,
            far: view(24.)?,
            keys,
        })
    }

    fn frame(&mut self, lod: usize, materials: &[ObjectMaterial]) -> Result<ObjectFrame> {
        self.objects.set_object_materials(materials);
        let camera = if lod == 0 { &self.near } else { &self.far };
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let frame = self.objects.update(&self.assets, camera);
            ensure!(
                frame.missing_textures.is_empty(),
                "missing textures: {:?}",
                frame.missing_textures
            );
            if frame.groups.iter().all(|g| g.lod_index == lod)
                && frame
                    .objects
                    .values()
                    .all(|status| *status == ObjectStatus::Ready)
            {
                return Ok(frame);
            }
            ensure!(
                Instant::now() < deadline,
                "objects did not settle: {:?}",
                frame.objects
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn changes(&self) -> [ObjectMaterial; 2] {
        let [near, far] = self.keys;
        [
            ObjectMaterial {
                guid: FIRST,
                lod: near,
                group: 3,
                diffuse: texture(near, 5),
            },
            ObjectMaterial {
                guid: FIRST,
                lod: far,
                group: 7,
                diffuse: texture(far, 1),
            },
        ]
    }
}

fn colors(frame: &ObjectFrame, index: usize) -> Vec<u64> {
    frame
        .groups
        .iter()
        .find(|group| group.instances.iter().any(|i| i.placement_index == index))
        .unwrap()
        .colors
        .iter()
        .map(|color| color.unwrap().key.instance)
        .collect()
}

#[test]
fn a_material_follows_its_owner_lod_and_group_then_restores_the_preset() -> Result<()> {
    let mut pair = Pair::new()?;
    assert_eq!(pair.objects.material_owners(), [FIRST, SECOND]);
    let before = pair.frame(0, &[])?;
    assert_eq!(before.groups.len(), 1);
    assert_eq!(colors(&before, 0), [2, 3]);
    let changes = pair.changes();
    let near = pair.frame(0, &changes)?;
    assert_eq!(near.groups.len(), 2);
    assert_eq!(colors(&near, 0), [5, 3]);
    assert_eq!(colors(&near, 1), [2, 3]);
    let far = pair.frame(1, &changes)?;
    assert_eq!(colors(&far, 0), [2, 1]);
    assert_eq!(colors(&far, 1), [2, 3]);
    let cleared = pair.frame(0, &[])?;
    assert_eq!(cleared.groups.len(), 1);
    assert_eq!(colors(&cleared, 0), [2, 3]);
    let mut named_default = changes[0];
    named_default.diffuse = Tgi {
        type_id: types::TXTC,
        instance: 4,
        ..named_default.diffuse
    };
    let reset = pair.frame(0, &[named_default])?;
    assert_eq!(reset.groups.len(), 1);
    assert_eq!(colors(&reset, 0), [2, 3]);
    Ok(())
}

#[test]
fn unrelated_lods_and_empty_groups_do_not_change_the_draw() -> Result<()> {
    let mut pair = Pair::new()?;
    let [mut other, mut empty] = pair.changes();
    empty.lod = other.lod;
    empty.group = 0;
    other.lod.group ^= 1;
    let frame = pair.frame(0, &[other, empty])?;
    assert_eq!(frame.groups.len(), 1);
    assert_eq!(colors(&frame, 0), [2, 3]);
    Ok(())
}

#[test]
fn reserved_parts_and_trailing_ramps_keep_their_own_sources() -> Result<()> {
    let mut lod = demo::model(Tgi {
        instance: 2,
        ..demo::MISSING_MODEL
    })?
    .context("missing demo model")?
    .remove(0);
    lod.source_groups = vec![None, Some(9)].into();
    let atlas = texture(lod.key, 1);
    let ramp = texture(lod.key, 2);
    let other = texture(lod.key, 3);
    let surface = Surface {
        selected: Some(Arc::new(BTreeMap::from([
            (0, other),
            (2, other),
            (9, other),
        ]))),
        ..Default::default()
    };
    assert!(surface.sources(&lod, 0, false, &[atlas]).eq([atlas]));
    assert!(surface.sources(&lod, 1, false, &[atlas]).eq([other]));
    assert!(surface.sources(&lod, 2, false, &[ramp]).eq([ramp]));
    Ok(())
}
