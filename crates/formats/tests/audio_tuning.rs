use std::{env, path::PathBuf};

use oh_dbpf::Package;
use oh_formats::{audio_tuning, types::AUDIO_SNR};

#[test]
#[ignore = "requires the local Steam 1.67.2 installation"]
fn installed_pool_audio_is_masked_by_the_base_update() {
    let root = PathBuf::from(env::var_os("OPENHOOD_GAME_DIR").expect("set OPENHOOD_GAME_DIR"))
        .join("GameData/Shared/Packages");
    let full = Package::open(root.join("FullBuild1.package")).unwrap();
    let delta = Package::open(root.join("DeltaBuild1.package")).unwrap();
    let event = audio_tuning::event_key("pool_water_loop");
    let modifiers = audio_tuning::event_key("modifiers");
    let modifiers = delta
        .entries()
        .iter()
        .find(|entry| entry.tgi == modifiers)
        .unwrap();
    assert!(
        !audio_tuning::has_modifier(&delta.read(modifiers).unwrap(), "pool_water_loop").unwrap()
    );
    for key in [
        event,
        oh_dbpf::Tgi {
            type_id: AUDIO_SNR,
            ..audio_tuning::event_key("pool_water_loop01")
        },
        oh_dbpf::Tgi {
            type_id: AUDIO_SNR,
            ..audio_tuning::event_key("pool_water_loop02")
        },
    ] {
        let base = full
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .unwrap();
        assert!(base.mem_size > 1);
        let resource = full.read(base).unwrap();
        if key == event {
            let tuning = audio_tuning::parse(&resource).unwrap();
            assert_eq!(tuning.min_distance, Some(2.0));
            assert_eq!(tuning.max_distance, Some(25.9));
            assert_eq!(tuning.parent.unwrap().instance, 0xAD20_BC3A_8AC0_D1ED);
        } else {
            assert_eq!(&resource[..4], &[0x04, 0x00, 0x7D, 0x00]);
        }
        let patch = delta
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .unwrap();
        assert_eq!(
            (patch.file_size, patch.mem_size, patch.compressed),
            (1, u32::MAX, false)
        );
        assert_eq!(delta.raw(patch).unwrap(), [0]);
    }
}
