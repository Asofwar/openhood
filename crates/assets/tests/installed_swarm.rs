use oh_assets::swarm::load_particle_effect;
use oh_vfs::{GameInstall, Vfs};

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with Steam Swarm and particle image resources"]
fn loads_the_original_junk_pile_particle_image() -> anyhow::Result<()> {
    let game = std::path::PathBuf::from(
        std::env::var_os("OPENHOOD_GAME_DIR").expect("OPENHOOD_GAME_DIR is required"),
    );
    let install = GameInstall::discover_with_user_content(&game, None)?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let loaded = load_particle_effect(&vfs, "ep2JunkPileTwinkleSmall")?.expect("missing visual");
    assert_eq!(loaded.effect.components.len(), 5);
    assert_eq!(loaded.textures.len(), 1);
    let texture = &loaded.textures[&loaded.effect.emitters[0].draw.primary];
    assert_eq!(texture.key, "00B2D882:00000000:794456948D5D8EF7".parse()?);
    assert_eq!(
        texture.rgba8.len(),
        (texture.dimensions[0] * texture.dimensions[1] * 4) as usize
    );
    assert!(texture.rgba8.chunks_exact(4).any(|rgba| rgba[3] == 0));
    assert!(texture.rgba8.chunks_exact(4).any(|rgba| rgba[3] != 0));
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with Steam Swarm and particle image resources"]
fn loads_the_original_waterfall_particle_atlas() -> anyhow::Result<()> {
    let game = std::path::PathBuf::from(
        std::env::var_os("OPENHOOD_GAME_DIR").expect("OPENHOOD_GAME_DIR is required"),
    );
    let install = GameInstall::discover_with_user_content(&game, None)?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let loaded = load_particle_effect(&vfs, "ep10PoolWaterfallModern")?.expect("missing visual");
    assert_eq!(loaded.effect.emitters.len(), 7);
    assert_eq!(loaded.textures.len(), 1);
    let texture = &loaded.textures[&loaded.effect.emitters[0].draw.primary];
    assert_eq!(texture.key, "00B2D882:00000000:258D44D0573757FF".parse()?);
    assert_eq!(texture.dimensions[0] % 4, 0);
    assert_eq!(texture.dimensions[1] % 2, 0);
    assert!(texture.rgba8.chunks_exact(4).any(|rgba| rgba[3] != 0));
    Ok(())
}
