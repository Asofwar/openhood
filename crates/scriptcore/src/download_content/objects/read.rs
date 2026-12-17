use super::*;
use oh_world::native_objects::{appearance::Appearance, NativeParent, NativeTransform};

fn resource(row: &Read<'_>, tag: u32, table: &[Tgi]) -> Option<Option<Tgi>> {
    let i = u32::from_le_bytes(row.bytes(tag ^ INDEX)?) as usize;
    let key = *table.get(i)?;
    Some((key.type_id != 0).then_some(key))
}

pub(super) fn object(
    row: &Read<'_>,
    transfer: &Transfer,
    local: &[Tgi],
) -> Option<(native::State, Option<Tgi>)> {
    let catalog = *transfer
        .keys
        .get(usize::from(u16::from_le_bytes(row.bytes(CATALOG)?)))?;
    let other = (|| {
        Some(Tgi {
            type_id: row.word(0x85dc_c430)?,
            group: row.word(0xbc31_cdf3)?,
            instance: u64::from_le_bytes(row.bytes(0x6734_f6ed ^ LONG)?),
        })
    })();
    let components = row.list(COMPONENTS)?;
    let child = |tag| components.contains(&tag).then(|| row.child(tag)).flatten();
    let pose = if let Some(t) = child(TRANSFORM) {
        let parent = t
            .word(PARENT)
            .and_then(|i| transfer.ids.get(i as usize))
            .map(|&guid| NativeParent {
                guid,
                slot_hash: t.word(SLOT).unwrap_or_default(),
                flags: [t.flag(OCCUPY), t.flag(BONE)],
            });
        Some(NativeTransform {
            position: t.floats(POSITION)?,
            rotation: t.floats(ROTATION)?,
            parent,
        })
    } else {
        None
    };
    let class = if let Some(c) = child(SCRIPT) {
        let bytes = source::Reader(c.value(CLASS)?).blob()?;
        let text = std::str::from_utf8(&bytes).ok()?;
        if text.contains('\0') {
            return None;
        }
        (!text.is_empty()).then(|| Arc::<str>::from(text))
    } else {
        None
    };
    let outfit = if let Some(sim) = child(SIM) {
        Some(resource(&sim, OUTFIT ^ INDEX, &transfer.keys)?)
    } else {
        None
    };
    let model = child(MODEL);
    let visual = child(VISUAL);
    let mut appearance = Appearance::from_catalog(model.is_some(), visual.is_some());
    let mut extra = native::Extras::default();
    if let Some(m) = model {
        appearance.model_source = resource(&m, 0xa6e5_f629, &transfer.keys)?;
        extra.auxiliary = [
            resource(&m, 0x5a93_d776, local)?,
            resource(&m, 0xa1b7_74bd, local)?,
        ];
        extra.model_override = m.flag(0x27d9_47f0) != 0;
        let count = m.word(0xab75_c676)? as usize;
        if count != 0 {
            let indices = m.list(0xe9ea_9fc1 ^ INDICES)?;
            if indices.len() != count {
                return None;
            }
            for index in indices {
                extra.compositors.push(*local.get(index as usize)?)
            }
        }
        extra.design = resource(&m, 0x44f8_fb82, local).flatten();
        extra.model_flags = m.word(0x13ba_e9df)?;
        appearance.material = Some(m.word(0x5a81_84c7)?);
    }
    if let (Some(v), Some(data)) = (appearance.visual.as_mut(), visual) {
        if let Some(flags) = data.word(0xb9fb_7d07) {
            v.set_inventory_flags(flags)
        }
        if let Some(value) = data.word(0x5fcf_5a07) {
            v.argb = value
        }
        if let Some(value) = data.word(0xe270_c485) {
            v.light_rig = value
        }
        if let Some(value) = data.word(0x1f21_9124) {
            v.geometry = value
        }
        if let Some([value]) = data.floats(0x23e7_f979) {
            v.material_target = value
        }
    }
    let footprint = if let Some(f) = child(FOOTPRINT) {
        Some((
            f.bytes::<1>(ENABLED)?[0] != 0,
            [f.list(AREAS[0])?, f.list(AREAS[1])?],
        ))
    } else {
        None
    };
    let tree = child(TREE);
    if let Some(group) = &tree {
        let count = group.word(0xaf28_9042)?;
        for i in 0..count {
            let plant = group.child(i)?;
            let columns = plant.floats::<16>(TRANSFORM)?;
            let size = f32::from_le_bytes(plant.bytes(0x70e4_7545 ^ FLOAT)?);
            if !size.is_finite() {
                return None;
            }
            extra.plants.push((
                std::array::from_fn(|r| std::array::from_fn(|c| columns[r * 4 + c])),
                size,
            ));
        }
    }
    let state = native::State {
        catalog,
        class,
        outfit,
        pose,
        appearance,
        preset: extra.design,
        footprint,
        tree: tree.is_some(),
        extra,
    };
    Some((state, other))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_ordinals_are_disjoint_and_parents_follow_the_new_ids() {
        let key = |id| Tgi {
            type_id: 0x1234,
            group: 1,
            instance: id,
        };
        let mut state = native::State {
            catalog: key(7),
            class: Some(Arc::from("Object.Sample")),
            outfit: Some(Some(key(4))),
            appearance: Appearance::from_saved(Some(82), Some((43, 0x8040_3020))),
            pose: Some(NativeTransform {
                position: [4., -2., 1.],
                rotation: [0., 0., 0., 1.],
                parent: Some(NativeParent {
                    guid: 8,
                    slot_hash: 17,
                    flags: [1, 0],
                }),
            }),
            preset: Some(key(6)),
            footprint: Some((false, [vec![0, 4, 1], vec![2]])),
            tree: false,
            extra: native::Extras {
                compositors: vec![key(8), key(9)],
                auxiliary: [None, Some(key(3))],
                ..Default::default()
            },
        };
        state.appearance.model_source = Some(key(1));
        let mut data = Transfer {
            keys: vec![key(7), key(7)],
            ids: vec![55, 66],
            ..Default::default()
        };
        let mut local = Vec::new();
        let packed = write::object(&state, &[4, 8], &mut data.keys, &mut local).unwrap();
        let reader = Read::new(&packed).unwrap();
        let (result, _) = object(&reader, &data, &local).unwrap();
        assert_eq!(result.pose.unwrap().parent.unwrap().guid, 66);
        assert_eq!(result.footprint, state.footprint);
        assert_eq!(result.class, state.class);
        assert_eq!(result.appearance.model_source, Some(key(1)));
        assert_eq!(result.extra.compositors, state.extra.compositors);
        assert_eq!(result.preset, state.preset);
        assert!(object(&reader, &data, &[]).is_none());
    }
}
