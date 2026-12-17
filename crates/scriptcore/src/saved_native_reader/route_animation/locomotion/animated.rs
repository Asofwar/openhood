//! Initial motion phases of an animated Sim body.

use super::{locomotion, name_hash, Motion, Phase, Profile, Table, Tgi, Unsupported, Variant};

pub(super) struct Member {
    style: u32,
    excluded: Vec<u32>,
}

impl From<locomotion::StyleRef> for Member {
    fn from(reference: locomotion::StyleRef) -> Self {
        let mut codes = reference
            .skip_for
            .as_deref()
            .unwrap_or_default()
            .bytes()
            .peekable();
        let mut excluded = Vec::new();
        while let (Some(age), Some(species)) = (codes.next(), codes.next()) {
            let index =
                |bytes: &[u8], code: u8| bytes.iter().position(|&b| b == code.to_ascii_lowercase());
            let Some(age) = index(b"pctyae", age) else {
                break;
            };
            let Some(species) = index(b"uhcdlbr", species) else {
                break;
            };
            excluded.push((2 << age) | ((species as u32 + 1) << 8));
            if codes.next_if_eq(&b',').is_some() {
                while codes.next_if_eq(&b' ').is_some() {}
            }
        }
        Self {
            style: name_hash(&reference.name),
            excluded,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Transition {
    pub(super) style: u32,
    pub(super) speed_into: f32,
    pub(super) slow_out_of: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct Animated {
    pub(super) variant: Variant,
    pub(super) progression: Vec<Transition>,
    pub(super) target: usize,
    pub(super) start_length: f32,
    pub(super) cycle_length: f32,
    pub(super) stop_length: f32,
    pub(super) step_length: f32,
    pub(in super::super) stop_threshold: f32,
    pub(super) min_scale: f32,
    pub(super) max_scale: f32,
    peak_speed: f32,
    pub(super) start: bool,
    pub(super) stop: bool,
    pub(super) backwards: bool,
}

impl Variant {
    pub(super) fn scales(&self) -> (f32, f32) {
        if self.fixed_pose {
            (0.001, 2.)
        } else {
            (0.5, 1.)
        }
    }
}

impl Table {
    pub(super) fn selection(
        &self,
        spec: [u32; 4],
        numeric: bool,
        previous: Option<&Variant>,
    ) -> Result<Variant, Unsupported> {
        let [style, age, gender, _] = spec;
        let defaults = Profile::requested(spec);
        let requested = if numeric {
            // Progressions supply indices. Their recursive defaults lookup
            // still uses the mask interpretation of the same arguments.
            Profile {
                age: if age == 0 { 5 } else { age },
                gender: if gender == 0 { 12 } else { gender },
                species: defaults.species,
            }
        } else {
            defaults
        };
        let base = if style == 0 {
            None
        } else {
            self.choose(0, defaults)
        };
        let row = self.choose(style, requested);
        let mut variant = row.or(base).ok_or(Unsupported)?.clone();
        for source in [base, previous].into_iter().flatten() {
            for (&phase, &index) in &source.phases {
                variant.phases.entry(phase).or_insert(index);
            }
        }
        Ok(variant)
    }

    /// Look up the first progression for each endpoint in turn. A style
    /// can participate in several chains and an exclusion applies to the
    /// member being searched for, not to the whole chain.
    pub(super) fn connects(&self, from: u32, to: u32, mask: u32) -> bool {
        self.progression(from, mask, None).contains(&to)
            || self.progression(to, mask, None).contains(&from)
    }

    pub(super) fn progression(
        &self,
        style: u32,
        mask: u32,
        previous: Option<&Animated>,
    ) -> Vec<u32> {
        if let Some(body) = previous.filter(|old| old.progression.iter().any(|p| p.style == style))
        {
            return body.progression.iter().map(|p| p.style).collect();
        }
        let Some(chain) = self
            .progressions
            .iter()
            .find(|c| c.iter().any(|p| p.style == style))
        else {
            return Vec::new();
        };
        chain
            .iter()
            .filter(|p| {
                p.excluded
                    .iter()
                    .all(|&excluded| mask & excluded != excluded)
            })
            .map(|p| p.style)
            .collect()
    }

    /// The minimum uses the approach and departure of the first style, plus
    /// transitions through the requested one. It never measures the cycle or the
    /// emergency stop, which may be absent before the first route is built.
    pub(super) fn minimum_distance(
        &self,
        spec: [u32; 4],
        measure: impl Fn(Tgi, bool) -> Result<Motion, Unsupported>,
    ) -> Result<f32, Unsupported> {
        let Ok(mut base) = self.selection(spec, false, None) else {
            return Ok(0.);
        };
        let scale = base.scales().0;
        let styles = self.progression(spec[0], spec[1] | spec[3], None);
        let distance = |row: &Variant, phase: Phase| -> Result<f32, Unsupported> {
            let Some(&index) = row.phases.get(&phase) else {
                return Ok(0.);
            };
            let cycle = &self.cycles[index];
            if matches!(phase, Phase::SpeedInto | Phase::SlowOutOf) && cycle.empty() {
                return Ok(0.);
            }
            Ok(cycle.phase(&measure)?.0)
        };
        let mut accelerating = 0.;
        let mut slowing = 0.;
        if let Some(target) = styles
            .iter()
            .rposition(|&s| s == spec[0])
            .filter(|&i| i > 0)
        {
            let resolve = |style, p: Profile, prior: Option<&Variant>| {
                self.selection([style, p.age, p.gender, p.species], true, prior)
            };
            if let Ok(first) = resolve(styles[0], base.profile, Some(&base)) {
                base = first;
            }
            let mut previous = None;
            for &style in &styles[1..=target] {
                if let Ok(row) = resolve(style, base.profile, previous.as_ref()) {
                    accelerating += distance(&row, Phase::SpeedInto)?;
                    slowing += distance(&row, Phase::SlowOutOf)?;
                    previous = Some(row);
                }
            }
        }
        let start = distance(&base, Phase::Start)?;
        let stop = distance(&base, Phase::Stop)?;
        let step = distance(&base, Phase::Step)?;
        let step = if step == f32::MAX { 0. } else { step };
        Ok(((slowing + accelerating + stop + start) * scale).max(step))
    }

    pub(super) fn animated(
        &self,
        spec: [u32; 4],
        flags: u32,
        rear: f32,
        previous: Option<&Animated>,
        measure: impl Fn(Tgi, bool) -> Result<Motion, Unsupported>,
    ) -> Result<Animated, Unsupported> {
        let variant = self.selection(spec, false, previous.map(|p| &p.variant))?;
        let styles = self.progression(variant.style, spec[1] | spec[3], previous);
        let target = if styles.is_empty() {
            0
        } else {
            styles
                .iter()
                .rposition(|&s| s == variant.style)
                .ok_or(Unsupported)?
        };
        let (min_scale, max_scale) = variant.scales();
        let mut peak_speed = 0f32;
        let phase = |row: &Variant, phase: Phase| row.phases.get(&phase).map(|&i| &self.cycles[i]);
        let mut distance = |row: &Variant, kind: Phase, missing: f32, track_speed: bool| {
            let Some(cycle) = phase(row, kind) else {
                return Ok(missing);
            };
            if matches!(kind, Phase::SpeedInto | Phase::SlowOutOf) && cycle.empty() {
                return Ok(missing);
            }
            let (length, speed) = cycle.phase(&measure)?;
            if let Some(speed) = speed.filter(|_| track_speed) {
                peak_speed = peak_speed.max(speed * max_scale);
            }
            Ok::<_, Unsupported>(length)
        };
        let Profile {
            age,
            gender,
            species,
        } = variant.profile;
        let resolve = |style, base: Option<&Variant>| {
            self.selection([style, age, gender, species], true, base)
        };
        let mut progression = Vec::with_capacity(styles.len());
        let mut row = variant.clone();
        for (i, &style) in styles.iter().enumerate() {
            row = resolve(style, Some(&row))?;
            progression.push(Transition {
                style,
                speed_into: distance(&row, Phase::SpeedInto, -1., i == target)?,
                slow_out_of: distance(&row, Phase::SlowOutOf, 0., i == target)?,
            });
        }
        let first = styles
            .first()
            .map(|&style| resolve(style, None))
            .transpose()?;
        let base = first.as_ref().unwrap_or(&variant);
        let start_length = distance(base, Phase::Start, 0., true)?;
        let cycle_length = distance(&variant, Phase::Cycle, 0., true)?;
        let stop_length = distance(base, Phase::Stop, 0., true)?;
        let step = distance(&variant, Phase::Step, 0., false)?;
        let step_length = if step == f32::MAX { 0. } else { step };
        let emergency = match phase(&variant, Phase::Emergency) {
            Some(controller) if !controller.empty() => controller.phase(&measure)?.0,
            _ => (1..=target)
                .rev()
                .fold(stop_length, |sum, i| sum + progression[i].slow_out_of),
        };
        Ok(Animated {
            variant,
            progression,
            target,
            start_length,
            cycle_length,
            stop_length,
            step_length,
            stop_threshold: emergency * 1.5 + rear + 0.5,
            min_scale,
            max_scale,
            peak_speed,
            start: flags & 1 != 0,
            stop: flags & 2 != 0,
            backwards: flags & super::super::ROUTE_BACKWARDS != 0,
        })
    }
}
