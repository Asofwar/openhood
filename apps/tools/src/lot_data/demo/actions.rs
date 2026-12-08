use anyhow::{Context, Result};
use glam::Vec2;
use oh_anim::demo::Motion;
use oh_sim::{
    interactions::{Action, ActionTarget, Cue, InteractionScene},
    locomotion::Walker,
    navigation::{Location, Navigation},
    needs::NeedsProfile,
};
use oh_world::lot::LotSpec;

use super::NAVIGATION_ROUTE;

/// Authored Courtyard actor ID.
pub const ACTOR: u32 = 1;
/// Rest action and its bench placement.
pub const REST: (u32, u32) = (1, 11);
/// Water action and its planter placement.
pub const WATER: (u32, u32) = (2, 8);

/// Loads Courtyard's authored rates, thresholds and decision weights.
pub fn needs_profile() -> Result<NeedsProfile> {
    NeedsProfile::from_json(include_str!("../../../demo/courtyard/needs.json"))
}

const ACTIONS: [Action; 2] = [
    Action {
        id: REST.0,
        motion: Motion::Sit,
        ticks: 200,
        cue_tick: 50,
        cue: Cue::Bench,
        source: include_str!("../../../demo/courtyard/rest.lua"),
    },
    Action {
        id: WATER.0,
        motion: Motion::Tend,
        ticks: 150,
        cue_tick: 45,
        cue: Cue::Watering,
        source: include_str!("../../../demo/courtyard/water.lua"),
    },
];

/// Creates the playable Courtyard actor and two targets on the authored lot.
pub fn scene(lot: &LotSpec, nav: &Navigation) -> Result<InteractionScene> {
    let mut scene = InteractionScene::new(&ACTIONS)?;
    scene.add_actor(ACTOR, Walker::courtyard(nav, NAVIGATION_ROUTE[0])?, 35)?;
    let placement = |id| {
        lot.objects
            .iter()
            .find(|object| object.id == id)
            .context("Courtyard action object missing")
    };
    let bench = placement(REST.1)?;
    let center = Vec2::new(bench.position[0], bench.position[2]);
    let front = -Vec2::new(bench.yaw.sin(), bench.yaw.cos());
    scene.add_target(ActionTarget {
        id: bench.id,
        action: REST.0,
        approaches: vec![Location::new(
            bench.level,
            (center + front * 0.87).to_array(),
        )],
        facing: (center + front * 2.).to_array(),
        anchor: Some([center.x + front.x * 0.14, 0.22, center.y + front.y * 0.14]),
        care: 0,
    })?;
    let planter = placement(WATER.1)?;
    let center = Vec2::new(planter.position[0], planter.position[2]);
    scene.add_target(ActionTarget {
        id: planter.id,
        action: WATER.0,
        approaches: [-1., 1.]
            .map(|side| Location::new(planter.level, (center + Vec2::Y * 0.88 * side).to_array()))
            .into(),
        facing: center.to_array(),
        anchor: None,
        care: 20,
    })?;
    Ok(scene)
}
