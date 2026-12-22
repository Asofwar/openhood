//! A shared phase clock drives distinct controllers. Only the primary
//! track contributes displacement to the follower's path cursor.
use super::{Heard, Phase, Program, SimSampleV1, Style, Timeline, Track, Unsupported};
use oh_world::native_objects::vehicle::RouteMember;
use std::sync::Arc;

#[derive(Clone)]
struct Member {
    guid: u64,
    track: Arc<Track>,
    samples: Vec<SimSampleV1>,
    sent: usize,
}

#[derive(Clone, Default)]
pub(super) struct Tracks(Vec<Member>);

impl Tracks {
    pub(super) fn retain(&mut self, next: &[(u64, Arc<Program>)]) {
        self.0.retain(|m| next.iter().any(|(id, _)| *id == m.guid));
    }

    pub(super) fn members(&self) -> impl Iterator<Item = u64> + '_ {
        self.0.iter().map(|m| m.guid)
    }

    pub(super) fn cut(&self, heard: &mut Vec<Heard>) {
        for m in &self.0 {
            let events = m.track.cut(m.sent);
            heard.extend(events.map(|event| (Some(m.guid), event)));
        }
    }

    pub(super) fn sample(
        &mut self,
        from: f32,
        to: f32,
        length: f32,
        heard: &mut Vec<Heard>,
    ) -> Result<(), Unsupported> {
        for m in &mut self.0 {
            let end = m.track.duration();
            let time = |t: f32| if t >= length { end } else { (t / length) * end };
            m.samples.clear();
            m.track.frame(time(from), time(to), &mut m.samples)?;
            let events = m.track.events(&mut m.sent, time(to));
            heard.extend(events.map(|event| (Some(m.guid), event)));
        }
        Ok(())
    }
}

impl Timeline {
    pub(in crate::saved_native_reader::route_animation) fn attach(
        &mut self,
        members: &[RouteMember],
    ) -> Result<(), Unsupported> {
        let p = &self.program;
        self.members = members
            .iter()
            .map(|m| {
                let profile = p.table.animated(m.spec, 0, 0., None, p.measure)?;
                let line = Self::build(Arc::clone(&p.table), profile, p.measure, p.load)?;
                Ok((m.guid, line.program))
            })
            .collect::<Result<_, Unsupported>>()?;
        Ok(())
    }

    pub(super) fn group_tracks(
        &self,
        phase: Phase,
        style: Style,
        axes: [f32; 3],
    ) -> Result<Tracks, Unsupported> {
        let mut tracks = Tracks::default();
        for &(guid, ref program) in &self.members {
            if matches!(style, Style::Transition(i) | Style::Interrupt(i) if i >= program.profile.progression.len())
            {
                continue;
            }
            let row = program.row(style)?;
            if let Some(track) = program.track(phase, &row, axes)? {
                tracks.0.push(Member {
                    guid,
                    track: Arc::new(track),
                    samples: Vec::new(),
                    sent: 0,
                });
            }
        }
        Ok(tracks)
    }

    pub(in crate::saved_native_reader) fn group_poses(
        &self,
    ) -> impl Iterator<Item = (u64, &[SimSampleV1])> {
        self.active
            .iter()
            .flat_map(|playing| &playing.group.0)
            .map(|m| (m.guid, m.samples.as_slice()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_native_reader::route_animation::Request;

    #[test]
    fn following_actors_use_the_phase_clock_and_drop_on_replacement() {
        let mut line = Timeline::synthetic(3);
        line.attach(&[RouteMember {
            guid: 42,
            spec: [0, 32, 4096, 0x100],
        }])
        .unwrap();
        let request = Request {
            remaining: 4.,
            ..Default::default()
        };
        let leader = line.frame(request, 0.25).unwrap().unwrap();
        let (id, pose) = line.group_poses().next().unwrap();
        assert_eq!(id, 42);
        assert_eq!(pose[0].seconds, leader.samples[0].seconds);
        line.retarget(Timeline::synthetic(3));
        assert!(line.group_poses().next().is_none());
        assert!(line.playing());
    }
}
