//! Staircase clips are directional. Walking style defaults can supply
//! individual controllers missing from a more specific profile.
use super::{clip_speed, cycle::Track, table, Phase, Profile, Table, Unsupported, Variant};
use crate::{saved_sacs::ClipAction, sim_frame::SimSampleV1};
use oh_dbpf::Tgi;
use oh_world::native_objects::NativeTransform;
use std::f32::consts::FRAC_1_SQRT_2;

/// How far beside the lane a dog ends its descent toward a side.
const SIDE_EXIT: f32 = 0.265;

#[derive(Clone)]
pub(super) struct Definition {
    pub(super) variant: Variant,
    pub(super) flags: [bool; 3],
}

impl Table {
    pub(super) fn stairs(&self, spec: [u32; 4], direction: i32) -> Option<Definition> {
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
        self.track_from(table()?, phase, clip_speed::motion, clip_speed::gait)
    }

    pub(super) fn track_from(
        &self,
        table: &Table,
        phase: Phase,
        measure: impl Fn(Tgi, bool) -> Result<clip_speed::Motion, Unsupported>,
        load: impl Fn(Tgi, bool) -> Result<clip_speed::GaitClip, Unsupported>,
    ) -> Result<Track, Unsupported> {
        let index = *self.variant.phases.get(&phase).ok_or(Unsupported)?;
        let track = table.cycles[index]
            .track(measure, load, [0.; 3])?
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
    sent: usize,
    /// What the clips have sent since the caller last asked.
    heard: Vec<ClipAction>,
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
            sent: 0,
            heard: vec![ClipAction::NextGait],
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
        self.sent = 0;
        self.heard.push(ClipAction::NextGait);
        Ok(true)
    }

    // Where a finished clip leaves the Sim. The step displacement is given in
    // the local horizontal basis, and the last clip ends at the destination.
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
            // The end of a pass sets the place and keeps the facing.
            OneStep | TwoSteps => at.position = self.destination.position,
            StopLeft | StopRight => {
                at.position = self.destination.position;
                // A dog that leaves to the side ends beside the lane, turned
                // away from the wall in front of it.
                let side = match self.direction {
                    2 => 1.,
                    3 => -1.,
                    _ => return Ok(at),
                };
                at = at.compose_child(NativeTransform {
                    position: [side * SIDE_EXIT, 0., 0.],
                    rotation: [0., side * FRAC_1_SQRT_2, 0., FRAC_1_SQRT_2],
                    parent: None,
                });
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

    pub(in crate::saved_native_reader) fn take_events(&mut self) -> Vec<ClipAction> {
        std::mem::take(&mut self.heard)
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
            self.track.frame(0., self.clock, samples)?;
            // A side exit reuses the last clip of the other side.
            let mirror = matches!(self.phase, Phase::StopLeft | Phase::StopRight)
                && self.definition.flags[2];
            self.heard
                .extend(self.track.events(&mut self.sent, self.clock));
            for sample in samples.iter_mut() {
                sample.priority = 10_000;
                sample.mirror ^= u32::from(mirror);
            }
            // The clip carries the body along the flight by itself. The Sim
            // stays where the clip began and moves by its length at the end,
            // together with the change to the next clip.
            if self.clock < duration {
                return Ok((start, false));
            }
            *from = end;
            *goal = None;
            if !self.transition(&blocked)? {
                return Ok((end, true));
            }
            budget -= dt;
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

    #[test]
    fn every_clip_of_a_climb_sends_its_events_once() {
        let bytes = br#"<LocomotionConfig><Defaults><Variant direction="up"
            start="s" stepLeft="l" stepRight="r" stopLeft="a" stopRight="b"/>
            </Defaults></LocomotionConfig>"#;
        super::super::use_test_table(Some(bytes));
        let _events = clip_speed::use_test_events(&[(1, 0.), (2, 0.25), (3, 0.75)]);
        let at = |z| NativeTransform {
            position: [0., 0., z],
            rotation: [0., 0., 0., 1.],
            parent: None,
        };
        let (mut from, mut goal) = (at(0.), None);
        let mut motion = StairMotion::new([0, 32, 4096, 0x100], 1, 3, from, at(3.)).unwrap();
        // A climb plays its clips half as fast again.
        let mut climb = |seconds: f32| {
            let step = motion.tick(
                seconds / 1.5,
                &mut from,
                &mut goal,
                |_| false,
                &mut Vec::new(),
            );
            let ids = motion.take_events().into_iter().map(|action| match action {
                ClipAction::NextGait => 0,
                ClipAction::Script { id, .. } => id,
                other => panic!("{other:?}"),
            });
            (ids.collect::<Vec<_>>(), step.unwrap().1)
        };
        assert_eq!(climb(0.125), (vec![0, 1], false));
        assert_eq!(climb(0.125), (vec![2], false));
        assert_eq!(climb(0.125), (vec![], false));
        // The rest of the frame belongs to the next clip.
        assert_eq!(climb(0.25), (vec![3, 0, 1], false));
        let (rest, done) = climb(10.);
        super::super::use_test_table(None);
        assert!(done);
        assert_eq!(rest[..2], [2, 3]);
        assert!(rest[2..].chunks(4).all(|clip| clip == [0, 1, 2, 3]));
    }

    /// The scripts give the far end no facing of its own.
    #[test]
    fn the_end_of_a_pass_keeps_the_facing_and_a_side_exit_turns_it() {
        const PASS: &str = r#"start="s" stepLeft="l" stepRight="r" stopLeft="a" stopRight="b""#;
        let bytes = format!(
            r#"<LocomotionConfig><Defaults>
                <Variant direction="down" {PASS}/>
                <Variant direction="downExitLeft" species="dog" {PASS}/>
                <Variant direction="downExitRight" species="dog" {PASS}/>
            </Defaults></LocomotionConfig>"#
        );
        super::super::use_test_table(Some(bytes.as_bytes()));
        let (sin, cos) = (0.5_f32 * 0.7).sin_cos();
        // The flight runs along (sin 0.7, cos 0.7).
        let from = NativeTransform {
            position: [1., 3., 2.],
            rotation: [0., sin, 0., cos],
            parent: None,
        };
        let to = NativeTransform {
            position: [4., 0., 5.],
            rotation: [0., 0., 0., 1.],
            parent: None,
        };
        let end = |species, direction| {
            let mut motion =
                StairMotion::new([0, 32, 4096, species], direction, 9, from, to).unwrap();
            motion.phase = Phase::StopLeft;
            let end = motion.aim(from).unwrap();
            let ahead = end.compose_child(NativeTransform {
                position: [0., 0., 1.],
                ..to
            });
            let facing = [0, 2].map(|i| ahead.position[i] - end.position[i]);
            (end.position, facing)
        };
        let near = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5);
        let (ahead, left) = ([sin2(), cos2()], [cos2(), -sin2()]);
        let (place, facing) = end(0x100, 0);
        assert!(near(&place, &to.position) && near(&facing, &ahead));
        for (direction, side) in [(2, 1.), (3, -1.)] {
            let (place, facing) = end(0x400, direction);
            let beside = [4. + left[0] * side * 0.265, 0., 5. + left[1] * side * 0.265];
            assert!(near(&place, &beside), "{direction} {place:?}");
            assert!(near(&facing, &left.map(|v| v * side)), "{facing:?}");
        }
        super::super::use_test_table(None);
    }

    /// The body rises inside the clip; moving the Sim as well would carry it
    /// twice as far and throw it back at every change of the clip.
    #[test]
    fn the_sim_moves_only_when_a_clip_of_the_climb_ends() {
        const PASS: &str = r#"start="s" stepLeft="l" stepRight="r" stopLeft="a" stopRight="b""#;
        let bytes = format!(
            r#"<LocomotionConfig><Defaults><Variant direction="up" {PASS}/></Defaults></LocomotionConfig>"#
        );
        super::super::use_test_table(Some(bytes.as_bytes()));
        let mut from = NativeTransform {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            parent: None,
        };
        let to = NativeTransform {
            position: [0., 0.561, 1.5],
            ..from
        };
        let mut motion = StairMotion::new([0, 32, 4096, 0x100], 1, 3, from, to).unwrap();
        let (mut goal, mut samples) = (None, Vec::new());
        // Each test clip lasts half a second, played one and a half times as fast.
        let mut seen = Vec::new();
        loop {
            let (pose, done) = motion
                .tick(1. / 6., &mut from, &mut goal, |_| false, &mut samples)
                .unwrap();
            seen.push([pose.position[1], pose.position[2]]);
            if done {
                break;
            }
            // A change of the clip starts the next one in the same frame.
            assert_eq!(samples.len(), 1);
            assert_eq!(samples[0].seconds, seen.len() as f32 % 2. * 0.25);
        }
        super::super::use_test_table(None);
        let start = [0., 0.];
        let first = [0., 0.485];
        let second = [0.187, 0.735];
        let third = [0.374, 0.985];
        let end = [0.561, 1.5];
        assert_eq!(seen.len(), 8);
        for (seen, wanted) in seen
            .iter()
            .zip([start, first, first, second, second, third, third, end])
        {
            let near = seen.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-5);
            assert!(near, "{seen:?} {wanted:?}");
        }
    }

    /// The left exit of a dog plays the clips of the right one the other way round.
    #[test]
    fn a_mirrored_stop_leaves_the_flight_itself_alone() {
        const PASS: &str = r#"start="s" stepLeft="l" stepRight="r" stopLeft="a" stopRight="b""#;
        let bytes = format!(
            r#"<LocomotionConfig><Defaults>
                <Variant direction="downExitLeft" species="dog" {PASS} mirrorStop="true"/>
                <Variant direction="downExitRight" species="dog" {PASS}/>
            </Defaults></LocomotionConfig>"#
        );
        super::super::use_test_table(Some(bytes.as_bytes()));
        let place = |position| NativeTransform {
            position,
            rotation: [0., 0., 0., 1.],
            parent: None,
        };
        let (from, to) = (place([0., 3., 0.]), place([0., 0., 3.]));
        for (direction, stop) in [(2, 1), (3, 0)] {
            let mut motion =
                StairMotion::new([0, 32, 4096, 0x400], direction, 9, from, to).unwrap();
            for (phase, expected) in [
                (Phase::StepLeft, 0),
                (Phase::StopLeft, stop),
                (Phase::StopRight, stop),
            ] {
                motion.track = motion.definition.track(phase).unwrap();
                motion.phase = phase;
                motion.clock = 0.;
                let mut samples = Vec::new();
                motion
                    .tick(0.01, &mut from.clone(), &mut None, |_| false, &mut samples)
                    .unwrap();
                let mirrors: Vec<_> = samples.iter().map(|sample| sample.mirror).collect();
                assert_eq!(mirrors, [expected], "direction {direction}, {phase:?}");
            }
        }
        super::super::use_test_table(None);
    }

    fn sin2() -> f32 {
        0.7_f32.sin()
    }

    fn cos2() -> f32 {
        0.7_f32.cos()
    }

    /// Every phase that a pass can reach, for each kind of Sim the stair
    /// script lets through, in the installed game.
    #[test]
    #[ignore = "requires installed game packages in OPENHOOD_GAME_DIR"]
    fn installed_stair_passes_have_every_clip() -> anyhow::Result<()> {
        use anyhow::Context;
        use oh_formats::clip;
        use oh_vfs::{GameInstall, Vfs};
        use Phase::*;
        let game = std::path::PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?,
        );
        let products =
            crate::resources::product_flags(|name| game.join(name).join("GameData").is_dir());
        let install = GameInstall::discover(&game)?;
        let temp = tempfile::tempdir()?;
        let vfs = Vfs::with_cache(install.sources().to_vec(), &temp.path().join("index"))?;
        let table = Table::load(&vfs, products).unwrap();
        let load = |key: Tgi| {
            let entry = vfs.get(&key).ok_or(Unsupported)?;
            let data = vfs.read(&entry).map_err(|_| Unsupported)?;
            let parsed = clip::parse_root_motion(&data).map_err(|_| Unsupported)?;
            Ok(clip::Clip { name: "", ..parsed })
        };
        let measure = |key, mirror| clip_speed::evaluate(&load(key)?, mirror);
        let mut gaps = Vec::new();
        for (kind, species, ages, directions) in [
            ("human", 0x100, &[4, 8, 16, 32, 64][..], &[0, 1][..]),
            ("dog", 0x400, &[32, 64], &[0, 1, 2, 3]),
            ("small dog", 0x500, &[32, 64], &[0, 1]),
            ("cat", 0x300, &[32, 64], &[0, 1]),
            ("horse", 0x200, &[32, 64], &[0, 1]),
        ] {
            for style in ["WalkStairs", "HoverboardStairs", "WalkStairsHover"] {
                for (&age, &direction) in ages
                    .iter()
                    .flat_map(|age| directions.iter().map(move |direction| (age, direction)))
                {
                    let name = format!("{style} {kind} age={age} direction={direction}");
                    let spec = [super::super::name_hash(style), age, 4096, species];
                    let Some(row) = table.stairs(spec, direction) else {
                        println!("{name}: no profile");
                        continue;
                    };
                    let mut line = String::new();
                    for phase in [
                        OneStep, TwoSteps, Start, StepLeft, StepRight, StopLeft, StopRight,
                        TurnLeft, TurnRight,
                    ] {
                        let known = row.variant.phases.contains_key(&phase);
                        match row.track_from(&table, phase, measure, |key, _| {
                            load(key).map(clip_speed::GaitClip::from)
                        }) {
                            Ok(track) => {
                                // The body moves inside the clip, not with it.
                                assert_eq!(track.movement().position, [0.; 3]);
                                line += &format!(" {phase:?}={:.2}s", track.duration());
                            }
                            // Only a flight of one or two steps asks for these.
                            Err(_) if !known && matches!(phase, OneStep | TwoSteps) => {}
                            Err(_) => {
                                line += &format!(" {phase:?}=MISSING(listed={known})");
                                gaps.push((name.clone(), phase));
                            }
                        }
                    }
                    println!("{name}: species={:X}{line}", row.variant.profile.species);
                }
            }
        }
        assert!(gaps.is_empty(), "{gaps:?}");
        Ok(())
    }
}
