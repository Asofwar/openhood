use oh_tools::lot_data::character_demo::verify;

#[test]
fn courtyard_replays_the_complete_character_scenario_from_fresh_ecs_worlds() -> anyhow::Result<()> {
    let first = verify()?;
    let second = verify()?;
    assert_eq!(first, second);
    assert_eq!(first.summary.level_reached, 2);
    assert!(first.summary.door_crossed && first.summary.transition_crossed);
    assert_eq!(first.summary.completed, 2);
    assert_eq!(first.summary.cancelled, 1);
    assert_eq!(first.summary.plant_care, 55);
    assert!(first.summary.audio.steps > 20);
    assert_eq!(first.summary.audio.bench, 1);
    assert_eq!(first.summary.audio.water, 1);
    assert_eq!(first.summary.audio.stops, 1);
    assert_eq!(first.summary.mixed_frames, first.summary.ticks * 800);
    assert!(first.summary.audible_frames > 0);
    assert!(first.summary.final_energy > first.summary.initial_energy);
    assert_eq!(first.summary.final_palette_joints, 16);
    Ok(())
}
