use std::{path::PathBuf, time::Instant};

use anyhow::{ensure, Context, Result};
use clap::{Parser, ValueEnum};
use oh_sim::{
    clock::{GameSpeed, MINUTES_PER_DAY},
    interactions::{EventKind, InteractionScene, RequestAction},
    social::SocialAction,
};
use oh_ui::lot_data::{demo::actions, household_demo::HouseholdSession};

const MIRA: u32 = actions::ACTOR;
const ROWAN: u32 = 2;
const MORNING: u64 = 7 * 60 + 30;
const CHECKPOINT: u64 = MINUTES_PER_DAY + 17 * 60 + 15;
const FINAL_MINUTE: u64 = 3 * MINUTES_PER_DAY;
const CLOCK_SAMPLE_TICKS: u64 = 60;

#[derive(Clone, Copy, ValueEnum)]
enum Mode {
    Run,
    Resume,
}

#[derive(Parser)]
#[command(about = "Verify three days of the authored Courtyard household")]
struct Args {
    /// Start at Monday 07:30, or resume from the Tuesday checkpoint.
    #[arg(value_enum)]
    mode: Mode,
    #[arg(long, value_name = "FILE")]
    checkpoint: PathBuf,
    #[arg(long, value_name = "FILE")]
    final_save: PathBuf,
    /// Report CPU tick timing to stderr without changing the event log.
    #[arg(long)]
    timing: bool,
}

fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(
        args.checkpoint != args.final_save,
        "use two different save paths"
    );
    let session = match args.mode {
        Mode::Run => HouseholdSession::new_at(None, MORNING)?,
        Mode::Resume => HouseholdSession::load(&args.checkpoint)?,
    };
    let mut replay = Replay {
        session,
        samples: args.timing.then(Vec::new),
    };

    if matches!(args.mode, Mode::Run) {
        replay.start()?;
        replay.until(CHECKPOINT)?;
        replay.session.household.select(ROWAN)?;
        replay.session.household.set_selected_autonomy(false)?;
        let ticket = replay.object(actions::WATER)?;
        println!("command minute={CHECKPOINT} actor={ROWAN} water ticket={ticket}");
        replay.session.save(&args.checkpoint)?;
        println!("checkpoint minute={CHECKPOINT}");
    }

    let scene = replay.session.household.scene();
    ensure!(
        replay.minute()? == CHECKPOINT
            && scene
                .calendar()
                .is_some_and(|clock| clock.speed() == GameSpeed::Fast)
            && replay.session.household.selected() == ROWAN
            && scene.autonomy(ROWAN) == Some(false)
            && scene.requests(ROWAN).any(|request| {
                matches!(request.action, RequestAction::Object(id) if id == actions::WATER.0)
                    && request.phase.is_none()
                    && !request.cancelled
            }),
        "expected the Tuesday checkpoint with Rowan selected and watering queued"
    );
    replay.until(MINUTES_PER_DAY + 18 * 60)?;
    replay.autonomy(ROWAN, true)?;
    replay.until(2 * MINUTES_PER_DAY + 17 * 60 + 30)?;
    replay.autonomy(MIRA, false)?;
    replay.autonomy(ROWAN, false)?;
    replay.session.household.select(ROWAN)?;
    let ticket = replay
        .session
        .household
        .enqueue_social_selected(MIRA, SocialAction::Disagree)?;
    println!(
        "command minute={} actor={ROWAN} disagree ticket={ticket}",
        replay.minute()?
    );
    replay.until(2 * MINUTES_PER_DAY + 19 * 60)?;
    replay.autonomy(MIRA, true)?;
    replay.autonomy(ROWAN, true)?;
    replay.until(FINAL_MINUTE)?;
    println!(
        "finished minute={FINAL_MINUTE} tick={}",
        replay.session.household.scene().tick_index()
    );
    replay.session.save(&args.final_save)?;
    replay.report_timing();
    Ok(())
}

struct Replay {
    session: HouseholdSession,
    samples: Option<Vec<u64>>,
}

impl Replay {
    fn start(&mut self) -> Result<()> {
        println!("start minute={MORNING} tuning=authored actors={MIRA},{ROWAN}");
        self.autonomy(MIRA, false)?;
        self.autonomy(ROWAN, false)?;
        self.session.household.select(MIRA)?;
        self.set_speed(GameSpeed::Paused)?;
        let cancelled = self.object(actions::REST)?;
        ensure!(
            self.session.household.scene_mut().cancel(MIRA, cancelled),
            "cannot cancel the queued rest"
        );
        let greeting = self
            .session
            .household
            .enqueue_social_selected(ROWAN, SocialAction::Greet)?;
        println!("command minute={MORNING} actor={MIRA} cancel={cancelled} greet={greeting}");
        self.check_clock(GameSpeed::Paused, "paused", 0, 0)?;
        self.check_clock(GameSpeed::Normal, "normal", 1, CLOCK_SAMPLE_TICKS)?;
        self.check_clock(GameSpeed::Fast, "fast", 4, CLOCK_SAMPLE_TICKS)?;
        self.until(7 * 60 + 50)?;
        self.autonomy(MIRA, true)?;
        self.autonomy(ROWAN, true)?;
        Ok(())
    }

    fn check_clock(
        &mut self,
        speed: GameSpeed,
        label: &str,
        minutes: u64,
        ticks: u64,
    ) -> Result<()> {
        self.set_speed(speed)?;
        let before = self.minute()?;
        let initial_tick = self.session.household.scene().tick_index();
        let mut events = Vec::new();
        for _ in 0..CLOCK_SAMPLE_TICKS {
            self.step(&mut events)?;
        }
        let minute_delta = self.minute()? - before;
        let tick_delta = self.session.household.scene().tick_index() - initial_tick;
        ensure!(
            (minute_delta, tick_delta) == (minutes, ticks),
            "unexpected clock rate at {label}"
        );
        println!("clock {label} ticks={CLOCK_SAMPLE_TICKS} minute_delta={minute_delta} tick_delta={tick_delta}");
        for line in events {
            println!("{line}");
        }
        Ok(())
    }

    fn minute(&self) -> Result<u64> {
        Ok(self
            .session
            .household
            .scene()
            .calendar()
            .context("missing calendar")?
            .minute())
    }

    fn set_speed(&mut self, speed: GameSpeed) -> Result<()> {
        self.session
            .household
            .scene_mut()
            .calendar_mut()
            .context("missing calendar")?
            .set_speed(speed);
        Ok(())
    }

    fn autonomy(&mut self, actor: u32, enabled: bool) -> Result<()> {
        self.session.household.select(actor)?;
        self.session.household.set_selected_autonomy(enabled)?;
        println!(
            "command minute={} actor={actor} autonomy={enabled}",
            self.minute()?
        );
        Ok(())
    }

    fn object(&mut self, (action, target): (u32, u32)) -> Result<u64> {
        self.session.household.enqueue_selected(action, target)
    }

    fn until(&mut self, minute: u64) -> Result<()> {
        let mut events = Vec::new();
        while self.minute()? < minute {
            self.step(&mut events)?;
            for line in events.drain(..) {
                println!("{line}");
            }
        }
        Ok(())
    }

    fn step(&mut self, lines: &mut Vec<String>) -> Result<()> {
        let before = self.minute()?;
        if let Some(samples) = &mut self.samples {
            let start = Instant::now();
            self.session.tick()?;
            let elapsed = start.elapsed();
            if self
                .session
                .household
                .scene()
                .calendar()
                .is_some_and(|clock| clock.speed() != GameSpeed::Paused)
            {
                samples.push(elapsed.as_nanos() as u64);
            }
        } else {
            self.session.tick()?;
        }
        let minute = self.minute()?;
        let scene = self.session.household.scene_mut();
        for event in scene.take_events() {
            if let EventKind::Finished(outcome) = event.kind {
                let action = match event.action {
                    id if id == actions::REST.0 => "Rest",
                    id if id == actions::WATER.0 => "Water",
                    _ => "Unknown",
                };
                lines.push(format!("object minute={minute} tick={} actor={} action={action} origin={:?} outcome={outcome:?} ticket={}", event.tick, event.actor, event.origin, event.ticket));
            }
        }
        for event in scene.take_attendance_events() {
            lines.push(format!(
                "attendance minute={} actor={} event={:?}",
                event.minute, event.actor, event.event
            ));
        }
        for event in scene.take_social_events() {
            lines.push(format!("social action={:?} outcome={:?} relationship={} minute={minute} tick={} actor={} peer={} ticket={}", event.action, event.outcome, event.value, event.tick, event.actor, event.peer, event.ticket));
        }
        for event in scene.take_skill_events() {
            lines.push(format!(
                "skill minute={minute} tick={} actor={} points={} level={}",
                event.tick, event.actor, event.points, event.level
            ));
        }
        scene.take_need_events();
        scene.take_audio_events().for_each(drop);
        scene
            .calendar_mut()
            .context("missing calendar")?
            .take_events()
            .for_each(drop);
        if minute != before && minute % MINUTES_PER_DAY == 0 {
            day_summary(scene, minute, lines)?;
        }
        Ok(())
    }

    fn report_timing(&mut self) {
        if let Some(samples) = &mut self.samples {
            samples.sort_unstable();
            let count = samples.len();
            eprintln!(
                "tick_time_ns count={count} median={} p95={} max={}",
                samples[(count - 1) / 2],
                samples[(count * 95).div_ceil(100) - 1],
                samples[count - 1]
            );
        }
    }
}

fn day_summary(scene: &InteractionScene, minute: u64, lines: &mut Vec<String>) -> Result<()> {
    let day = minute / MINUTES_PER_DAY - 1;
    let relationship = scene
        .relationship(MIRA, ROWAN)
        .context("missing relationship")?;
    for actor in [MIRA, ROWAN] {
        let needs = scene.need_values(actor).context("missing actor needs")?;
        let attendance = scene
            .attendance(actor)
            .context("missing actor attendance")?
            .summary;
        let skill = scene
            .gardening(actor)
            .context("missing gardening progress")?;
        lines.push(format!("day={day} actor={actor} energy_milli={} engagement_milli={} attended={} late={} missed={} credit={} gardening_points={} gardening_level={} relationship={relationship}", needs.energy_milli, needs.engagement_milli, attendance.attended, attendance.late, attendance.missed, attendance.credit, skill.points, skill.level));
    }
    Ok(())
}
