//! Resolution of ordinary looping object samples in the player's mounted packages.
use anyhow::{Context, Result};
use oh_audio::ResidentMono;
use oh_dbpf::{DbpfError, Tgi};
use oh_formats::{audio_tuning, audio_xas, types::AUDIO_SNR};
use oh_vfs::{ResourceRef, Vfs};

pub(super) enum EventStream {
    Deleted,
    Present(ResourceRef),
    Unsupported,
}

#[derive(Clone)]
pub(super) enum Source {
    Deleted,
    QualityRejected,
    Resident { clip: ResidentMono, gain: f32 },
    Unsupported,
}

fn suppressed(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<DbpfError>(),
        Some(DbpfError::NoResourceStream(_))
    )
}

pub(super) fn event_stream(vfs: &Vfs, name: &str) -> Result<EventStream> {
    let event = audio_tuning::event_key(name);
    // A separately supplied property set or a name modifier can replace the event.
    if vfs
        .get(&Tgi {
            type_id: 0x02B9_F662,
            ..event
        })
        .is_some()
    {
        return Ok(EventStream::Unsupported);
    }
    let modifiers = audio_tuning::event_key("modifiers");
    for candidate in vfs
        .iter_type(modifiers.type_id)
        .filter(|r| r.tgi().instance == modifiers.instance)
    {
        match vfs.read(&candidate) {
            Ok(bytes) if audio_tuning::has_modifier(&bytes, name)? => {
                return Ok(EventStream::Unsupported)
            }
            Ok(_) => {}
            Err(error) if suppressed(&error) => {}
            Err(error) => return Err(error),
        }
    }
    let mut stream = EventStream::Unsupported;
    for resource in vfs
        .iter_type(event.type_id)
        .filter(|r| r.tgi().instance == event.instance)
    {
        match vfs.read(&resource) {
            Ok(_) if resource.tgi() == event && !matches!(stream, EventStream::Present(_)) => {
                stream = EventStream::Present(resource)
            }
            Ok(_) => return Ok(EventStream::Unsupported),
            Err(error) if suppressed(&error) => {
                if !matches!(stream, EventStream::Present(_)) {
                    stream = EventStream::Deleted;
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(stream)
}

/// The original profile option is the numeric GraphicsRules setting (1-3).
/// Absent or ambiguous input needs the hardware-based graphics rules selection.
pub(super) fn mixer_quality() -> Option<i32> {
    player_quality(b"audioquality")
}

pub(crate) fn player_quality(name: &[u8]) -> Option<i32> {
    let profile = std::env::var_os("OPENHOOD_USER_DIR")?;
    let data = std::fs::read(std::path::Path::new(&profile).join("Options.ini")).ok()?;
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
    let mut in_options = false;
    let mut quality = None;
    for line in data.split(|b| *b == b'\n') {
        let line = line.trim_ascii();
        if line.starts_with(b"[") {
            in_options = line.eq_ignore_ascii_case(b"[options]");
            continue;
        }
        let Some(split) = line.iter().position(|b| *b == b'=') else {
            continue;
        };
        if !in_options
            || !line[..split]
                .trim_ascii()
                .eq_ignore_ascii_case(name)
        {
            continue;
        }
        let value = std::str::from_utf8(line[split + 1..].trim_ascii())
            .ok()?
            .parse()
            .ok()?;
        if !(1..=3).contains(&value) || quality.replace(value).is_some() {
            return None;
        }
    }
    quality
}

pub(super) fn resolve(vfs: &Vfs, name: &str, quality: Option<i32>) -> Result<Source> {
    let descriptor = match event_stream(vfs, name)? {
        EventStream::Deleted => return Ok(Source::Deleted),
        EventStream::Unsupported => return Ok(Source::Unsupported),
        EventStream::Present(resource) => resource,
    };
    let tuning = audio_tuning::parse(&vfs.read(&descriptor)?)?;
    let Some((required, current)) = tuning.minimum_quality.zip(quality) else {
        // Inherited thresholds require the original resolved property set.
        return Ok(Source::Unsupported);
    };
    if current < required {
        return Ok(Source::QualityRejected);
    }
    resident_source(vfs, descriptor.tgi(), &tuning)
}

fn resident_source(vfs: &Vfs, descriptor: Tgi, tuning: &audio_tuning::Tuning) -> Result<Source> {
    let Some([sample]) = tuning.samples.as_deref() else {
        return Ok(Source::Unsupported);
    };
    let Some(gain) = tuning.gain.filter(|n| *n >= 0.) else {
        return Ok(Source::Unsupported);
    };
    if sample.instance == 0 || sample.type_id != u32::MAX || sample.group != 0 {
        return Ok(Source::Unsupported);
    }
    // 0x8B7E57..0x8B7F4D probes the auxiliary audio resource before the resident SNR.
    let key = Tgi {
        type_id: AUDIO_SNR,
        group: descriptor.group,
        instance: sample.instance,
    };
    if vfs
        .get(&Tgi {
            type_id: 0x0305_5F61,
            ..key
        })
        .is_some()
    {
        return Ok(Source::Unsupported);
    }
    let resource = vfs.get(&key).context("missing resident object sound")?;
    let audio = audio_xas::decode(&vfs.read(&resource)?)?;
    if audio.loop_start.is_none() {
        return Ok(Source::Unsupported);
    }
    let clip = ResidentMono::new(audio.samples.into(), audio.sample_rate, audio.loop_start)
        .context("invalid resident PCM")?;
    Ok(Source::Resident { clip, gain })
}

/// Decoded payload of a Swarm sound component. Instances share PCM, never a cursor.
#[derive(Clone)]
pub(crate) struct PreparedSwarmSound {
    voice: Option<(ResidentMono, f32)>,
    interval: f32,
    attack_frames: u64,
    release_frames: u64,
}

impl std::fmt::Debug for PreparedSwarmSound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedSwarmSound")
            .field("gain", &self.voice.as_ref().map(|(_, gain)| gain))
            .finish()
    }
}

impl PreparedSwarmSound {
    pub(crate) fn start(
        &self,
        mixer: &mut oh_audio::ObjectSounds,
        position: [f32; 3],
    ) -> Option<SwarmSoundInstance> {
        if !position.iter().all(|x| x.is_finite()) {
            return None;
        }
        let handle = match &self.voice {
            Some((clip, gain)) => Some(mixer.play_effect(
                clip.clone(),
                *gain,
                self.attack_frames,
                audio_position(position),
            )?),
            None => None,
        };
        Some(SwarmSoundInstance {
            handle,
            interval: self.interval,
            release_frames: self.release_frames,
            elapsed: 0.,
            next_update: 0.,
            position,
        })
    }
}

fn audio_position([x, y, z]: [f32; 3]) -> [f32; 3] {
    [-x, z, y]
}

/// One occurrence of a sound component in an effect graph.
#[derive(Debug)]
pub(crate) struct SwarmSoundInstance {
    handle: Option<u32>,
    release_frames: u64,
    interval: f32,
    elapsed: f32,
    next_update: f32,
    position: [f32; 3],
}

impl SwarmSoundInstance {
    pub(crate) fn update(
        &mut self,
        mixer: &mut oh_audio::ObjectSounds,
        dt: f32,
        position: [f32; 3],
    ) {
        self.elapsed += dt;
        if self.interval <= 0. || self.elapsed <= self.next_update {
            return;
        }
        self.next_update = self.elapsed + self.interval;
        // TS3W 0x912228 compares each coordinate to 2^-16.
        if position
            .into_iter()
            .zip(self.position)
            .any(|(new, old)| (new - old).abs() > 1. / 65536.)
        {
            if let Some(handle) = self.handle {
                mixer.move_effect(handle, audio_position(position));
            }
            self.position = position;
        }
    }

    pub(crate) fn stop(self, mixer: &mut oh_audio::ObjectSounds, hard: bool) {
        if let Some(handle) = self.handle {
            mixer.stop_effect(handle, if hard { 0 } else { self.release_frames });
        }
    }
}

pub(crate) fn prepare_swarm_sound(
    vfs: &Vfs,
    event: u64,
    flags: u32,
    location_update_delta: f32,
) -> Result<PreparedSwarmSound> {
    anyhow::ensure!(
        location_update_delta.is_finite(),
        "invalid Swarm location update interval"
    );
    anyhow::ensure!(flags == 2, "unsupported Swarm sound flags {flags:#x}");
    let key = Tgi {
        instance: event,
        ..audio_tuning::event_key("")
    };
    let resource = vfs.get(&key).context("missing Swarm sound AUDT")?;
    let tuning = audio_tuning::parse(&vfs.read(&resource)?)?;
    let mut parent = tuning.parent;
    let mut required = tuning.minimum_quality;
    let mut visited = std::collections::HashSet::from([key]);
    while required.is_none() {
        let Some(mut next) = parent else { break };
        // In the audio catalog the default parent key refers to another AUDT.
        anyhow::ensure!(
            next.type_id == 0x02B9_F662 && vfs.get(&next).is_none(),
            "unsupported Swarm property set {next:?}"
        );
        next.type_id = key.type_id;
        anyhow::ensure!(visited.insert(next), "cyclic Swarm sound tuning");
        let resource = vfs.get(&next).context("missing parent audio tuning")?;
        let inherited = audio_tuning::parse(&vfs.read(&resource)?)?;
        required = inherited.minimum_quality;
        parent = inherited.parent;
    }
    // The native comparison (0x8B9EA5) only runs after a successful lookup.
    if let Some(required) = required {
        if mixer_quality().context("unknown profile audio quality")? < required {
            return Ok(PreparedSwarmSound {
                voice: None,
                interval: location_update_delta,
                attack_frames: 0,
                release_frames: 0,
            });
        }
    }
    let frames = |seconds: Option<f32>| -> Result<u64> {
        let seconds = seconds
            .filter(|s| *s >= 0.)
            .context("unsupported Swarm sound envelope")?;
        Ok((f64::from(seconds) * f64::from(oh_audio::SAMPLE_RATE)).round() as u64)
    };
    let Source::Resident { clip, gain } = resident_source(vfs, key, &tuning)? else {
        anyhow::bail!("unsupported Swarm resident sound {event:016X}");
    };
    Ok(PreparedSwarmSound {
        voice: Some((clip, gain)),
        interval: location_update_delta,
        attack_frames: frames(tuning.attack)?,
        release_frames: frames(tuning.release)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_audio::ObjectSounds;
    use oh_dbpf::PackageWriter;
    use oh_vfs::{GameInstall, Source as PackageSource};

    #[test]
    fn ambiguous_or_undecodable_samples_never_start_a_voice() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let event = audio_tuning::event_key("motor_test_lp");
        let sample = Tgi {
            type_id: AUDIO_SNR,
            group: event.group,
            instance: 99,
        };
        for count in [1u32, 2] {
            let mut bytes = 3u32.to_be_bytes().to_vec();
            bytes.extend([0xB2, 0x55, 0x09, 0x53, 0, 9, 0, 0, 0, 0, 0, 3]);
            bytes.extend([0x25, 0xDF, 1, 8, 0, 0x0D, 0, 0]);
            bytes.extend(1f32.to_be_bytes());
            bytes.extend([0x70, 0x1E, 0xD9, 0x1E, 3, 0xE8, 0, 0x9C]);
            bytes.extend(count.to_be_bytes());
            bytes.extend(16u32.to_be_bytes());
            for _ in 0..count {
                bytes.extend(sample.instance.to_le_bytes());
                bytes.extend(u32::MAX.to_le_bytes());
                bytes.extend(0u32.to_le_bytes());
            }
            let mut package = PackageWriter::new();
            package.add(event, &bytes, false)?;
            package.add(sample, b"unsupported audio container", false)?;
            let file = scratch.path().join(format!("{count}.package"));
            std::fs::write(&file, package.finish()?)?;
            let vfs = Vfs::new(vec![PackageSource::new(file, 0)])?;
            assert!(matches!(
                resolve(&vfs, "motor_test_lp", Some(1))?,
                Source::QualityRejected
            ));
            let high = resolve(&vfs, "motor_test_lp", Some(3));
            if count == 1 {
                assert!(high.is_err());
            } else {
                assert!(matches!(high?, Source::Unsupported));
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires installed EP10 waterfall audio"]
    fn installed_swarm_sound_instances_mix_and_stop_independently() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing game dir")?;
        let game = GameInstall::discover_with_user_content(std::path::Path::new(&root), None)?;
        let vfs = Vfs::new(game.sources().to_vec())?;
        let sound = prepare_swarm_sound(&vfs, 0x7C97_319A_25C3_9CDA, 2, 0.25)?;
        assert_eq!(sound.voice.as_ref().unwrap().1, 0.3);
        let mut mixer = ObjectSounds::default();
        let mut reference = ObjectSounds::default();
        let mut first = sound.start(&mut mixer, [0.; 3]).unwrap();
        let second = sound.start(&mut mixer, [0.; 3]).unwrap();
        assert_ne!(first.handle, second.handle);
        assert_eq!(mixer.reserve(99, "ordinary"), 1);
        first.update(&mut mixer, 0.125, [1., 2., 3.]);
        assert_eq!(
            mixer.effect_position(first.handle.unwrap()),
            Some([-1., 3., 2.])
        );
        first.update(&mut mixer, 0.25, [4., 5., 6.]);
        assert_eq!(
            mixer.effect_position(first.handle.unwrap()),
            Some([-1., 3., 2.])
        );
        first.update(&mut mixer, 0.125, [4., 5., 6.]);
        assert_eq!(
            mixer.effect_position(first.handle.unwrap()),
            Some([-4., 6., 5.])
        );
        sound.start(&mut reference, [0.; 3]).unwrap();
        let mut both = [[0.; 2]; 128];
        let mut one = [[0.; 2]; 128];
        mixer.render(&mut both);
        reference.render(&mut one);
        assert!(one.iter().any(|frame| frame[0] != 0.));
        assert!(both
            .iter()
            .zip(one)
            .all(|(two, single)| two[0] == single[0] * 2.));
        assert_eq!(
            (sound.attack_frames, sound.release_frames),
            (28_800, 36_000)
        );
        // Let both resident voices finish their linear attack before checking the tail.
        mixer.advance_frames(sound.attack_frames);
        reference.advance_frames(sound.attack_frames);
        first.stop(&mut mixer, false);
        let mut early = [[0.; 2]; 64];
        let mut solo = [[0.; 2]; 64];
        mixer.render(&mut early);
        reference.render(&mut solo);
        for (n, (actual, base)) in early.iter().zip(solo).enumerate() {
            let expected = base[0] * (2. - n as f32 / sound.release_frames as f32);
            assert!((actual[0] - expected).abs() < 0.000001);
        }
        mixer.advance_frames(sound.release_frames - 64);
        reference.advance_frames(sound.release_frames - 64);
        let mut remaining = [[0.; 2]; 128];
        let mut expected = [[0.; 2]; 128];
        mixer.render(&mut remaining);
        reference.render(&mut expected);
        assert_eq!(remaining, expected);
        second.stop(&mut mixer, true);
        let mut stopped = [[0.; 2]; 128];
        mixer.render(&mut stopped);
        assert_eq!(stopped, [[0.; 2]; 128]);
        Ok(())
    }

    #[test]
    #[ignore = "requires installed Steam audio packages and the P01 profile"]
    fn installed_fridge_obeys_quality_and_plays_the_resident_loop() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing game dir")?;
        let game = GameInstall::discover_with_user_content(std::path::Path::new(&root), None)?;
        let vfs = Vfs::new(game.sources().to_vec())?;
        let name = "fridge_running_norm_lp";
        assert_eq!(mixer_quality(), Some(1));
        assert!(matches!(
            resolve(&vfs, name, mixer_quality())?,
            Source::QualityRejected
        ));
        let Source::Resident { clip, gain } = resolve(&vfs, name, Some(3))? else {
            anyhow::bail!("expected the installed resident voice at high quality")
        };
        assert_eq!(gain, 0.15);
        let mut mixer = ObjectSounds::default();
        let handle = mixer.reserve_event(7, name, true);
        assert!(mixer.play_resident(7, handle, clip, gain));
        let mut start = [[0.; 2]; 1024];
        mixer.render(&mut start);
        assert!(start.iter().any(|frame| frame[0] != 0.));
        // Two complete 57,567-frame loops are exactly 172,701 mixer frames.
        mixer.advance_frames(172_701 - start.len() as u64);
        let mut repeated = [[0.; 2]; 1024];
        mixer.render(&mut repeated);
        assert_eq!(repeated, start);
        Ok(())
    }
}
