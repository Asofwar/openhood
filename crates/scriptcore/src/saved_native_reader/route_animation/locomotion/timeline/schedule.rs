//! Phase transitions for a single follower. Only an expired controller
//! advances its count or changes the current style.

use super::{
    fit, Arc, Ask, ClipAction, Entry, Phase, Playing, Request, Stage, Style, Timeline, Unsupported,
};
use std::f32::consts::FRAC_PI_4;

pub(in super::super) fn turn_time(angle: f32, species: u32) -> Result<f32, Unsupported> {
    // Human turning uses linear interpolation in octants. The time at
    // each boundary follows a quadratic in the number of octants.
    let scale = match species {
        s if super::human(s) => 1.,
        0x200 | 0x600 => 4.,
        _ => 2.5,
    };
    let radians = angle.abs();
    let low = (radians / FRAC_PI_4).floor().min(3.);
    let high = (low + 1.).min(3.);
    let time = |x: f32| {
        // Watercraft have a separate zero-turn cost. Houseboats turn
        // at twenty degrees per second after the first octant.
        if matches!(species, 0x4100 | 0x4200 | 0x4300 | 0xf00) {
            if x == 0. {
                2.
            } else if species == 0xf00 {
                (1.66 * x).min(4.975)
            } else {
                x * 45. / 20.
            }
        } else if x == 0. && scale == 4. {
            0.7
        } else {
            scale * (4. + x * (9. - x)) / 40.
        }
    };
    let span = high * FRAC_PI_4 - low * FRAC_PI_4;
    let fraction = if span > 0. {
        (radians - low * FRAC_PI_4) / span
    } else {
        0.
    };
    let a = f64::from(time(low));
    Ok((a + (f64::from(time(high)) - a) * f64::from(fraction)) as f32)
}

impl Timeline {
    pub(super) fn complete(&mut self, request: Request) -> Result<(), Unsupported> {
        let Some(active) = self.active.take() else {
            return Ok(());
        };
        match active.phase {
            Phase::Cycle => self.played += 1,
            Phase::SpeedInto => self.current += 1,
            Phase::SlowOutOf => self.current -= 1,
            Phase::Stop if self.stopping.is_none() && request.stop.is_none() => {
                self.correct_shortfall(request.remaining)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// An ordinary stop can leave too much path for one final step.
    /// Set out again in the initial style, which decides about the rest as at
    /// the start of a route. Every pass plays its clips, so none is endless
    /// within a frame.
    fn correct_shortfall(&mut self, remaining: f32) -> Result<(), Unsupported> {
        let profile = &self.program.profile;
        if profile.step_length.abs() < 1. / 65536.
            || remaining <= profile.step_length * profile.max_scale
        {
            return Ok(());
        }
        if let Some(last) = self.shortfall {
            let stalled = remaining >= last;
            self.shortfall = (!stalled).then_some(remaining);
            if stalled {
                use std::io::Write;
                let _ = writeln!(
                    std::io::stderr(),
                    "GAIT_STALLED style={:08X} remaining={remaining}",
                    profile.variant.style
                );
            }
        }
        if self.program.base.style != profile.variant.style {
            let program = Arc::make_mut(&mut self.program);
            let cycle = *program.base.phases.get(&Phase::Cycle).ok_or(Unsupported)?;
            program.profile.variant = program.base.clone();
            program.profile.cycle_length = program.table.cycles[cycle].phase(program.measure)?.0;
        }
        self.current = 0;
        self.target = 0;
        self.refit = false;
        self.stage = Stage::Begin;
        Ok(())
    }

    fn finish(&mut self, length: f32) -> Result<(), Unsupported> {
        let axes = [length * self.fit.scale, 0., 0.];
        if self.current > 0 && matches!(self.stopping, Some(0 | 1)) {
            if self.stopping == Some(0)
                && self.select(Phase::Emergency, Style::Interrupt(self.current), axes)?
            {
                return Ok(());
            }
            if self.select(Phase::Stop, Style::Interrupt(self.current), axes)? {
                return Ok(());
            }
        }
        if self.stopping == Some(0) && self.select(Phase::Emergency, Style::Base, axes)? {
            return Ok(());
        }
        self.movement(Phase::Stop, Style::Base, length)
    }

    pub(super) fn stop(&mut self, mode: i32) {
        if self.stopping.is_some_and(|previous| previous <= mode) {
            return;
        }
        self.stopping = Some(mode);
        self.target = 0;
        self.refit = false;
        // At most a turn or a single step has begun.
        if !self.launched || matches!(self.stage, Stage::Begin | Stage::Start) {
            self.stage = Stage::Done;
            self.active = None;
            return;
        }
        // A clip that stops, turns, steps or changes the style plays on.
        let cut = |active: &Playing| matches!(active.phase, Phase::Start | Phase::Cycle);
        if mode < 2 && self.active.as_ref().is_some_and(cut) {
            self.cut();
        }
        if !matches!(self.stage, Stage::Done | Stage::Step | Stage::Align) {
            self.stage = Stage::Slowing;
        }
    }

    fn transitions(&self, start: bool, minimum: bool) -> f32 {
        let p = &self.program.profile;
        let mut length = if start { p.start_length } else { 0. };
        if p.stop {
            length += p.stop_length;
        }
        if self.target > self.current {
            for index in 1..=self.target {
                let item = &p.progression[index];
                let out = if p.stop || minimum {
                    item.slow_out_of
                } else {
                    0.
                };
                if start && !minimum {
                    length += item.speed_into + out;
                } else {
                    length += out;
                    if index > self.current {
                        length += item.speed_into;
                    }
                }
            }
        } else {
            for index in (1..=self.current).rev() {
                if minimum || p.stop || index > self.target {
                    length += p.progression[index].slow_out_of;
                }
            }
        }
        length
    }

    pub(super) fn minimum(&self, start: bool) -> f32 {
        self.shortest(start, self.program.profile.min_scale)
    }

    fn shortest(&self, start: bool, scale: f32) -> f32 {
        (self.transitions(start, true) * scale).max(self.program.profile.step_length)
    }

    /// Horses, deer and grown large dogs need room to turn. The others and
    /// people are never tested.
    fn guarded(&self, request: Request) -> bool {
        let profile = &self.program.profile.variant.profile;
        request.guarded
            && match profile.species {
                0x200 | 0x600 => true,
                0x400 => profile.age != 2,
                _ => false,
            }
    }

    /// Return whether the movement is allowed now. Otherwise the timeline
    /// either waits for the reply or has ended the route.
    fn allowed(&mut self, ask: Ask) -> bool {
        match self.consult(ask) {
            Some(false) => {
                self.refused = true;
                self.stage = Stage::Done;
                false
            }
            reply => reply.is_some(),
        }
    }

    /// The scripts replan when the goal is farther than this. The scale does
    /// not depend on the style, unlike the one that begins a movement.
    fn out_of_reach(&self, request: Request) -> bool {
        request.replans
            && self.entry != Entry::ShortOfRear
            && request.step > self.shortest(self.program.profile.start, 0.5)
    }

    fn plan(&mut self, remaining: f32, start: bool) -> Result<(), Unsupported> {
        if !start {
            while self.target > 0 && self.minimum(false) > remaining {
                self.target -= 1;
            }
            if self.stage == Stage::Begin {
                self.current = self.target;
            }
        }
        let p = &self.program.profile;
        self.fit = fit(
            remaining,
            self.transitions(start, false),
            p.cycle_length,
            [p.min_scale, p.max_scale],
            self.refit
                && !p.progression.is_empty()
                && self.target == 0
                && self.current == 0
                && self.played >= self.fit.cycles,
        )?;
        self.played = 0;
        self.refit = false;
        Ok(())
    }

    fn select(&mut self, phase: Phase, style: Style, axes: [f32; 3]) -> Result<bool, Unsupported> {
        let row = self.program.row(style)?;
        let Some(track) = self.program.track(phase, &row, axes)? else {
            return Ok(false);
        };
        let rate = if phase == Phase::Turn {
            let ratio = track.duration() / turn_time(axes[2], row.profile.species)?;
            if (ratio - 1.).abs() < 1. / 65536. {
                1.
            } else {
                ratio
            }
        } else {
            1.
        };
        let gain = if row.fixed_pose
            && track.length() > 0.
            && (phase != Phase::Stop || self.stopping.is_none())
            && !matches!(phase, Phase::Turn | Phase::Step | Phase::Emergency)
        {
            axes[0] / track.length()
        } else {
            1.
        };
        if !rate.is_finite() || rate <= 0. || !gain.is_finite() {
            return Err(Unsupported);
        }
        self.fresh = false;
        self.launched |= matches!(phase, Phase::Start | Phase::SpeedInto | Phase::Cycle);
        let group = self.group_tracks(phase, style, axes)?;
        let players = std::iter::once(None).chain(group.members().map(Some));
        self.heard
            .extend(players.map(|player| (player, ClipAction::NextGait)));
        self.active = Some(Playing {
            phase,
            track: Arc::new(track),
            group,
            clock: 0.,
            sent: 0,
            rate,
            gain,
        });
        Ok(true)
    }

    fn movement(&mut self, phase: Phase, style: Style, length: f32) -> Result<(), Unsupported> {
        let distance = self.fit.scale * length;
        if !self.select(phase, style, [distance, 0., 0.])? {
            self.start_over();
        }
        Ok(())
    }

    /// With no clip for the next movement the Sim sets out anew in the style
    /// it was asked for, without the transitions between styles. The styles
    /// that follow a stumble need it: nothing leads out of them. A Sim that
    /// cannot set out at all has finished its route.
    fn start_over(&mut self) {
        if self.fresh || self.stopping.is_some() {
            self.stage = Stage::Done;
            return;
        }
        let program = Arc::make_mut(&mut self.program);
        program.base = program.profile.variant.clone();
        program.profile.progression.clear();
        program.profile.target = 0;
        self.current = 0;
        self.target = 0;
        self.played = 0;
        self.refit = false;
        self.fresh = true;
        self.stage = Stage::Begin;
    }

    pub(super) fn schedule(&mut self, request: Request) -> Result<(), Unsupported> {
        if self.refit {
            self.plan(request.remaining, false)?;
        }
        // Each pass either installs a clip, advances to a later state, or
        // ends the route. This also covers styles with no start or stop.
        while self.active.is_none() {
            let p = &self.program.profile;
            match self.stage {
                Stage::Begin => {
                    let start = p.start;
                    let minimum = self.minimum(start);
                    let short = request.remaining < minimum;
                    if short || request.remaining <= 0. {
                        self.entry = if !short {
                            Entry::Arrival
                        } else if request.rear > 0. && request.remaining + request.rear >= minimum {
                            Entry::ShortOfRear
                        } else {
                            Entry::Short
                        };
                        self.stage = Stage::Align;
                        continue;
                    }
                    self.plan(request.remaining, start)?;
                    self.stage = if start { Stage::Start } else { Stage::Walking };
                    let threshold = if super::human(self.program.base.profile.species) {
                        15f32
                    } else {
                        2.
                    };
                    if start && request.initial_turn.abs() > threshold.to_radians() {
                        self.select(Phase::Turn, Style::Base, [0., 0., request.initial_turn])?;
                    }
                }
                Stage::Start => {
                    self.stage = Stage::Walking;
                    self.movement(Phase::Start, Style::Base, p.start_length)?;
                }
                Stage::Walking => {
                    if self.current < self.target {
                        let level = self.current + 1;
                        self.movement(
                            Phase::SpeedInto,
                            Style::Transition(level),
                            p.progression[level].speed_into,
                        )?;
                    } else if self.current > self.target {
                        self.movement(
                            Phase::SlowOutOf,
                            Style::Transition(self.current),
                            p.progression[self.current].slow_out_of,
                        )?;
                    } else if self.played < self.fit.cycles {
                        self.movement(Phase::Cycle, Style::Requested, p.cycle_length)?;
                    } else if !p.stop {
                        self.stage = Stage::Done;
                    } else {
                        self.stage = Stage::Slowing;
                    }
                }
                Stage::Slowing => {
                    if self.current > 0 && self.stopping.unwrap_or(2) == 2 {
                        self.movement(
                            Phase::SlowOutOf,
                            Style::Transition(self.current),
                            p.progression[self.current].slow_out_of,
                        )?;
                        continue;
                    }
                    let length = p.stop_length;
                    self.stage = if self.stopping.is_some() {
                        Stage::Done
                    } else {
                        Stage::Align
                    };
                    self.finish(length)?;
                }
                Stage::Align => {
                    self.stage = Stage::Step;
                    if self.stopping.is_some() || request.final_turn.abs() < 2f32.to_radians() {
                        continue;
                    }
                    if request.last && self.guarded(request) && !self.allowed(Ask::Turn) {
                        return Ok(());
                    }
                    let turn = [0., 0., request.final_turn];
                    if self.select(Phase::Turn, Style::Requested, turn)? {
                        self.entry = Entry::Arrival;
                    }
                }
                Stage::Step => {
                    self.stage = Stage::Done;
                    if self.stopping.is_none() && request.step >= 0.0381 {
                        if self.out_of_reach(request) {
                            // The answer is not used: the route ends either way.
                            self.consult(Ask::OffPath);
                            return Ok(());
                        }
                        // A path short only by the rear offset is aligned in
                        // another way first. That is not modelled, so neither
                        // question is asked there.
                        let direct = self.entry == Entry::Short
                            || self.entry == Entry::Arrival && !request.oriented;
                        if direct && self.guarded(request) && !self.allowed(Ask::Step) {
                            return Ok(());
                        }
                        self.select(
                            Phase::Step,
                            Style::Requested,
                            [request.step, request.heading, request.final_turn],
                        )?;
                    }
                }
                Stage::Done => return Ok(()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::turn_time;
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

    #[test]
    fn turn_time_uses_the_actor_species_and_the_unsigned_angle() {
        let human = turn_time(FRAC_PI_2, 0x100).unwrap();
        for species in [0x300, 0x400, 0x500, 0x700] {
            assert_eq!(turn_time(-FRAC_PI_2, species).unwrap(), human * 2.5);
        }
        for species in [0x200, 0x600] {
            assert_eq!(turn_time(-FRAC_PI_2, species).unwrap(), human * 4.);
            assert!((turn_time(FRAC_PI_4 * 0.5, species).unwrap() - 0.95).abs() < 1e-6);
        }
    }
}
