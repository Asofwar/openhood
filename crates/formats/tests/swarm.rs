use oh_dbpf::Package;
use oh_formats::swarm::{particle_effect, RESOURCE_KEY};
use proptest::prelude::*;

fn synthetic_swarm() -> Vec<u8> {
    let mut data = Vec::new();
    for word in [2u16, 1, 5] {
        data.extend(word.to_be_bytes());
    }
    data.extend(1u32.to_be_bytes());
    data.extend([0; 92]); // Emitter flags and source shape.
    data.extend([0; 4 + 10 + 4 + 4 + 4 + 12 + 4 + 4 + 4 + 4 + 12]);
    data.extend(0x0123_4567_89ab_cdefu64.to_be_bytes());
    data.extend([0; 18]); // Draw selector and controls.
    data.extend([0; 60]); // Particle rendering and forces.
    data.extend([0; 20 + 60]); // Environment lists and maps.
    data.extend([0; 28 + 4 + 1 + 12 + 4 + 8 + 4 + 12 + 4 + 9]);
    for word in [u16::MAX, u16::MAX, 2u16] {
        data.extend(word.to_be_bytes());
    }
    data.extend(1u32.to_be_bytes());
    data.extend([0; 25 + 4 + 16]); // Visual header and empty LOD distance list.
    data.extend(1u32.to_be_bytes());
    data.push(1); // Ordinary particle component.
    data.extend([0; 60 + 4 + 46]);
    data.extend(u32::MAX.to_be_bytes()); // End of ID list.
    data.extend(0u32.to_be_bytes());
    data.extend(b"fixture_effect\0");
    data.extend(u32::MAX.to_be_bytes());
    data
}

#[test]
fn binds_named_visual_components_to_particle_rows() {
    let data = synthetic_swarm();
    let selected = particle_effect(&data, "Fixture_Effect").unwrap().unwrap();
    assert_eq!(selected.components.len(), 1);
    assert_eq!(selected.components[0].emitter, 0);
    assert_eq!(selected.emitters[0].draw.primary, 0x0123_4567_89ab_cdef);
    assert!(particle_effect(&data, "other").unwrap().is_none());
}

#[test]
fn rejects_each_truncation_of_a_complete_swarm() {
    let data = synthetic_swarm();
    for end in 0..data.len() {
        assert!(
            particle_effect(&data[..end], "fixture_effect").is_err(),
            "{end}"
        );
    }
}

proptest! {
    #[test]
    fn handles_arbitrary_swarm_bytes(body in proptest::collection::vec(any::<u8>(), 0..2048)) {
        let mut bytes = vec![0, 2];
        bytes.extend(body);
        let _ = particle_effect(&bytes, "fixture_effect");
    }
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with Steam 1.67.2 Swarm resources"]
fn resolves_the_installed_junk_pile_particle_effect() -> Result<(), Box<dyn std::error::Error>> {
    let game = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").ok_or("game dir")?);
    let package = Package::open(game.join("GameData/Shared/Packages/DeltaBuild0.package"))?;
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == RESOURCE_KEY)
        .ok_or("missing Swarm resource")?;
    let data = package.read(entry)?;
    let effect =
        particle_effect(&data, "ep2JunkPileTwinkleSmall")?.ok_or("missing named visual")?;
    assert_eq!(effect.components.len(), 5);
    assert_eq!(effect.emitters.len(), 1);
    let emitter = &effect.emitters[0];
    assert_eq!(emitter.draw.primary, 0x7944_5694_8d5d_8ef7);
    assert_eq!(emitter.draw.secondary, u64::MAX);
    assert_eq!(emitter.draw.mode, 0xc4);
    assert_eq!(emitter.draw.format, 0);
    assert_eq!(
        (
            emitter.rate.len(),
            emitter.size.len(),
            emitter.color.len(),
            emitter.alpha.len()
        ),
        (1, 9, 1, 5)
    );
    assert!(effect
        .components
        .windows(2)
        .all(|rows| rows[0].position != rows[1].position));
    Ok(())
}
