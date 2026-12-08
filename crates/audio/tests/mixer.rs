use oh_audio::{
    demo_bank, Bank, Clip, Command, Listener, Mixer, Sound, FRAMES_PER_TICK, SAMPLE_RATE,
};

#[test]
fn wave_loader_validates_shape_and_round_trips_generated_clips() -> anyhow::Result<()> {
    let bank = demo_bank()?;
    for (sound, frames) in [
        (Sound::Step, 7_200),
        (Sound::Bench, 14_400),
        (Sound::Water, 24_000),
    ] {
        let clip = bank.get(sound).unwrap();
        let wave = clip.to_wav();
        assert_eq!(Clip::from_wav(&wave)?.frames(), frames);
        assert_eq!(wave.len(), 44 + 2 * frames);
        assert!(Clip::from_wav(&wave[..wave.len() - 1]).is_err());
        let mut invalid_rate = wave.clone();
        invalid_rate[24..28].copy_from_slice(&44_100u32.to_le_bytes());
        assert!(Clip::from_wav(&invalid_rate).is_err());
        assert_eq!(Clip::from_wav(&wave)?.to_wav(), wave);
    }
    assert_eq!(SAMPLE_RATE, 48_000);
    Ok(())
}

#[test]
fn silent_output_checks_exact_onsets_mix_cancel_and_sample_count() -> anyhow::Result<()> {
    let clip = Clip::from_pcm(vec![4096; 1_200])?;
    let mut bank = Bank::default();
    bank.insert(Sound::Step, clip.clone());
    bank.insert(Sound::Bench, clip.clone());
    bank.insert(Sound::Water, clip);
    let mut mixer = Mixer::new(bank, 2, Listener::default())?;
    let onset = FRAMES_PER_TICK * 2;
    let at = |sound, group| Command::Play {
        sound,
        group,
        source: [0.; 3],
        gain: 1.,
    };
    assert!(mixer.schedule(onset, at(Sound::Step, None)));
    assert!(mixer.schedule(onset + 400, at(Sound::Bench, Some(9))));
    assert!(mixer.schedule(onset + 950, Command::Stop(9)));
    assert!(mixer.schedule(onset + 1_100, at(Sound::Water, Some(9))));
    let mut frames = vec![[0.; 2]; 3_200];
    mixer.render(&mut frames);
    assert!(frames[..onset as usize]
        .iter()
        .all(|frame| *frame == [0.; 2]));
    let samples = &frames[onset as usize..];
    assert!(samples[0][0] > 0.);
    assert!((samples[400][0] - 2. * samples[0][0]).abs() < 1e-6);
    assert_eq!(samples[949], samples[400]);
    assert_eq!(samples[950], samples[0]);
    assert_eq!(samples[1_100], samples[0]);
    assert!(samples[1_200..].iter().all(|frame| *frame == [0.; 2]));
    assert_eq!(mixer.frame(), 3_200);
    Ok(())
}

#[test]
fn respects_voice_cap_missing_clip_and_spatial_gain() -> anyhow::Result<()> {
    let mut bank = Bank::default();
    bank.insert(Sound::Step, Clip::from_pcm(vec![8192; 20])?);
    let mut mixer = Mixer::new(bank, 1, Listener::default())?;
    assert!(mixer.schedule(
        0,
        Command::Play {
            sound: Sound::Bench,
            group: None,
            source: [0.; 3],
            gain: 1.
        }
    ));
    assert!(mixer.schedule(
        0,
        Command::Play {
            sound: Sound::Step,
            group: None,
            source: [-2., 0., 0.],
            gain: 1.
        }
    ));
    assert!(mixer.schedule(
        1,
        Command::Play {
            sound: Sound::Step,
            group: None,
            source: [2., 0., 0.],
            gain: 1.
        }
    ));
    mixer.set_volume(0.25);
    let mut frames = [[0.; 2]; 2];
    mixer.render(&mut frames);
    assert!(frames[0][0] > 0. && frames[0][1] == 0.);
    assert!(frames[1][1] > 0. && frames[1][0] == 0.);
    assert!(frames[1][1] < 0.25 * 0.25);
    assert_eq!(mixer.active_voices(), 1);
    assert_eq!(mixer.stats().missing, 1);
    assert_eq!(mixer.stats().stolen, 1);
    Ok(())
}
