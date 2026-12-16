//! A live shape edit shares the assembly, not the mutable appearance.
use std::sync::{Arc, PoisonError};

use anyhow::Result;
use oh_assets::game_character;
use oh_formats::sim_presets;
use oh_vfs::Vfs;

use super::{swap, Model, State, MODELS};

pub(crate) fn apply(
    vfs: &Vfs,
    owner: u32,
    guid: u64,
    current: &Arc<Model>,
    weights: [f32; 4],
) -> Result<()> {
    let appearance = &current.character.outfit.appearance;
    let [fat, fit, thin] = appearance.body_weights.unwrap_or_default();
    if weights == [fat, fit, thin, appearance.morph_d.unwrap_or_default()] {
        return Ok(());
    }
    let bytes = sim_presets::copy_simo_with_morph_weights(&current.outfit_bytes, weights)?;
    let mut outfit = sim_presets::parse_simo(&bytes)?;
    // Pre-v10 SIMO has no fourth serialized slot, even for a live model.
    outfit.appearance.morph_d = Some(weights[3]);
    let character = game_character::from_outfit(vfs, current.character.outfit_key, outfit)?;
    let pose = crate::sim_builder::bones::build(vfs, &character)
        .map(Arc::new)
        .or_else(|| current.pose.clone());
    let updated = Arc::new(Model {
        frame_handle: swap::next_frame_handle(),
        outfit_bytes: bytes.into(),
        character: Arc::new(character),
        pose,
        ..(**current).clone()
    });
    // Resource reads may overlap a world change or an outfit swap. Do not
    // cancel a pending replacement or resurrect the model it superseded.
    let mut models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(State::Built(active)) = models
        .as_mut()
        .filter(|r| r.owner == owner)
        .and_then(|r| r.nodes.get_mut(&guid))
    {
        if Arc::ptr_eq(active, current) {
            *active = updated;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim_models::{self, SavedSim};
    use oh_assets::{character_assembly, AssetServer};
    use oh_dbpf::Tgi;
    use oh_vfs::Source;

    #[test]
    fn edits_all_four_channels_without_replacing_another_owner_or_the_shared_mesh() -> Result<()> {
        let _serial = sim_models::SERIAL
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let key = Tgi {
            type_id: oh_formats::types::SIMO,
            group: 0,
            instance: 3,
        };
        let temp = tempfile::tempdir()?;
        let package = temp.path().join("shape.package");
        std::fs::write(&package, sim_models::tests::outfit_package(key)?)?;
        let vfs = Vfs::with_cache(vec![Source::new(package, 0)], &temp.path().join("idx"))?;
        let mut server = AssetServer::new(vfs, 1, 1 << 20)?;
        character_assembly::register(&mut server)?;
        let original = SavedSim {
            guid: 17,
            outfit: Some(key),
            bytes: None,
        };
        let _jobs = sim_models::begin(6, [17]);
        assert_eq!(sim_models::assemble(&server, 6, &[original]).built, 1);
        let get = |id| sim_models::built_model(6, id).unwrap();
        let first = get(17);
        sim_models::copy_node(6, 17, 18)?;
        let weights = [0.1, 0.2, 0.3, 0.4];
        apply(server.vfs(), 6, 17, &first, weights)?;
        let changed = get(17);
        assert_ne!(changed.frame_handle, first.frame_handle);
        assert!(Arc::ptr_eq(&first.scene, &changed.scene));
        assert!(Arc::ptr_eq(&first, &get(18)));
        assert_eq!(changed.character.outfit_key, key);
        let appearance = sim_presets::parse_simo(&changed.outfit_bytes)?.appearance;
        assert_eq!(appearance.body_weights, Some([0.1, 0.2, 0.3]));
        assert_eq!(appearance.morph_d, None);
        assert_eq!(changed.character.spec.morphs["body_special"], 0.4);
        apply(server.vfs(), 6, 17, &first, [0.5; 4])?;
        assert!(Arc::ptr_eq(&changed, &get(17)));
        sim_models::clear(6);
        Ok(())
    }
}
