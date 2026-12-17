use super::*;

fn ordinal(table: &mut Vec<Tgi>, key: Option<Tgi>) -> Option<u32> {
    let key = key.unwrap_or_else(null);
    let n = table.iter().position(|k| *k == key).unwrap_or_else(|| {
        table.push(key);
        table.len() - 1
    });
    u32::try_from(n).ok()
}

fn fallback(key: Tgi) -> Option<Tgi> {
    if key.type_id != oh_formats::types::OBJD
        || (key.group >> 27 == 0 && source::source(resources::managed_key_bytes(Some(key))) == 1)
    {
        return None;
    }
    let bytes = object_factory::catalog_resource(key).ok()??;
    oh_formats::objd::fallback_object(&bytes).ok().flatten()
}

pub(super) fn object(
    state: &native::State,
    ids: &[u64],
    keys: &mut Vec<Tgi>,
    local: &mut Vec<Tgi>,
) -> Option<Vec<u8>> {
    let mut row = Fields::default();
    let mut components = Vec::new();
    let mut add = |kind, fields: Fields| -> Option<()> {
        row.put(kind ^ STREAM, fields.finish()?);
        components.push(kind);
        Some(())
    };
    if let Some(pose) = state.pose {
        let mut child = Fields::default();
        child.floats(POSITION, pose.position)?;
        child.floats(ROTATION, pose.rotation)?;
        if let Some(link) = pose.parent {
            if let Some(index) = ids.iter().position(|guid| *guid == link.guid) {
                child.word(PARENT, u32::try_from(index).ok()?);
                child.put(BONE ^ BOOL, [link.flags[1]]);
                child.put(OCCUPY ^ BOOL, [link.flags[0]]);
                child.word(SLOT, link.slot_hash);
            }
        }
        add(TRANSFORM, child)?;
    }
    if let Some(material) = state.appearance.material {
        let mut child = Fields::default();
        child.put(
            0xa6e5_f629 ^ INDEX,
            ordinal(keys, state.appearance.model_source)?.to_le_bytes(),
        );
        for (tag, key) in [0x5a93_d776, 0xa1b7_74bd]
            .into_iter()
            .zip(state.extra.auxiliary)
        {
            child.put(tag ^ INDEX, ordinal(local, key)?.to_le_bytes());
        }
        child.put(0x27d9_47f0 ^ BOOL, [u8::from(state.extra.model_override)]);
        let materials = state
            .extra
            .compositors
            .iter()
            .map(|&k| ordinal(local, Some(k)))
            .collect::<Option<Vec<_>>>()?;
        child.word(0xab75_c676, u32::try_from(materials.len()).ok()?);
        if !materials.is_empty() {
            child.list(0xe9ea_9fc1 ^ INDICES, &materials)?
        }
        if let Some(key) = state.extra.design.or(state.preset) {
            child.put(
                0x44f8_fb82 ^ INDEX,
                ordinal(local, Some(key))?.to_le_bytes(),
            );
        }
        child.word(0x13ba_e9df, state.extra.model_flags);
        child.word(0x5a81_84c7, material);
        add(MODEL, child)?;
    }
    if let Some(visual) = state.appearance.visual {
        let mut child = Fields::default();
        child.word(0xb9fb_7d07, visual.inventory_flags());
        child.word(0x5fcf_5a07, visual.argb);
        child.word(0xe270_c485, visual.light_rig);
        child.word(0x1f21_9124, visual.geometry);
        child.floats(0x23e7_f979, [visual.material_target])?;
        add(VISUAL, child)?;
    }
    if let Some(class) = &state.class {
        let mut child = Fields::default();
        let mut bytes = u32::try_from(class.len()).ok()?.to_le_bytes().to_vec();
        bytes.extend(class.as_bytes());
        child.put(CLASS, bytes);
        add(SCRIPT, child)?;
    }
    if let Some((active, flags)) = &state.footprint {
        let mut child = Fields::default();
        child.put(ENABLED, [u8::from(*active)]);
        for (tag, areas) in AREAS.into_iter().zip(flags) {
            child.list(tag, areas)?
        }
        add(FOOTPRINT, child)?;
    }
    if let Some(key) = state.outfit {
        let mut child = Fields::default();
        child.put(OUTFIT, ordinal(keys, key)?.to_le_bytes());
        add(SIM, child)?;
    }
    if state.tree {
        let mut child = Fields::default();
        child.word(0xaf28_9042, u32::try_from(state.extra.plants.len()).ok()?);
        for (i, (matrix, factor)) in state.extra.plants.iter().enumerate() {
            let mut plant = Fields::default();
            plant.floats::<16>(TRANSFORM, std::array::from_fn(|i| matrix[i / 4][i % 4]))?;
            plant.put(0x70e4_7545 ^ FLOAT, factor.to_le_bytes());
            child.put(STREAM ^ i as u32, plant.finish()?);
        }
        add(TREE, child)?;
    }
    row.list(COMPONENTS, &components)?;
    row.put(
        CATALOG,
        u16::try_from(ordinal(keys, Some(state.catalog))?)
            .ok()?
            .to_le_bytes(),
    );
    let other = fallback(state.catalog).unwrap_or_else(null);
    row.word(0x85dc_c430, other.type_id);
    row.word(0xbc31_cdf3, other.group);
    row.put(0x6734_f6ed ^ LONG, other.instance.to_le_bytes());
    row.finish()
}
