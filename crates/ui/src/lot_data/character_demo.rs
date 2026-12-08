use std::time::Duration;

use anyhow::{ensure, Context, Result};
use glam::{Mat4, Vec3};
use oh_audio::{demo_bank, Listener, Mixer, FRAMES_PER_TICK};
use oh_sim::{
    interactions::{AudioEvent, AudioEventKind, Cue, EventKind, InteractionScene, Outcome, Phase},
    locomotion::WalkState,
    navigation::Navigation,
};
use oh_world::lot::{CharacterFrame, LotScene, LotSpec};

use super::{
    audio,
    demo::{
        self,
        actions::{self, ACTOR, REST, WATER},
    },
};

/// The same simulation configuration used by the native viewer and scripted replay.
pub struct CourtyardSession {
    pub nav: Navigation,
    pub interactions: InteractionScene,
}

impl CourtyardSession {
    /// Builds navigation and scripts on the supplied authored ECS lot snapshot.
    pub fn new(lot: &LotSpec, autonomous: bool) -> Result<Self> {
        let nav = demo::courtyard_navigation(lot)?;
        let mut interactions = actions::scene(lot, &nav)?;
        interactions.configure_needs(ACTOR, actions::needs_profile()?, autonomous)?;
        Ok(Self { nav, interactions })
    }

    /// Steps exactly once at the simulation rate.
    pub fn tick(&mut self) -> Result<()> {
        self.interactions.tick(&self.nav, oh_script::evaluate)
    }

    /// Consumes elapsed time while preserving the simulation's fixed tick.
    pub fn advance(&mut self, elapsed: Duration) -> Result<()> {
        self.interactions
            .advance(&self.nav, elapsed, oh_script::evaluate)
    }

    /// Extracts an interpolated presentation snapshot from the fixed-step simulation.
    pub fn capture(&self) -> Result<CharacterFrame> {
        capture_actor(&self.interactions, ACTOR, 1.)
    }
}

/// Extracts an interpolated render snapshot for an actor present on the lot.
pub fn capture_actor(scene: &InteractionScene, id: u32, scale: f32) -> Result<CharacterFrame> {
    let actor = scene.walker(id).context("Courtyard actor missing")?;
    let frame = scene.frame(id)?;
    let model = Mat4::from_scale_rotation_translation(
        Vec3::splat(scale),
        glam::Quat::from_rotation_y(frame.yaw),
        frame.position,
    );
    Ok(CharacterFrame {
        id,
        tick: scene.tick_index(),
        level: actor.current().level,
        position: frame.position.to_array(),
        palette: frame
            .pose
            .skinning()
            .iter()
            .map(|matrix| (model * *matrix).to_cols_array())
            .collect(),
    })
}

/// Compact audio diagnostics that do not depend on an attached output device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioCounts {
    pub steps: u64,
    pub bench: u64,
    pub water: u64,
    pub stops: u64,
}

impl AudioCounts {
    /// Records one fixed-tick scene event.
    pub fn observe(&mut self, event: AudioEvent) {
        match event.kind {
            AudioEventKind::Step => self.steps += 1,
            AudioEventKind::Interaction {
                cue: Cue::Bench, ..
            } => self.bench += 1,
            AudioEventKind::Interaction {
                cue: Cue::Watering, ..
            } => self.water += 1,
            AudioEventKind::Stop(_) => self.stops += 1,
        }
    }
}

/// Verification counters from one complete replay.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DemoSummary {
    pub ticks: u64,
    pub level_reached: u32,
    pub door_crossed: bool,
    pub transition_crossed: bool,
    pub completed: usize,
    pub cancelled: usize,
    pub initial_energy: u32,
    pub final_energy: u32,
    pub final_engagement: u32,
    pub plant_care: u8,
    pub final_palette_joints: usize,
    pub audio: AudioCounts,
    pub mixed_frames: u64,
    pub audible_frames: u64,
}

/// Deterministic diagnostics from a fresh scene and its silent audio output.
#[derive(Debug, PartialEq, Eq)]
pub struct DemoTrace {
    pub lines: Vec<String>,
    pub summary: DemoSummary,
}

struct Replay {
    lot: LotScene,
    session: CourtyardSession,
    mixer: Mixer,
    trace: DemoTrace,
    completed: Vec<u64>,
    cancelled: Vec<u64>,
}

/// Runs the published route, cancellation and both interactions with no audio or GPU device.
pub fn verify() -> Result<DemoTrace> {
    let mut lot = LotScene::default();
    lot.replace(demo::courtyard())?;
    let spec = lot.snapshot().context("Courtyard ECS lot missing")?;
    let session = CourtyardSession::new(&spec, false)?;
    let initial_energy = session
        .interactions
        .need_values(ACTOR)
        .context("missing needs")?
        .energy_milli;
    let mut replay = Replay {
        lot,
        session,
        mixer: Mixer::new(demo_bank()?, 16, Listener::default())?,
        trace: DemoTrace {
            lines: vec![format!(
                "tick=0 spawn actor={ACTOR} energy_milli={initial_energy}"
            )],
            summary: DemoSummary {
                initial_energy,
                ..Default::default()
            },
        },
        completed: Vec::new(),
        cancelled: Vec::new(),
    };
    let gallery = demo::NAVIGATION_ROUTE[1];
    replay
        .session
        .interactions
        .walk_to(&replay.session.nav, ACTOR, &[gallery])?;
    replay.until("walk from entrance to gallery", |replay| {
        !replay.session.interactions.needs_ticks()
    })?;
    let reached = replay.actor().current();
    ensure!(
        reached.level == gallery.level
            && reached
                .position
                .abs_diff_eq(Vec3::new(gallery.xz[0], 3.12, gallery.xz[1]), 1e-4)
            && replay.trace.summary.door_crossed
            && replay.trace.summary.transition_crossed,
        "the actor did not cross the entrance and reach the gallery"
    );
    replay.trace.summary.level_reached = reached.level;
    replay.note("arrived at gallery on level 2");
    let gallery_position = replay.actor().current().position;

    let ticket = replay.session.interactions.enqueue(ACTOR, REST.0, REST.1)?;
    replay.until("start approaching the bench", |replay| {
        replay.session.interactions.phase(ACTOR) == Some((ticket, Phase::Approaching))
            && replay.actor().current().position.distance(gallery_position) > 0.35
    })?;
    let energy_before_cancel = replay
        .session
        .interactions
        .need_values(ACTOR)
        .unwrap()
        .energy_milli;
    ensure!(
        replay.session.interactions.cancel(ACTOR, ticket),
        "approach could not be cancelled"
    );
    replay.until("stop after a cancelled approach", |replay| {
        !replay.session.interactions.needs_ticks()
    })?;
    ensure!(
        replay.cancelled == [ticket]
            && replay.completed.is_empty()
            && replay.session.interactions.reserved_by(REST.1).is_none()
            && replay
                .session
                .interactions
                .need_values(ACTOR)
                .unwrap()
                .energy_milli
                <= energy_before_cancel,
        "cancelled approach retained a reservation or applied its effects"
    );

    let rest = replay.session.interactions.enqueue(ACTOR, REST.0, REST.1)?;
    let water = replay
        .session
        .interactions
        .enqueue(ACTOR, WATER.0, WATER.1)?;
    replay.until("complete rest and plant care", |replay| {
        !replay.session.interactions.needs_ticks()
    })?;
    let scene = &replay.session.interactions;
    ensure!(
        replay.completed == [rest, water]
            && scene.phase(ACTOR).is_none()
            && scene.queued(ACTOR) == 0
            && scene.reserved_by(REST.1).is_none()
            && scene.reserved_by(WATER.1).is_none()
            && replay.actor().current().state == WalkState::Idle,
        "interactions did not return to idle"
    );
    let values = scene.need_values(ACTOR).context("missing final needs")?;
    let frame = replay
        .lot
        .character(ACTOR)
        .context("missing final ECS character")?;
    let summary = &mut replay.trace.summary;
    summary.completed = replay.completed.len();
    summary.cancelled = replay.cancelled.len();
    summary.final_energy = values.energy_milli;
    summary.final_engagement = values.engagement_milli;
    summary.plant_care = scene.care(WATER.1).context("planter missing")?;
    summary.final_palette_joints = frame.palette.len();
    summary.ticks = frame.tick;
    summary.mixed_frames = replay.mixer.frame();
    ensure!(
        summary.final_energy > summary.initial_energy
            && summary.plant_care == 55
            && summary.audio.bench == 1
            && summary.audio.water == 1
            && summary.audio.stops == 1
            && summary.audio.steps > 0
            && summary.audible_frames > 0
            && summary.mixed_frames == summary.ticks * FRAMES_PER_TICK
            && summary.final_palette_joints == 16,
        "wrong final needs, audio or render state"
    );
    replay.trace.lines.push(format!("summary {summary:?}"));
    Ok(replay.trace)
}

impl Replay {
    fn actor(&self) -> &oh_sim::locomotion::Walker {
        self.session
            .interactions
            .walker(ACTOR)
            .expect("Courtyard actor")
    }

    fn note(&mut self, text: &str) {
        self.trace.lines.push(format!(
            "tick={} {text}",
            self.session.interactions.tick_index()
        ));
    }

    fn until(&mut self, label: &str, done: impl Fn(&Self) -> bool) -> Result<()> {
        for _ in 0..2_400 {
            self.tick()?;
            if done(self) {
                return Ok(());
            }
        }
        anyhow::bail!("Courtyard replay timed out waiting to {label}");
    }

    fn tick(&mut self) -> Result<()> {
        let previous = self.actor().current().position;
        let previous_level = self.actor().current().level;
        let previous_link = self.actor().current().transition;
        self.session.tick()?;
        self.lot.publish_character(self.session.capture()?)?;
        let current = self.actor().current();
        let position = current.position;
        let level = current.level;
        let link = current.transition;
        if !self.trace.summary.door_crossed
            && previous_level == 1
            && level == 1
            && previous.z >= 13.
            && position.z < 13.
            && (11.2..=12.8).contains(&position.x)
        {
            self.trace.summary.door_crossed = true;
            self.note("crossed the south wall at its door");
        }
        if previous_link != link {
            if let Some(link) = link {
                self.note(&format!("entered transition {link}"));
            } else if let Some(link) = previous_link {
                if previous_level != level {
                    self.trace.summary.transition_crossed = true;
                }
                self.note(&format!("left transition {link} on level {level}"));
            }
        }
        let scene = &mut self.session.interactions;
        for event in scene.take_events() {
            self.trace.lines.push(format!(
                "tick={} ticket={} action={} target={} {:?}",
                event.tick, event.ticket, event.action, event.target, event.kind
            ));
            match event.kind {
                EventKind::Finished(Outcome::Completed) => self.completed.push(event.ticket),
                EventKind::Finished(Outcome::Cancelled) => self.cancelled.push(event.ticket),
                EventKind::Finished(outcome) => anyhow::bail!("replay action failed: {outcome:?}"),
                _ => {}
            }
        }
        for event in scene.take_need_events() {
            self.trace.lines.push(format!(
                "tick={} needs {:?} {:?}",
                event.tick, event.values, event.kind
            ));
        }
        for event in scene.take_audio_events() {
            self.trace.summary.audio.observe(event);
            let (frame, command) = audio::cue(event);
            if event.kind != AudioEventKind::Step {
                self.trace.lines.push(format!(
                    "tick={} audio_frame={frame} {:?}",
                    event.tick, event.kind
                ));
            }
            ensure!(
                self.mixer.schedule(frame, command),
                "replay mixer rejected event"
            );
        }
        let mut buffer = [[0.; 2]; FRAMES_PER_TICK as usize];
        self.mixer.render(&mut buffer);
        self.trace.summary.audible_frames += buffer
            .iter()
            .filter(|frame| frame[0] != 0. || frame[1] != 0.)
            .count() as u64;
        Ok(())
    }
}
