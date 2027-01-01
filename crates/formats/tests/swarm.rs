use oh_dbpf::Package;
use oh_formats::swarm::{particle_effect, CommandTarget, Error, Library, RESOURCE_KEY};
use proptest::prelude::*;

fn synthetic_swarm(component_kind: u8) -> Vec<u8> {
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
    data.push(component_kind);
    data.extend([0; 60 + 4 + 46]);
    data.extend(u32::MAX.to_be_bytes()); // End of ID list.
    data.extend(0u32.to_be_bytes());
    data.extend(b"fixture_effect\0");
    data.extend(u32::MAX.to_be_bytes());
    data
}

#[test]
fn binds_named_visual_components_to_particle_rows() {
    let data = synthetic_swarm(1);
    let selected = particle_effect(&data, "Fixture_Effect").unwrap().unwrap();
    assert_eq!(selected.components.len(), 1);
    assert_eq!(selected.components[0].emitter, 0);
    assert_eq!(selected.emitters[0].draw.primary, 0x0123_4567_89ab_cdef);
    assert!(particle_effect(&data, "other").unwrap().is_none());
    let library = Library::read(&data).unwrap();
    assert_eq!(library.names().collect::<Vec<_>>(), ["fixture_effect"]);
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with the installed Swarm library"]
fn resolves_the_trail_and_the_child_of_a_metaparticle() -> Result<(), Box<dyn std::error::Error>> {
    let game = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").ok_or("game dir")?);
    let package = Package::open(game.join("GameData/Shared/Packages/DeltaBuild0.package"))?;
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == RESOURCE_KEY)
        .ok_or("missing Swarm resource")?;
    let data = package.read(entry)?;
    let effect = particle_effect(&data, "ep5fleas_buff")?.ok_or("missing named visual")?;
    let name = &effect
        .metaparticles
        .first()
        .ok_or("missing emitter")?
        .component;
    let trail = particle_effect(&data, name)?.ok_or("missing child visual")?;
    assert_eq!(trail.commands.len(), 2);
    assert_eq!(trail.commands[0].target, CommandTarget::Ribbon(0));
    assert_eq!(trail.ribbons.len(), 1);
    assert_eq!(trail.commands[1].target, CommandTarget::Visual(0));
    assert_eq!(
        trail.subvisuals[0].commands[0].target,
        CommandTarget::Particle(0)
    );
    Ok(())
}

#[test]
fn ribbon_references_resolve_distinctly_from_the_particle_section() {
    let mut data = synthetic_swarm(14);
    assert_eq!(
        particle_effect(&data, "fixture_effect"),
        Err(Error::Invalid("ribbon index"))
    );
    let mut section = Vec::from(14u16.to_be_bytes());
    section.extend(2u16.to_be_bytes());
    section.extend(1u32.to_be_bytes());
    section.extend([0; 12 + 8 + 12 + 8 * 4]);
    section.extend(5i32.to_be_bytes());
    section.extend(0.25f32.to_be_bytes());
    section.extend([0; 26 + 56]);
    data.splice(2..2, section);
    let visual = particle_effect(&data, "fixture_effect").unwrap().unwrap();
    assert!(visual.emitters.is_empty());
    assert_eq!(visual.commands[0].target, CommandTarget::Ribbon(0));
    assert_eq!(visual.ribbons[0].segment_count, 5);
    assert_eq!(visual.ribbons[0].segment_length, 0.25);
}

#[test]
fn rejects_each_truncation_of_a_complete_swarm() {
    let data = synthetic_swarm(1);
    for end in 0..data.len() {
        assert!(
            particle_effect(&data[..end], "fixture_effect").is_err(),
            "{end}"
        );
    }
}

#[test]
fn rejects_a_visual_that_references_itself() {
    assert_eq!(
        particle_effect(&synthetic_swarm(0), "fixture_effect"),
        Err(Error::Invalid("recursive visual index"))
    );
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

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with Steam 1.67.2 Swarm resources"]
fn resolves_the_installed_waterfall_visual_graph() -> Result<(), Box<dyn std::error::Error>> {
    let game = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").ok_or("game dir")?);
    let package = Package::open(game.join("GameData/Shared/Packages/DeltaBuild0.package"))?;
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == RESOURCE_KEY)
        .ok_or("missing Swarm resource")?;
    let data = package.read(entry)?;
    let effect =
        particle_effect(&data, "ep10PoolWaterfallModern")?.ok_or("missing named visual")?;
    assert_eq!(
        effect
            .commands
            .iter()
            .map(|command| command.target)
            .collect::<Vec<_>>(),
        [
            CommandTarget::Sound(0),
            CommandTarget::Particle(0),
            CommandTarget::Particle(0),
            CommandTarget::Visual(0)
        ]
    );
    assert_eq!(effect.sounds.len(), 1);
    assert_eq!(effect.sounds[0].sound_id, 0x7c97_319a_25c3_9cda);
    assert_eq!(effect.sounds[0].flags, 2);
    assert_eq!(effect.sounds[0].location_update_delta, 0.25);
    assert_eq!(effect.commands[0].placement.position, [0.; 3]);
    assert_eq!(effect.subvisuals.len(), 1);
    assert_eq!(effect.commands[3].placement.position, [0., 0.7712, -0.0939]);
    let child = &effect.subvisuals[0];
    assert_eq!((effect.flags, child.flags), (0xa0, 0xa0));
    assert_eq!((effect.seed, child.seed), (0, 0));
    assert_eq!(effect.lod_distances, [10., 40., 120., 200.]);
    assert_eq!(effect.lod_distances, child.lod_distances);
    assert_eq!(effect.commands[0].placement.lod, [1, 2]);
    assert_eq!(effect.commands[3].placement.lod, [1, 3]);
    assert_eq!(effect.sounds[0].play_time, 0.);
    assert_eq!(effect.sounds[0].volume, 0.);
    assert_eq!(
        child
            .commands
            .iter()
            .map(|command| command.target)
            .collect::<Vec<_>>(),
        [1, 1, 1, 2, 3, 4, 5, 6].map(CommandTarget::Particle)
    );
    assert_eq!(child.commands[0].placement.transform_flags, 6);
    assert_eq!(child.commands[0].placement.orientation[2][1], -1.);
    assert_eq!(child.commands[7].placement.orientation[2], [0., 0., 1.]);
    assert_eq!(effect.emitters.len(), 7);
    assert!(effect.emitters.iter().all(|emitter| {
        emitter.draw.primary == 0x258d_44d0_5737_57ff && emitter.texture_tiles == [4, 2]
    }));
    assert_eq!(
        effect
            .emitters
            .iter()
            .map(|emitter| emitter.first_frame)
            .collect::<Vec<_>>(),
        [3, 6, 0, 0, 1, 4, 5]
    );
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with Steam 1.67.2 Swarm resources"]
fn types_every_row_of_the_installed_swarm() -> Result<(), Box<dyn std::error::Error>> {
    use oh_formats::swarm::{component_sections, Component};

    let game = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").ok_or("game dir")?);
    let package = Package::open(game.join("GameData/Shared/Packages/DeltaBuild0.package"))?;
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == RESOURCE_KEY)
        .ok_or("missing Swarm resource")?;
    let sections = component_sections(&package.read(entry)?)?;
    let counts: Vec<_> = sections
        .iter()
        .map(|section| (section.kind, section.version, section.rows.len()))
        .collect();
    assert_eq!(
        counts,
        [
            (1, 5, 14502),
            (2, 1, 3733),
            (3, 2, 31),
            (4, 1, 10246),
            (5, 1, 2015),
            (6, 1, 1),
            (7, 1, 2),
            (8, 1, 6),
            (9, 1, 3),
            (11, 1, 0),
            (12, 1, 0),
            (13, 1, 1),
            (14, 2, 120),
            (15, 2, 9),
        ]
    );
    // The butterfly visual's only command is metaparticle row 35.
    let Component::Metaparticle(butterfly) = &sections[1].rows[35] else {
        return Err("metaparticle row".into());
    };
    assert_eq!(
        (
            butterfly.component.as_str(),
            butterfly.death_component.as_str()
        ),
        ("butterflyMonarch", "")
    );
    let Component::Sequence(sequence) = &sections[3].rows[0] else {
        return Err("sequence row".into());
    };
    assert!(!sequence.elements.is_empty());
    Ok(())
}

#[test]
fn a_decal_command_asks_for_a_decal_row() {
    // The synthetic library has no row of kind 3, so its command is bad data
    // and no longer a part that nothing can read.
    let error = particle_effect(&synthetic_swarm(3), "fixture_effect").unwrap_err();
    assert!(matches!(error, Error::Invalid("decal index")), "{error:?}");
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with the installed Swarm library"]
fn installed_brush_marks_have_two_numbered_contours() -> Result<(), Box<dyn std::error::Error>> {
    let game = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").ok_or("game dir")?);
    let package = Package::open(game.join("GameData/Shared/Packages/DeltaBuild0.package"))?;
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == RESOURCE_KEY)
        .ok_or("missing Swarm resource")?;
    let data = package.read(entry)?;
    let library = Library::read(&data)?;
    for name in ["terrainRaiseCirActive", "waterPondCirActive"] {
        let effect = library.effect(name)?.ok_or("missing visual")?;
        let mut sets: Vec<_> = effect.decals.iter().map(|d| d.trailing).collect();
        sets.sort_unstable();
        assert_eq!(sets, [0, 0, 1, 1], "{name}");
        assert!(!effect.emitters.is_empty(), "{name}");
    }
    Ok(())
}
