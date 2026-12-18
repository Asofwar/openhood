//! Staircase clips are directional. Walking style defaults can supply
//! individual controllers missing from a more specific profile.
use super::{clip_speed, cycle::Track, table, Phase, Profile, Table, Unsupported, Variant};
use crate::sim_frame::SimSampleV1;
use oh_world::native_objects::NativeTransform;

#[derive(Clone)]
pub(super) struct Definition {
    pub(super) variant: Variant,
    pub(super) flags: [bool; 3],
}

impl Table {
    fn stairs(&self, spec: [u32; 4], direction: i32) -> Option<Definition> {
        let requested = Profile::requested(spec);
        let best = |style| {
            self.stairs
                .get(&(style, direction))?
                .iter()
                .min_by_key(|r| requested.score(r.variant.profile))
                .cloned()
        };
        let mut base = best(0);
        if spec[0] != 0 {
            if let Some(mut row) = best(spec[0]) {
                if let Some(default) = base.take() {
                    for (phase, index) in default.variant.phases {
                        row.variant.phases.entry(phase).or_insert(index);
                    }
                }
                return Some(row);
            }
        }
        base
    }
}

impl Definition {
    fn track(&self, phase: Phase) -> Result<Track, Unsupported> {
        let index = *self.variant.phases.get(&phase).ok_or(Unsupported)?;
        let track = table()?.cycles[index]
            .track(clip_speed::motion, clip_speed::root, [0.; 3])?
            .ok_or(Unsupported)?;
        if track.duration() > 0. {
            Ok(track)
        } else {
            Err(Unsupported)
        }
    }

    fn first(&self, count: i32) -> (Phase, i32) {
        if count <= 1 && self.variant.phases.contains_key(&Phase::OneStep) {
            return (Phase::OneStep, count);
        }
        if count == 2 && self.variant.phases.contains_key(&Phase::TwoSteps) {
            return (Phase::TwoSteps, 1);
        }
        let skip = if self.flags[1] {
            2
        } else {
            i32::from(self.flags[0])
        };
        (Phase::Start, count.saturating_sub(skip))
    }

    fn biped(&self) -> bool {
        matches!(
            self.variant.profile.species,
            0x100 | 0x10000 | 0x900 | 0xa00 | 0xb00
        )
    }
}

/// Owns the clock for one follower. The shared table keeps only immutable clips.
#[derive(Clone)]
pub(in crate::saved_native_reader) struct StairMotion {
    spec: [u32; 4],
    direction: i32,
    count: i32,
    remaining: i32,
    definition: Definition,
    phase: Phase,
    track: Track,
    clock: f32,
    origin: NativeTransform,
    destination: NativeTransform,
    returning: bool,
}

impl StairMotion {
    pub(in crate::saved_native_reader) fn new(
        spec: [u32; 4],
        mut direction: i32,
        count: i32,
        origin: NativeTransform,
        destination: NativeTransform,
    ) -> Option<Self> {
        let table = table().ok()?;
        let definition = table.stairs(spec, direction).or_else(|| {
            if !matches!(direction, 2 | 3) {
                return None;
            }
            direction = 0;
            table.stairs(spec, direction)
        })?;
        let (phase, remaining) = definition.first(count);
        let track = definition.track(phase).ok()?;
        Some(Self {
            spec,
            direction,
            count,
            remaining,
            definition,
            phase,
            track,
            clock: 0.,
            origin,
            destination,
            returning: false,
        })
    }

    fn transition(&mut self, blocked: impl FnOnce(bool) -> bool) -> Result<bool, Unsupported> {
        use Phase::*;
        let next = match self.phase {
            OneStep | TwoSteps | StopLeft | StopRight => return Ok(false),
            TurnLeft => StepLeft,
            TurnRight => StepRight,
            Start | StepLeft | StepRight => {
                self.remaining -= 1;
                if self.remaining <= 0 {
                    let right = self.phase == StepRight;
                    if blocked(self.returning) {
                        if self.phase == StepLeft {
                            TurnLeft
                        } else {
                            TurnRight
                        }
                    } else if right ^ (!self.definition.biped() && self.definition.flags[1]) {
                        StopLeft
                    } else {
                        StopRight
                    }
                } else if self.phase == StepLeft || self.phase == Start && self.definition.biped() {
                    StepRight
                } else {
                    StepLeft
                }
            }
            _ => return Err(Unsupported),
        };
        self.track = self.definition.track(next)?;
        self.phase = next;
        self.clock = 0.;
        Ok(true)
    }

    // The step displacement is specified in the local horizontal basis.
    // A short stair, stop or turn absorbs the residual at the end of a run.
    fn aim(&mut self, from: NativeTransform) -> Result<NativeTransform, Unsupported> {
        use Phase::*;
        let up = self.direction == 1;
        let biped = self.definition.biped();
        let mut at = from;
        match self.phase {
            TurnLeft | TurnRight => {
                self.direction = i32::from(!up);
                self.definition = table()?
                    .stairs(self.spec, self.direction)
                    .ok_or(Unsupported)?;
                self.returning = !self.returning;
                std::mem::swap(&mut self.origin, &mut self.destination);
                self.remaining = (self.count - self.remaining - 1).max(0);
                at.rotation = at
                    .compose_child(NativeTransform {
                        position: [0.; 3],
                        rotation: [0., 1., 0., 0.],
                        parent: None,
                    })
                    .rotation;
            }
            OneStep | TwoSteps | StopLeft | StopRight => {
                at = self.destination;
            }
            Start | StepLeft | StepRight => {
                let (rise, run) = match (self.phase, up, biped) {
                    (Start, true, true) => (0., 0.485),
                    (Start, true, false) => (0., 0.126),
                    (Start, false, _) => (-0.187, 0.597),
                    (_, true, _) => (0.187, 0.25),
                    (_, false, _) => (-0.187, 0.25),
                };
                at = from.compose_child(NativeTransform {
                    position: [0., rise, run],
                    rotation: [0., 0., 0., 1.],
                    parent: None,
                });
            }
            _ => return Err(Unsupported),
        }
        Ok(at)
    }

    pub(in crate::saved_native_reader) fn returning(&self) -> bool {
        self.returning
    }

    pub(in crate::saved_native_reader) fn tick(
        &mut self,
        seconds: f32,
        from: &mut NativeTransform,
        goal: &mut Option<NativeTransform>,
        blocked: impl Fn(bool) -> bool,
        samples: &mut Vec<SimSampleV1>,
    ) -> Result<(NativeTransform, bool), Unsupported> {
        let mut budget = seconds * 1.5;
        loop {
            let start = *from;
            let end = match *goal {
                Some(end) => end,
                None => {
                    let end = self.aim(start)?;
                    *goal = Some(end);
                    end
                }
            };
            let duration = self.track.duration();
            let dt = budget.min(duration - self.clock);
            self.clock = (self.clock + dt).min(duration);
            samples.clear();
            let mut delta = self.track.frame(0., self.clock, samples)?;
            let mirror = self.definition.flags[2]
                && matches!(self.phase, Phase::StopLeft | Phase::StopRight);
            if mirror {
                delta.position[0] = -delta.position[0];
                delta.rotation[1] = -delta.rotation[1];
                delta.rotation[2] = -delta.rotation[2];
            }
            for sample in samples.iter_mut() {
                sample.priority = 10_000;
            }
            if self.clock < duration {
                let fraction = self.clock / duration;
                let mut pose = start.compose_child(NativeTransform {
                    position: delta.position,
                    rotation: delta.rotation,
                    parent: None,
                });
                let mut full = self.track.movement();
                if mirror {
                    full.position[0] = -full.position[0];
                }
                let final_pose = start.compose_child(NativeTransform {
                    position: full.position,
                    rotation: full.rotation,
                    parent: None,
                });
                for i in 0..3 {
                    pose.position[i] += (end.position[i] - final_pose.position[i]) * fraction;
                }
                return Ok((pose, false));
            }
            *from = end;
            *goal = None;
            if !self.transition(&blocked)? {
                return Ok((end, true));
            }
            budget -= dt;
            if budget <= 0. {
                return Ok((end, false));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directional_profiles_preserve_short_stairs_and_default_steps() {
        let bytes=br#"<LocomotionConfig>
            <Defaults><Variant direction="up" stepLeft="base_left"/></Defaults>
            <Style name="Climb"><Variant direction="up" oneStep="short" twoSteps="pair" skipTwoStairSteps="true"/></Style>
        </LocomotionConfig>"#;
        let table = Table::read(bytes, u32::MAX, |_| true).unwrap();
        let spec = [super::super::name_hash("Climb"), 32, 4096, 256];
        assert!(table.stairs(spec, 0).is_none());
        let row = table.stairs(spec, 1).unwrap();
        assert_eq!(row.first(1), (Phase::OneStep, 1));
        assert_eq!(row.first(2), (Phase::TwoSteps, 1));
        assert_eq!(row.first(10), (Phase::Start, 8));
        assert!(row.variant.phases.contains_key(&Phase::StepLeft));
    }
}
