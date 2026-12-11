//! QA-only: records what Windows actually plays (WASAPI loopback) so live game audio can be checked against DOSBox.

use rodio::cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{Arc, Mutex};

/// Records `JILL_LOOPBACK_SECS` seconds of the default output device into the WAV at `JILL_LOOPBACK_OUT`.
#[test]
#[ignore = "needs JILL_LOOPBACK_OUT and a playing audio device"]
fn record_default_output() {
    let Some(out) = std::env::var_os("JILL_LOOPBACK_OUT") else { return };
    let secs: f32 = std::env::var("JILL_LOOPBACK_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(10.0);
    let device = rodio::cpal::default_host().default_output_device().expect("output device");
    let config = device.default_output_config().expect("output config");
    let (rate, channels) = (config.sample_rate().0, config.channels());
    println!("device {:?} rate {rate} channels {channels} format {:?}", device.name(), config.sample_format());
    let pcm = Arc::new(Mutex::new(Vec::<f32>::new()));
    let sink = pcm.clone();
    let stream = device
        .build_input_stream(&config.config(), move |data: &[f32], _: &_| sink.lock().unwrap().extend_from_slice(data), |e| eprintln!("loopback: {e}"), None)
        .expect("loopback stream (f32 only)");
    stream.play().unwrap();
    std::thread::sleep(std::time::Duration::from_secs_f32(secs));
    drop(stream);
    let pcm = pcm.lock().unwrap();
    let mut b = Vec::new();
    let len = (pcm.len() * 2) as u32;
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&channels.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * 2 * u32::from(channels)).to_le_bytes());
    b.extend_from_slice(&(2 * channels).to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&len.to_le_bytes());
    for s in pcm.iter() {
        b.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    std::fs::write(out, b).unwrap();
}
