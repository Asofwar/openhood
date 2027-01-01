use super::super::{
    AssetServer, CameraView, LoadedAsset, LotObjects, ObjectFrame, ObjectImage, ObjectModel,
    ObjectStatus, Vfs,
};
use super::*;
use crate::lot_data::demo;
use anyhow::{ensure, Context, Result};
use oh_formats::types;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

mod gpu;

const FIRST: u64 = (1 << 56) + 12;
const SECOND: u64 = (2 << 56) + 12;
/// A geometry state of the test model that hides its first part.
const STATE: u32 = 0x94b9_a835;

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
        Self::with(|_| {})
    }

    /// The pair with changed levels of their common model.
    fn with(change: impl Fn(&mut ColorLod) + Send + Sync + 'static) -> Result<Self> {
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
        assets.register(move |_, key| {
            let mut lods = demo::model(key)?.unwrap();
            for (i, lod) in lods.iter_mut().enumerate() {
                lod.source_groups = vec![Some(3), Some(7)].into();
                lod.overlay_slots = vec![None, None].into();
                lod.geometry_states = Box::new([(STATE, 0, 0..0)]);
                lod.overlay_slots[i] = Some(crate::viewer_data::OverlaySlot { authored: None });
                lod.placement_diffuse[0] = true;
                lod.colors[0][0].type_id = types::TXTC;
                change(lod);
            }
            Ok(LoadedAsset::new(
                ObjectModel {
                    lods,
                    radius: 2.,
                    fade: None,
                },
                1,
            ))
        })?;
        assets.register(|_, key| {
            let image = if let 6 | 7 = key.instance {
                let mut layer = demo::texture(texture(key, 4)).unwrap();
                layer.data[3] = if key.instance == 6 { 0 } else { 128 };
                layer
            } else {
                demo::texture(key).context("unexpected texture key")?
            };
            Ok(LoadedAsset::new(ObjectImage::still(image), 4))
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
fn only_a_state_that_the_model_has_makes_a_batch_of_its_own() -> Result<()> {
    let mut pair = Pair::new()?;
    let mut groups = |rows: &[(u64, u32)]| {
        pair.objects.set_geometry_states(rows);
        let frame = pair.frame(0, &[])?;
        let keys: BTreeSet<_> = frame
            .groups
            .iter()
            .map(|group| group.batch_key(&frame.models[&group.key]).geometry)
            .collect();
        anyhow::Ok(keys)
    };
    assert_eq!(groups(&[])?, BTreeSet::from([None]));
    assert_eq!(groups(&[(FIRST, STATE + 1)])?, BTreeSet::from([None]));
    let both = BTreeSet::from([None, Some(STATE)]);
    assert_eq!(groups(&[(FIRST, STATE), (99, STATE)])?, both);
    assert_eq!(groups(&[])?, BTreeSet::from([None]));
    Ok(())
}

/// A car whose lamps are bright by default and lit in the state `STATE`.
fn car() -> Result<Pair> {
    Pair::with(|lod| {
        lod.colors[1].truncate(1);
        let lamp = crate::viewer_data::PartFullBright {
            texture: lod.colors[1][0],
            tint_scale: Some([1.; 3]),
            bloom_factor: 0.,
            alpha_threshold: None,
        };
        lod.fullbright_parts = Box::new([None, Some(lamp)]);
        lod.fullbright_states = vec![(STATE, 1, None), (STATE + 1, 1, Some(lamp))];
    })
}

/// The pair with a first part that a map lights by `day` and in the state `STATE`.
fn windows(day: Option<f32>, light: f32) -> Result<Pair> {
    Pair::with(move |lod| light_first_part(lod, day, light))
}

fn light_first_part(lod: &mut crate::viewer_data::ColorLod, day: Option<f32>, light: f32) {
    let glow = |light| oh_formats::rcol::Emission {
        map: texture(lod.key, 4),
        light,
        bloom: 0.,
    };
    lod.glow = Some(Box::new(oh_formats::rcol::Glow {
        parts: day.into_iter().map(|day| (0, glow(day))).collect(),
        states: vec![(STATE, 0, Some(glow(light)))],
        uvs: vec![[0.5; 2]; lod.mesh.vertices.len()],
        uv_states: Vec::new(),
    }));
}

#[test]
fn a_material_state_brings_the_map_of_lit_windows_to_its_owner() -> Result<()> {
    let mut pair = windows(None, 1.)?;
    let map = texture(pair.keys[0], 4);
    let mut maps = |rows: &[(u64, u32)]| {
        pair.objects.set_material_states(rows);
        let frame = pair.frame(0, &[])?;
        let keys = frame.groups.iter().map(|group| {
            let key = group.batch_key(&frame.models[&group.key]);
            let map = key.overlays.first().copied().flatten();
            (key.material, map.map(|image| (image.key, image.linear)))
        });
        anyhow::Ok(keys.collect::<BTreeSet<_>>())
    };
    assert_eq!(maps(&[])?, BTreeSet::from([(None, None)]));
    let lit = (Some(STATE), Some((map, true)));
    assert_eq!(
        maps(&[(FIRST, STATE)])?,
        BTreeSet::from([(None, None), lit])
    );
    assert_eq!(maps(&[(FIRST, STATE + 1)])?, BTreeSet::from([(None, None)]));
    Ok(())
}

#[test]
fn a_material_state_with_another_colour_makes_a_batch_of_its_own() -> Result<()> {
    let mut pair = Pair::with(|lod| {
        let wilted = oh_formats::rcol::DiffuseUse {
            color: [0.5; 3],
            cutoff: 0.,
            shine: None,
        };
        lod.diffuse_uses.states = vec![(STATE, 0, Some(wilted))];
    })?;
    let mut states = |rows: &[(u64, u32)]| {
        pair.objects.set_material_states(rows);
        let frame = pair.frame(0, &[])?;
        let keys = frame.groups.iter();
        let keys = keys.map(|group| group.batch_key(&frame.models[&group.key]).material);
        anyhow::Ok(keys.collect::<BTreeSet<_>>())
    };
    assert_eq!(states(&[])?, BTreeSet::from([None]));
    assert_eq!(
        states(&[(FIRST, STATE)])?,
        BTreeSet::from([None, Some(STATE)])
    );
    assert_eq!(states(&[(FIRST, STATE + 1)])?, BTreeSet::from([None]));
    Ok(())
}

#[test]
fn a_material_state_turns_off_the_bright_part_of_its_owner() -> Result<()> {
    let mut pair = car()?;
    let mut lamps = |rows: &[(u64, u32)]| {
        pair.objects.set_material_states(rows);
        let frame = pair.frame(0, &[])?;
        let lamp = |index| {
            let mut groups = frame.groups.iter();
            let group = groups.find(|g| g.instances.iter().any(|i| i.placement_index == index));
            let group = group.unwrap();
            let model = &frame.models[&group.key];
            let key = group.batch_key(model);
            key.fullbright_part(&model.lods[0], 1).is_some()
        };
        anyhow::Ok([lamp(0), lamp(1)])
    };
    assert_eq!(lamps(&[])?, [true, true]);
    assert_eq!(lamps(&[(FIRST, STATE)])?, [false, true]);
    assert_eq!(lamps(&[(FIRST, STATE + 1)])?, [true, true]);
    assert_eq!(lamps(&[(FIRST, STATE + 2)])?, [true, true]);
    Ok(())
}

#[test]
fn scratch_follows_its_owner_across_lods_without_replacing_named_colors() -> Result<()> {
    let mut pair = Pair::new()?;
    let [near, far] = pair.keys;
    let scratch = ObjectOverlay {
        guid: FIRST,
        group: None,
        diffuse: Some(texture(near, 4)),
        specular: Some(texture(near, 999)),
    };
    let named = ObjectOverlay {
        group: Some((near, 3)),
        diffuse: Some(texture(near, 1)),
        ..scratch
    };
    let changes = pair.changes();
    pair.objects.set_object_overlays(&[scratch, named]);
    let overlays = |frame: &ObjectFrame, i| {
        frame
            .groups
            .iter()
            .find(|g| g.instances.iter().any(|p| p.placement_index == i))
            .unwrap()
            .overlays
            .iter()
            .map(|t| t.map(|t| t.key.instance))
            .collect::<Vec<_>>()
    };
    for (i, expected) in [[Some(4), None], [None, Some(4)], [Some(4), None]]
        .into_iter()
        .enumerate()
    {
        let frame = pair.frame(i % 2, &changes)?;
        assert_eq!(overlays(&frame, 0), expected);
        assert!(overlays(&frame, 1).is_empty());
        assert_eq!(colors(&frame, 0), if i % 2 == 0 { [5, 3] } else { [2, 1] });
    }
    pair.objects.set_object_overlays(&[named]);
    assert_eq!(overlays(&pair.frame(0, &[])?, 0), [Some(1), None]);
    assert!(overlays(&pair.frame(1, &[])?, 0).is_empty());
    let wrong_group = ObjectOverlay {
        group: Some((far, 3)),
        ..named
    };
    let spec_only = ObjectOverlay {
        diffuse: None,
        ..scratch
    };
    pair.objects.set_object_overlays(&[wrong_group, spec_only]);
    assert_eq!(pair.frame(1, &[])?.groups.len(), 1);
    pair.objects.set_object_overlays(&[]);
    assert_eq!(pair.frame(0, &[])?.groups.len(), 1);
    Ok(())
}

#[test]
fn a_composed_design_follows_the_owner_and_releases_the_base_map() -> Result<()> {
    let mut pair = Pair::new()?;
    let key = Tgi {
        type_id: types::IMAG_PNG,
        group: 0,
        instance: 91,
    };
    pair.objects.design_images().insert(
        key,
        Arc::new(PreparedTexture {
            size: [1, 1],
            row_pitch: 4,
            layout: oh_render::preview::PixelLayout::Rgba8,
            data: vec![255; 4],
        }),
    );
    let row = ObjectMaterial {
        guid: FIRST,
        lod: Tgi {
            type_id: 0,
            group: 0,
            instance: 0,
        },
        group: 0,
        diffuse: key,
    };
    let changed = pair.frame(0, &[row])?;
    assert_eq!(colors(&changed, 0), [91, 3]);
    assert_eq!(colors(&changed, 1), [2, 3]);
    pair.objects.design_images().clear();
    assert_eq!(colors(&pair.frame(0, &[])?, 0), [2, 3]);
    Ok(())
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
fn a_faded_owner_leaves_only_near_the_end_of_its_fade() -> Result<()> {
    let mut pair = Pair::new()?;
    pair.frame(0, &[])?;
    for (opacity, expected) in [
        (0.999, &[(FIRST, 1.), (SECOND, 1.)][..]),
        (0.4, &[(FIRST, 0.4), (SECOND, 1.)]),
        (0.011, &[(FIRST, 0.011), (SECOND, 1.)]),
        (0.01, &[(SECOND, 1.)]),
    ] {
        pair.objects.set_faded_models(&[(FIRST, opacity)]);
        let frame = pair.objects.update(&pair.assets, &pair.near);
        let mut drawn: Vec<_> = frame
            .groups
            .iter()
            .flat_map(|group| &group.instances)
            .map(|instance| {
                let owner = pair.objects.placements[instance.placement_index].native_id;
                (owner.unwrap(), instance.opacity)
            })
            .collect();
        drawn.sort_by_key(|&(owner, _)| owner);
        assert_eq!(drawn, expected);
    }
    pair.objects.set_faded_models(&[]);
    let frame = pair.frame(0, &[])?;
    assert!(frame.groups[0].instances.iter().all(|i| i.opacity == 1.));
    Ok(())
}

#[test]
fn an_empty_variant_clears_the_base_map_and_a_fixup_requires_compatible_types() -> Result<()> {
    let mut lod = demo::model(Tgi {
        instance: 2,
        ..demo::MISSING_MODEL
    })?
    .unwrap()
    .remove(0);
    let authored = texture(lod.key, 3);
    let modified = texture(lod.key, 4);
    lod.overlay_slots = vec![
        Some(crate::viewer_data::OverlaySlot {
            authored: Some(authored),
        }),
        None,
    ]
    .into();
    let mut surface = Surface::default();
    assert_eq!(surface.overlay(&lod, 0), Some(authored));
    let state = surface.overlays.get_or_insert_default();
    Arc::make_mut(state).scratch = Some(Tgi {
        type_id: types::TXTC,
        ..modified
    });
    assert_eq!(surface.overlay(&lod, 0), Some(authored));
    let state = Arc::make_mut(surface.overlays.as_mut().unwrap());
    state.scratch = Some(modified);
    assert_eq!(surface.overlay(&lod, 0), Some(modified));
    assert_eq!(surface.overlay(&lod, 1), None);
    let state = Arc::make_mut(surface.overlays.as_mut().unwrap());
    state.scratch = None;
    state
        .selected
        .insert((lod.key, lod.source_groups[0].unwrap()), None);
    assert_eq!(surface.overlay(&lod, 0), None);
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
