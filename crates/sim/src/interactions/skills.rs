use anyhow::{ensure, Context, Result};

use super::{Actor, InteractionScene, Request, RequestAction, Ticket, World};

const POINTS_PER_COMPLETION: u8 = 10;
const LEVEL_INTERVAL: u8 = 30;
const MAX_POINTS: u8 = 60;

/// Points and derived level of the authored gardening skill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GardeningProgress {
    pub points: u8,
    pub level: u8,
}

/// A new gardening level reached after a completed action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SkillEvent {
    pub tick: u64,
    pub actor: u32,
    pub ticket: Ticket,
    pub points: u8,
    pub level: u8,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Gardening {
    action: u32,
    points: u8,
}

impl Gardening {
    pub(super) fn valid_checkpoint(&self, action_exists: impl FnOnce(u32) -> bool) -> bool {
        self.points <= MAX_POINTS
            && self.points % POINTS_PER_COMPLETION == 0
            && action_exists(self.action)
    }

    fn progress(&self) -> GardeningProgress {
        GardeningProgress {
            points: self.points,
            level: self.points / LEVEL_INTERVAL,
        }
    }
}

impl InteractionScene {
    /// Enables gardening for a known actor and binds advancement to an object action.
    pub fn configure_gardening(&mut self, id: u32, action: u32) -> Result<()> {
        ensure!(
            self.world.actions.contains_key(&action),
            "unknown gardening action"
        );
        let actor = self.actors.get_mut(&id).context("unknown actor")?;
        ensure!(actor.gardening.is_none(), "gardening is already configured");
        ensure!(
            actor.active.is_none() && actor.pending.is_empty(),
            "actor is executing an action"
        );
        actor.gardening = Some(Gardening { action, points: 0 });
        Ok(())
    }

    /// Returns the actor's current gardening progress when enabled.
    pub fn gardening(&self, id: u32) -> Option<GardeningProgress> {
        self.actors
            .get(&id)?
            .gardening
            .as_ref()
            .map(Gardening::progress)
    }

    /// Takes gardening level changes in completion order.
    pub fn take_skill_events(&mut self) -> Vec<SkillEvent> {
        std::mem::take(&mut self.world.skill_events)
    }
}

impl World {
    pub(super) fn complete_gardening(
        &mut self,
        actor_id: u32,
        actor: &mut Actor,
        request: Request,
        energy_delta: i16,
    ) -> i16 {
        let Some(skill) = actor.gardening.as_mut() else {
            return energy_delta;
        };
        if !matches!(request.action, RequestAction::Object(id) if id == skill.action) {
            return energy_delta;
        }

        let previous = skill.progress();
        skill.points = (skill.points + POINTS_PER_COMPLETION).min(MAX_POINTS);
        let progress = skill.progress();
        if progress.level != previous.level {
            self.skill_events.push(SkillEvent {
                tick: self.tick,
                actor: actor_id,
                ticket: request.ticket,
                points: progress.points,
                level: progress.level,
            });
        }
        if energy_delta < 0 {
            (energy_delta + 2 * i16::from(previous.level)).min(0)
        } else {
            energy_delta
        }
    }
}
