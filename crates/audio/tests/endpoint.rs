#![cfg(target_os = "windows")]

use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    FromSample, Sample, SampleFormat, SizedSample, StreamConfig,
};
use oh_audio::{demo_bank, Command, Listener, Mixer, Output, Sound, SAMPLE_RATE};

#[test]
#[ignore = "requires a Windows output endpoint and plays the three original demo cues"]
fn captures_each_original_cue_on_the_default_render_endpoint() -> Result<()> {
    let device = cpal::default_host()
        .default_output_device()
        .context("no Windows audio endpoint")?;
    let supported = device.default_output_config()?;
    let config = supported.config();
    let channels = usize::from(config.channels);
    ensure!(channels > 0);
    let rate = config.sample_rate;
    let recorded = Arc::new(Mutex::new(Vec::with_capacity(rate as usize * 4)));
    let loopback = match supported.sample_format() {
        SampleFormat::F32 => capture::<f32>(&device, &config, &recorded),
        SampleFormat::I16 => capture::<i16>(&device, &config, &recorded),
        SampleFormat::I32 => capture::<i32>(&device, &config, &recorded),
        format => anyhow::bail!("unsupported loopback sample format {format:?}"),
    }?;
    let bank = demo_bank()?;
    let output = Output::open(Mixer::new(bank.clone(), 4, Listener::default())?)?;
    loopback.play()?;
    let sounds = [Sound::Step, Sound::Bench, Sound::Water];
    let interval = u64::from(SAMPLE_RATE) * 4 / 5;
    let first = output.frame() + u64::from(SAMPLE_RATE) / 2;
    for (i, sound) in sounds.into_iter().enumerate() {
        assert!(output.schedule(first + i as u64 * interval, play(sound)));
    }
    let end = first + sounds.len() as u64 * interval + u64::from(SAMPLE_RATE) / 4;
    let deadline = Instant::now() + Duration::from_secs(6);
    while output.frame() < end && output.healthy() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        output.healthy() && output.frame() >= end,
        "default audio endpoint stopped"
    );
    drop(output);
    drop(loopback);

    let captured = recorded.lock().unwrap();
    ensure!(
        captured.len() > rate as usize * 2,
        "render endpoint returned too few frames"
    );
    println!(
        "Endpoint {} at {rate} Hz, {} captured frames",
        device.description()?.name(),
        captured.len()
    );
    let mut previous = None;
    for sound in sounds {
        let clip_frames = bank.get(sound).unwrap().frames();
        let mut expected = vec![[0.; 2]; clip_frames];
        let mut reference = Mixer::new(bank.clone(), 1, Listener::default())?;
        reference.schedule(0, play(sound));
        reference.render(&mut expected);
        let (offset, score, peak) = correlate(&captured, &expected, rate);
        println!("{sound:?} correlation={score:.3} peak={peak:.4} offset={offset}");
        ensure!(
            score > 0.54 && peak > 0.001,
            "authored cue {sound:?} was not detected"
        );
        if let Some(previous) = previous {
            ensure!(
                offset.abs_diff(previous + rate as usize * 4 / 5) < rate as usize / 12,
                "detected cue spacing differs from scheduled spacing"
            );
        }
        previous = Some(offset);
    }
    Ok(())
}

fn play(sound: Sound) -> Command {
    Command::Play {
        sound,
        group: None,
        source: [0.; 3],
        gain: 0.6,
    }
}

fn capture<T: SizedSample>(
    device: &cpal::Device,
    config: &StreamConfig,
    recording: &Arc<Mutex<Vec<f32>>>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let limit = config.sample_rate as usize * 4;
    let recording = Arc::clone(recording);
    device.build_input_stream(
        config,
        move |buffer: &[T], _| {
            if let Ok(mut destination) = recording.try_lock() {
                let remaining = limit - destination.len();
                destination.extend(buffer.chunks_exact(channels).take(remaining).map(|frame| {
                    frame
                        .iter()
                        .copied()
                        .map(f32::from_sample)
                        .take(2)
                        .sum::<f32>()
                        / channels.min(2) as f32
                }));
            }
        },
        |_| {},
        Some(Duration::from_millis(250)),
    )
}

fn correlate(captured: &[f32], reference: &[[f32; 2]], rate: u32) -> (usize, f32, f32) {
    let sample_count = reference.len() * rate as usize / SAMPLE_RATE as usize;
    if sample_count > captured.len() {
        return (0, 0., 0.);
    }
    let reference: Vec<_> = (0..sample_count)
        .step_by(8)
        .map(|frame| {
            let position = frame as f32 * SAMPLE_RATE as f32 / rate as f32;
            let i = position as usize;
            let a = reference[i][0];
            let b = reference.get(i + 1).map_or(0., |pair| pair[0]);
            a + (b - a) * position.fract()
        })
        .collect();
    let reference_power = reference.iter().map(|sample| sample * sample).sum::<f32>();
    let mut best = (0, 0., 0.);
    for offset in (0..=(captured.len() - sample_count)).step_by(4) {
        let mut dot = 0.;
        let mut power = 0.;
        let mut peak = 0f32;
        for (index, expected) in reference.iter().enumerate() {
            let actual = captured[offset + index * 8];
            dot += actual * expected;
            power += actual * actual;
            peak = peak.max(actual.abs());
        }
        if power > 0. && peak > 0.001 {
            let score = dot / (power * reference_power).sqrt();
            if score > best.1 {
                best = (offset, score, peak);
            }
        }
    }
    best
}
