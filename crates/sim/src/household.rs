use std::collections::BTreeSet;

use anyhow::{ensure, Result};

use crate::{
    interactions::{InteractionScene, SceneCheckpoint, Ticket},
    navigation::Navigation,
    social::SocialAction,
};

/// A stable set of playable members sharing one scene and its object reservations.
pub struct Household {
    id: u32,
    members: BTreeSet<u32>,
    selected: u32,
    scene: InteractionScene,
}

/// Household identity, selected member and simulation checkpoint.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HouseholdCheckpoint {
    id: u32,
    members: BTreeSet<u32>,
    selected: u32,
    scene: SceneCheckpoint,
}

impl Household {
    /// Captures the full household state for a save slot.
    pub fn checkpoint(&self) -> HouseholdCheckpoint {
        HouseholdCheckpoint {
            id: self.id,
            members: self.members.clone(),
            selected: self.selected,
            scene: self.scene.checkpoint(),
        }
    }

    /// Consumes an initialized household and restores a checkpoint of the same roster.
    pub fn restore_checkpoint(
        mut self,
        nav: &Navigation,
        saved: HouseholdCheckpoint,
    ) -> Result<Self> {
        ensure!(
            self.id == saved.id && self.members == saved.members,
            "checkpoint belongs to a different household"
        );
        self.select(saved.selected)?;
        self.scene = self.scene.restore_checkpoint(nav, saved.scene)?;
        Ok(self)
    }

    /// Binds playable actors in a scene to one household and chooses the initial member.
    pub fn new(
        id: u32,
        members: impl IntoIterator<Item = u32>,
        selected: u32,
        scene: InteractionScene,
    ) -> Result<Self> {
        ensure!(id > 0, "household ID must be nonzero");
        let mut known = BTreeSet::new();
        for member in members {
            ensure!(scene.walker(member).is_some(), "unknown member {member}");
            ensure!(known.insert(member), "duplicate member {member}");
        }
        ensure!(known.contains(&selected), "selected actor is not a member");
        Ok(Self {
            id,
            members: known,
            selected,
            scene,
        })
    }

    /// Returns the stable household ID.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Returns playable member IDs in ascending order.
    pub fn members(&self) -> impl Iterator<Item = u32> + '_ {
        self.members.iter().copied()
    }

    /// Returns the member who receives player commands.
    pub fn selected(&self) -> u32 {
        self.selected
    }

    /// Selects a playable member without modifying any actor's queue.
    pub fn select(&mut self, id: u32) -> Result<()> {
        ensure!(self.members.contains(&id), "actor is not a member");
        self.selected = id;
        Ok(())
    }

    /// Queues an action for the selected member at player priority.
    pub fn enqueue_selected(&mut self, action: u32, target: u32) -> Result<Ticket> {
        self.scene.enqueue(self.selected, action, target)
    }

    /// Queues a social action from the selected member to an available actor.
    pub fn enqueue_social_selected(&mut self, peer: u32, action: SocialAction) -> Result<Ticket> {
        self.scene.enqueue_social(self.selected, peer, action)
    }

    /// Cancels requests for the selected member.
    pub fn stop_selected(&mut self) {
        self.scene.stop(self.selected);
    }

    /// Controls future autonomous decisions for the selected member.
    pub fn set_selected_autonomy(&mut self, enabled: bool) -> Result<()> {
        self.scene.set_autonomy(self.selected, enabled)
    }

    /// Returns the shared scene for inspection.
    pub fn scene(&self) -> &InteractionScene {
        &self.scene
    }

    /// Returns the shared scene so the host can advance it and process events.
    pub fn scene_mut(&mut self) -> &mut InteractionScene {
        &mut self.scene
    }
}
