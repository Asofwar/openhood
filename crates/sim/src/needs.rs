use std::collections::BTreeMap;

use anyhow::{ensure, Result};
use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::{
    interactions::{ActionTarget, Origin, Outcome, Ticket},
    navigation::{Location, Navigation},
};

pub(crate) const UNITS: u32 = 1_000;
pub(crate) const MAX: u32 = 100 * UNITS;

/// The need whose deficit makes an authored action valuable.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Need {
    Energy,
    Engagement,
}

/// Exact needs in thousandths of a point, bounded by zero and 100,000.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct NeedValues {
    pub energy_milli: u32,
    pub engagement_milli: u32,
}

impl NeedValues {
    pub(crate) fn initial(energy: u8, engagement: u8) -> Self {
        Self {
            energy_milli: u32::from(energy) * UNITS,
            engagement_milli: u32::from(engagement) * UNITS,
        }
    }

    fn value(self, need: Need) -> u32 {
        match need {
            Need::Energy => self.energy_milli,
            Need::Engagement => self.engagement_milli,
        }
    }
}

pub(crate) fn effect(value: u32, points: i16) -> u32 {
    value
        .saturating_add_signed(i32::from(points) * UNITS as i32)
        .min(MAX)
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Amounts {
    energy: u32,
    engagement: u32,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    id: u32,
    need: Need,
    threshold: u8,
    weight: u8,
    engagement_delta: i16,
}

/// Versioned parameters for decay, decisions and effects of successful actions.
pub struct NeedsProfile(Profile);

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    version: u8,
    initial: Amounts,
    decay_milli_per_tick: Amounts,
    decision_interval_ticks: u32,
    cancel_cooldown_ticks: u32,
    distance_penalty_per_meter: u32,
    actions: Vec<Rule>,
}

impl Profile {
    fn validate(&mut self) -> Result<()> {
        let profile = self;
        ensure!(profile.version == 1, "unsupported needs profile version");
        ensure!(
            profile.initial.energy <= 100
                && profile.initial.engagement <= 100
                && profile.decay_milli_per_tick.energy <= MAX
                && profile.decay_milli_per_tick.engagement <= MAX
                && profile.decision_interval_ticks > 0
                && profile.cancel_cooldown_ticks > 0,
            "invalid needs profile values"
        );
        profile.actions.sort_unstable_by_key(|rule| rule.id);
        ensure!(
            profile.actions.iter().all(|rule| rule.id > 0
                && rule.threshold <= 100
                && rule.weight > 0
                && (-100..=100).contains(&rule.engagement_delta))
                && profile
                    .actions
                    .windows(2)
                    .all(|pair| pair[0].id != pair[1].id),
            "invalid or duplicate needs rule"
        );
        Ok(())
    }
}

impl NeedsProfile {
    /// Loads and validates independently authored version 1 needs parameters.
    pub fn from_json(json: &str) -> Result<Self> {
        let mut profile: Profile = serde_json::from_str(json)?;
        profile.validate()?;
        Ok(Self(profile))
    }

    /// Applies host-provided initial needs in whole points, in the range zero through 100.
    /// An absent override keeps the authored value for that need.
    pub fn override_initial(&mut self, energy: Option<u8>, engagement: Option<u8>) -> Result<()> {
        ensure!(
            [energy, engagement]
                .into_iter()
                .flatten()
                .all(|value| value <= 100),
            "initial needs exceed 100 points"
        );
        if let Some(energy) = energy {
            self.0.initial.energy = u32::from(energy);
        }
        if let Some(engagement) = engagement {
            self.0.initial.engagement = u32::from(engagement);
        }
        Ok(())
    }

    pub(crate) fn actions(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.actions.iter().map(|rule| rule.id)
    }
}

/// Scoring evidence for the selected action and object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub action: u32,
    pub target: u32,
    pub need: Need,
    pub deficit_milli: u32,
    pub distance_mm: u32,
    pub score: i64,
}

/// Candidate exclusions recorded when a need remains unsatisfied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Exclusions {
    pub missing: usize,
    pub busy: usize,
    pub unreachable: usize,
    pub too_far: usize,
}

/// Explainable result of an action decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Selected(Choice),
    Satisfied,
    Unavailable(Exclusions),
    Player { action: u32, target: u32 },
}

/// Decision or action result in the needs diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NeedEventKind {
    Decision(Decision),
    Finished {
        action: u32,
        target: u32,
        ticket: Ticket,
        outcome: Outcome,
        origin: Origin,
    },
}

/// Exact needs and cause stamped with an authoritative simulation tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NeedEvent {
    pub tick: u64,
    pub actor: u32,
    pub values: NeedValues,
    pub kind: NeedEventKind,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Runtime {
    pub automatic: bool,
    wait: u32,
    profile: Profile,
}

impl Runtime {
    pub(crate) fn validate_checkpoint(
        &mut self,
        action_exists: impl Fn(u32) -> bool,
    ) -> Result<()> {
        self.profile.validate()?;
        ensure!(
            self.profile
                .actions
                .iter()
                .all(|rule| action_exists(rule.id))
                && self.wait
                    <= self
                        .profile
                        .decision_interval_ticks
                        .max(self.profile.cancel_cooldown_ticks),
            "invalid needs runtime checkpoint"
        );
        Ok(())
    }

    pub fn new(profile: NeedsProfile, automatic: bool) -> (Self, NeedValues) {
        let NeedsProfile(profile) = profile;
        let values = NeedValues::initial(
            profile.initial.energy as u8,
            profile.initial.engagement as u8,
        );
        (
            Self {
                automatic,
                wait: 0,
                profile,
            },
            values,
        )
    }

    pub fn decay(&mut self, values: &mut NeedValues) {
        let rates = &self.profile.decay_milli_per_tick;
        values.energy_milli = values.energy_milli.saturating_sub(rates.energy);
        values.engagement_milli = values.engagement_milli.saturating_sub(rates.engagement);
        self.wait = self.wait.saturating_sub(1);
    }

    pub fn set_automatic(&mut self, enabled: bool) {
        self.automatic = enabled;
    }

    pub fn cooldown(&mut self) {
        self.wait = self.wait.max(self.profile.cancel_cooldown_ticks);
    }

    pub fn complete(&self, values: &mut NeedValues, action: u32) {
        if let Some(rule) = self.profile.actions.iter().find(|rule| rule.id == action) {
            values.engagement_milli = effect(values.engagement_milli, rule.engagement_delta);
        }
    }

    pub fn decide(
        &mut self,
        values: NeedValues,
        nav: &Navigation,
        start: Location,
        targets: &BTreeMap<u32, ActionTarget>,
        busy: impl Fn(u32) -> bool,
    ) -> Option<Decision> {
        if !self.automatic || self.wait > 0 {
            return None;
        }
        self.wait = self.profile.decision_interval_ticks;
        let mut exclusions = Exclusions::default();
        let mut candidate: Option<Choice> = None;
        let mut deficient = false;
        for rule in &self.profile.actions {
            let deficit =
                (u32::from(rule.threshold) * UNITS).saturating_sub(values.value(rule.need));
            if deficit == 0 {
                continue;
            }
            deficient = true;
            let mut found = false;
            for target in targets.values().filter(|target| target.action == rule.id) {
                found = true;
                if busy(target.id) {
                    exclusions.busy += 1;
                    continue;
                }
                let Ok(route) = nav.route(start, &target.approaches) else {
                    exclusions.unreachable += 1;
                    continue;
                };
                let distance = route
                    .waypoints()
                    .windows(2)
                    .map(|pair| {
                        Vec3::from_array(pair[0].position)
                            .distance(Vec3::from_array(pair[1].position))
                    })
                    .sum::<f32>();
                let distance_mm = (distance * 1000.).round() as u32;
                let penalty = u64::from(distance_mm)
                    * u64::from(self.profile.distance_penalty_per_meter)
                    / 1000;
                let score = i64::from(deficit) * i64::from(rule.weight) - penalty as i64;
                if score <= 0 {
                    exclusions.too_far += 1;
                    continue;
                }
                let choice = Choice {
                    action: rule.id,
                    target: target.id,
                    need: rule.need,
                    deficit_milli: deficit,
                    distance_mm,
                    score,
                };
                // Sorted rules and targets keep the smallest IDs when scores are equal.
                if candidate.map_or(true, |best| score > best.score) {
                    candidate = Some(choice);
                }
            }
            exclusions.missing += usize::from(!found);
        }
        Some(if let Some(choice) = candidate {
            Decision::Selected(choice)
        } else if deficient {
            Decision::Unavailable(exclusions)
        } else {
            Decision::Satisfied
        })
    }
}
