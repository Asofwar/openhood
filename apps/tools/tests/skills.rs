use oh_sim::{
    interactions::{EventKind, Outcome},
    locomotion::Walker,
    navigation::Location,
};
use oh_tools::lot_data::demo::{self, actions};

#[test]
fn gardening_progress_is_independent_and_reduces_the_cost_after_the_threshold() -> anyhow::Result<()>
{
    let lot = demo::courtyard();
    let nav = demo::courtyard_navigation(&lot)?;
    let replay = || -> anyhow::Result<_> {
        let mut scene = actions::scene(&lot, &nav)?;
        let first = actions::ACTOR;
        let second = 2;
        scene.add_actor(
            second,
            Walker::courtyard(&nav, Location::new(1, [13., 15.]))?,
            35,
        )?;
        scene.configure_gardening(first, actions::WATER.0)?;
        scene.configure_gardening(second, actions::WATER.0)?;
        let (water, planter) = actions::WATER;

        let cancelled = scene.enqueue(first, water, planter)?;
        scene.tick(&nav, oh_script::evaluate)?;
        assert!(scene.cancel(first, cancelled));
        scene.tick(&nav, oh_script::evaluate)?;
        assert_eq!(scene.gardening(first).unwrap().points, 0);

        let mut costs = Vec::new();
        for count in 1..=8 {
            let ticket = scene.enqueue(first, water, planter)?;
            let before = scene.energy(first).unwrap();
            let mut completed = false;
            for _ in 0..1_200 {
                scene.tick(&nav, oh_script::evaluate)?;
                if scene.take_events().iter().any(|event| {
                    event.ticket == ticket && event.kind == EventKind::Finished(Outcome::Completed)
                }) {
                    completed = true;
                    break;
                }
            }
            assert!(completed);
            costs.push(before - scene.energy(first).unwrap());
            let skill = scene.gardening(first).unwrap();
            assert_eq!(skill.points, (count * 10).min(60));
            assert_eq!(
                skill.level,
                if count < 3 {
                    0
                } else if count < 6 {
                    1
                } else {
                    2
                }
            );
        }
        assert_eq!(costs, [4, 4, 4, 2, 2, 2, 0, 0]);
        assert_eq!(scene.gardening(second).unwrap().points, 0);
        let events = scene.take_skill_events();
        assert_eq!(events.len(), 2);
        assert_eq!((events[0].level, events[0].points), (1, 30));
        assert_eq!((events[1].level, events[1].points), (2, 60));
        Ok(events)
    };
    assert_eq!(replay()?, replay()?);
    Ok(())
}
