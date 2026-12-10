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
                .eq_ignore_ascii_case(b"audioquality")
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
        group: descriptor.tgi().group,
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
