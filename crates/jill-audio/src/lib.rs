#![deny(unsafe_code)]

//! Audio runtime for the Jill port.
//!
//! Plays the original `*.VCL` sound effects (8-bit signed PCM) through `rodio`.
//! [`AudioBackend`] is the only type that links `rodio`; the rest of the engine
//! produces rodio-free [`SoundEvent`]s and the host forwards them here.
//!
//! Background music (`*.DDT`) uses the separately packaged libADLMIDI decoder.

use jill_core::SoundEvent;
use jill_data::vcl::{VclFile, VclSound};
use rodio::buffer::SamplesBuffer;
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{OutputStream, OutputStreamHandle, Sink, Source, StreamError, cpal};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

#[allow(unsafe_code)]
mod cmf;

const MUSIC_RMS: f32 = 0.09;
const MUSIC_PEAK: f32 = 0.58;
const EFFECT_GAIN: f32 = 0.37;
const JUMP_GAIN: f32 = 0.13;
const FALLBACK_SAMPLE_RATE: u32 = 48_000;
/// DOS `getvoc` writes time constant 0x60 into every block: 1_000_000 / (256 - 0x60) Hz, whatever the VCL header says.
const DOS_VOC_RATE: u32 = 6250;

/// How an episode's EXE plays VCL sounds on the Sound Blaster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VocFormat {
    /// Output rate in Hz.
    pub rate: u32,
    /// Bytes dropped from each sound's end.
    pub trim: usize,
}

impl VocFormat {
    /// Ep1 (WORX `getvoc`): 6250 Hz blocks; the block length counts its 2-byte rate/pack header.
    pub const EP1: Self = Self { rate: DOS_VOC_RATE, trim: 2 };
    /// Ep2/Ep3: the timer ISR writes one byte per tick (DSP 0x10) at PIT divisor 196 (1193182 / 196 = 6087.7 Hz), whole `voclen`.
    pub const EP23: Self = Self { rate: 6088, trim: 0 };

    /// The format of episode `number` (1, 2 or 3).
    pub fn for_episode(number: u8) -> Self {
        if number == 1 { Self::EP1 } else { Self::EP23 }
    }
}
/// Sound Blaster level against the mixed music: DOSBox OMINOUS.DDT alone has RMS 4841 vs full-scale effects, the port's mix 2429.
const VOC_GAIN: f32 = 0.5;

/// Stereo biquad attenuating the extra treble associated with cymbals.
struct CymbalShelf {
    a: [f32; 2],
    b: [f32; 3],
    state: [[f32; 2]; 2],
}

impl CymbalShelf {
    fn new(sample_rate: u32) -> Self {
        // RBJ high shelf, S=1. https://www.w3.org/TR/audio-eq-cookbook/
        let a = 10.0f32.powf(-5.5 / 40.0);
        let rate = sample_rate as f32;
        let frequency = 5800.0f32.min(rate * 0.4);
        let (sin, cos) = (std::f32::consts::TAU * frequency / rate).sin_cos();
        let sum = a + 1.0;
        let diff = a - 1.0;
        let slope = (2.0 * a).sqrt() * sin;
        let a0 = sum - diff * cos + slope;
        Self {
            a: [
                2.0 * (diff - sum * cos) / a0,
                (sum - diff * cos - slope) / a0,
            ],
            b: [
                a * (sum + diff * cos + slope) / a0,
                -2.0 * a * (diff + sum * cos) / a0,
                a * (sum + diff * cos - slope) / a0,
            ],
            state: [[0.0; 2]; 2],
        }
    }

    fn process(&mut self, input: f32, channel: usize) -> f32 {
        let [first, second] = &mut self.state[channel];
        let output = self.b[0] * input + *first;
        *first = self.b[1] * input - self.a[0] * output + *second;
        *second = self.b[2] * input - self.a[1] * output;
        output
    }
}

/// Restores the balanced FM mix with one gain for the entire track.
fn mix_music(samples: &mut [f32], sample_rate: u32) {
    let low_pass = 1.0 - (-std::f32::consts::TAU * 4000.0 / sample_rate as f32).exp();
    let mut low = [0.0; 2];
    let mut energy = 0.0;
    let mut peak = 0.0f32;
    for frame in samples.chunks_exact_mut(2) {
        for (sample, low) in frame.iter_mut().zip(&mut low) {
            *low += low_pass * (*sample - *low);
            *sample = 0.55 * *low + 0.45 * *sample;
            energy += f64::from(*sample).powi(2);
            peak = peak.max(sample.abs());
        }
    }
    let rms = (energy / samples.len().max(1) as f64).sqrt() as f32;
    let gain = (MUSIC_RMS / rms).min(MUSIC_PEAK / peak).min(16.0);
    for sample in samples {
        *sample *= gain;
    }
}

/// One continuously looping stereo stream. Both sides of the filter run even
/// when bypassed, so switching never resets the playback cursor or filter history.
struct FmMusicSource {
    samples: Vec<f32>,
    position: usize,
    sample_rate: u32,
    shelf: CymbalShelf,
    enabled: Arc<AtomicBool>,
    blend: f32,
    blend_step: f32,
}

impl FmMusicSource {
    fn new(samples: Vec<f32>, sample_rate: u32, enabled: Arc<AtomicBool>) -> Self {
        let blend = if enabled.load(Ordering::Relaxed) {
            1.0
        } else {
            0.0
        };
        Self {
            samples,
            position: 0,
            sample_rate,
            shelf: CymbalShelf::new(sample_rate),
            enabled,
            blend,
            blend_step: 1.0 / (sample_rate as f32 * 0.020),
        }
    }
}

impl Iterator for FmMusicSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        let dry = *self.samples.get(self.position)?;
        let channel = self.position % 2;
        self.position += 1;
        if self.position == self.samples.len() {
            self.position = 0;
        }
        if channel == 0 {
            let target = if self.enabled.load(Ordering::Relaxed) {
                1.0
            } else {
                0.0
            };
            self.blend += (target - self.blend).clamp(-self.blend_step, self.blend_step);
        }
        let wet = self.shelf.process(dry, channel);
        Some(dry + (wet - dry) * self.blend)
    }
}

impl Source for FmMusicSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        2
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// A VCL sound decoded to `f32` PCM, ready to feed `rodio`.
struct DecodedSound {
    /// Sample rate in Hz ([`VocFormat::rate`]).
    sample_rate: u32,
    /// PCM samples in `[-1.0, 1.0]`.
    samples: Arc<[f32]>,
}

/// Volume of all audio while the settings panel is open.
const DUCK_GAIN: f32 = 0.5;

/// DOS's one Sound Blaster channel (`snd_play`): a new sound starts when the channel is idle (`!VOCPlaying()`) or `oldpri <= pri`, cutting the old one.
#[derive(Default)]
pub struct VocChannel {
    /// The playing sound, if any.
    samples: Option<Arc<[f32]>>,
    /// Next sample to play.
    pos: usize,
    /// `oldpri`: priority of the last sound started (kept after it ends).
    oldpri: i16,
    /// Played at [`DUCK_GAIN`] while the settings panel is open.
    ducked: bool,
}

impl VocChannel {
    /// `snd_play`'s Sound Blaster branch; returns whether the sound started. An empty slot (`None`) still
    /// takes `oldpri` when the check passes, as DOS sets it even when `getvoc` loads nothing; the old sound plays on.
    fn start(&mut self, samples: Option<Arc<[f32]>>, pri: i16) -> bool {
        let playing = self.samples.as_ref().is_some_and(|s| self.pos < s.len());
        if playing && self.oldpri > pri {
            return false;
        }
        self.oldpri = pri;
        let Some(samples) = samples else { return false };
        (self.samples, self.pos) = (Some(samples), 0);
        true
    }

    /// The next sample at the VOC rate (silence when idle).
    fn next_sample(&mut self) -> f32 {
        let Some(s) = &self.samples else { return 0.0 };
        let v = s.get(self.pos).copied().unwrap_or(0.0);
        self.pos = (self.pos + 1).min(s.len());
        v
    }
}

/// The channel as an endless `rodio` source at the episode's VOC rate.
struct VocSource(Arc<Mutex<VocChannel>>, u32);

impl Iterator for VocSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let mut channel = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let gain = if channel.ducked { VOC_GAIN * DUCK_GAIN } else { VOC_GAIN };
        Some(channel.next_sample() * gain)
    }
}

impl Source for VocSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        1
    }

    fn sample_rate(&self) -> u32 {
        self.1
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// Offline render of DOS-engine sound requests: `ticks[i]` holds tick i's `(vcl slot, pri)` in order; ticks last 1 / `tick_hz` s.
/// Returns mono samples at `format.rate` and the slots each tick actually started, with the same channel rules as live play.
pub fn render_vcl_ticks(vcl: &VclFile, ticks: &[Vec<(usize, i16)>], tick_hz: f64, format: VocFormat) -> (Vec<f32>, Vec<Vec<usize>>) {
    let sounds: Vec<Option<DecodedSound>> = vcl.sounds().iter().map(|slot| slot.as_ref().map(|s| decode(s, format))).collect();
    let mut chan = VocChannel::default();
    let (mut out, mut started) = (Vec::new(), Vec::new());
    for (i, events) in ticks.iter().enumerate() {
        let mut now = Vec::new();
        for &(index, pri) in events {
            if chan.start(sounds.get(index).and_then(Option::as_ref).map(|s| s.samples.clone()), pri) {
                now.push(index);
            }
        }
        started.push(now);
        let end = ((i + 1) as f64 * f64::from(format.rate) / tick_hz) as usize;
        while out.len() < end {
            out.push(chan.next_sample());
        }
    }
    (out, started)
}

/// Live `rodio` output. The stream is held so it stays open for the backend's
/// lifetime; dropping `AudioBackend` drops it and releases the device.
struct Output {
    /// Output stream kept alive alongside its handle.
    _stream: OutputStream,
    /// Handle used to play detached, overlapping sound sources.
    handle: OutputStreamHandle,
    /// Hardware mix rate, so FM is decoded at the rate it will be played.
    sample_rate: u32,
}

impl Output {
    fn open() -> Result<Self, StreamError> {
        let default = cpal::default_host().default_output_device();
        if let Some(device) = default
            && let Ok(config) = device.default_output_config()
        {
            let sample_rate = config.sample_rate().0;
            if let Ok((_stream, handle)) = OutputStream::try_from_device_config(&device, config) {
                return Ok(Self {
                    _stream,
                    handle,
                    sample_rate,
                });
            }
        }
        let (_stream, handle) = OutputStream::try_default()?;
        Ok(Self {
            _stream,
            handle,
            sample_rate: FALLBACK_SAMPLE_RATE,
        })
    }
}

/// Plays semantic [`SoundEvent`]s through `rodio` using the original VCL sounds.
///
/// Construct once with the episode's [`VclFile`]; call [`AudioBackend::play`]
/// for each cue gameplay emits and [`AudioBackend::set_muted`] for the NOISE
/// toggle. When no audio device is available (headless / CI) the backend
/// constructs successfully and every `play` is a silent no-op.
pub struct AudioBackend {
    /// Decoded sounds indexed by VCL sound slot; `None` for empty slots.
    sounds: Vec<Option<DecodedSound>>,
    /// `rodio` output, or `None` when no device could be opened.
    output: Option<Output>,
    /// When `true`, [`AudioBackend::play`] is suppressed (NOISE off).
    muted: bool,
    /// Settings panel open: everything plays at [`DUCK_GAIN`].
    ducked: bool,
    /// Current music request, retained while the corresponding PCM is prepared.
    music_path: Option<PathBuf>,
    /// Music conversion in a background thread, away from rendering and gameplay.
    music_load: Option<Receiver<Result<Vec<f32>, String>>>,
    /// Active looping soundtrack output.
    music: Option<Sink>,
    /// Shared with the playing source to update the cymbal filter in place.
    soft_cymbals: Arc<AtomicBool>,
    /// DOS digital channel, mixed by an endless [`VocSource`].
    voc: Arc<Mutex<VocChannel>>,
    /// PIT counts between DOS music checks (Ep2/Ep3 with digital sound: 196 x 16); 0 plays the CMF's own rate.
    music_step: u32,
}

impl AudioBackend {
    /// Builds the backend from the episode's VCL file.
    ///
    /// Decodes every non-empty VCL sound to `f32` PCM and opens the default
    /// audio output. Never panics: if no output device is available the backend
    /// still constructs and every [`AudioBackend::play`] is a no-op.
    pub fn new(vcl: &VclFile) -> Self {
        Self::with_format(vcl, VocFormat::EP1)
    }

    /// [`AudioBackend::new`] for an episode whose EXE plays sounds as `format` says.
    pub fn with_format(vcl: &VclFile, format: VocFormat) -> Self {
        let sounds = vcl
            .sounds()
            .iter()
            .map(|slot| slot.as_ref().map(|s| decode(s, format)))
            .collect();

        let voc = Arc::new(Mutex::new(VocChannel::default()));
        let output = match Output::open() {
            Ok(output) => {
                if let Err(error) = output.handle.play_raw(VocSource(voc.clone(), format.rate)) {
                    eprintln!("no digital channel ({error})");
                }
                Some(output)
            }
            Err(error) => {
                eprintln!("no audio output device ({error}); sound disabled");
                None
            }
        };

        Self {
            sounds,
            output,
            muted: false,
            ducked: false,
            music_path: None,
            music_step: if format == VocFormat::EP23 { 196 * 16 } else { 0 },
            music_load: None,
            music: None,
            soft_cymbals: Arc::new(AtomicBool::new(true)),
            voc,
        }
    }

    /// Plays the sound mapped to `event`.
    ///
    /// A no-op when muted, when no audio device is available, or when the event
    /// has no mapped / decoded sound. Sounds are fire-and-forget and may overlap.
    pub fn play(&self, event: SoundEvent) {
        if self.muted {
            return;
        }
        let Some(output) = &self.output else {
            return;
        };
        let Some(index) = vcl_index(event) else {
            return;
        };
        let slot = self.sounds.get(index).and_then(Option::as_ref);
        if let SoundEvent::Vcl { pri, .. } = event {
            self.voc.lock().unwrap_or_else(std::sync::PoisonError::into_inner).start(slot.map(|s| s.samples.clone()), pri);
            return;
        }
        let Some(sound) = slot else {
            return;
        };
        let source = SamplesBuffer::new(1, sound.sample_rate, sound.samples.to_vec()).amplify(effect_gain(event) * self.volume());
        if let Err(error) = output.handle.play_raw(source) {
            eprintln!("failed to play sound {index}: {error}");
        }
    }

    /// Mutes or unmutes playback (driven by the NOISE toggle).
    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        if let Some(music) = &self.music {
            music.set_volume(self.volume());
        }
    }

    /// Lowers all audio to [`DUCK_GAIN`] while the settings panel is open.
    pub fn set_ducked(&mut self, ducked: bool) {
        self.ducked = ducked;
        self.voc.lock().unwrap_or_else(std::sync::PoisonError::into_inner).ducked = ducked;
        if let Some(music) = &self.music {
            music.set_volume(self.volume());
        }
    }

    /// Output volume: 0 when muted, [`DUCK_GAIN`] when ducked, else 1.
    fn volume(&self) -> f32 {
        if self.muted { 0.0 } else if self.ducked { DUCK_GAIN } else { 1.0 }
    }

    /// Toggles the optional extra cymbal attenuation without restarting playback.
    pub fn set_soft_cymbals(&self, enabled: bool) {
        self.soft_cymbals.store(enabled, Ordering::Relaxed);
    }

    /// Starts a track when it changes and polls for decoder output on each tick.
    pub fn update_music(&mut self, path: Option<&Path>) {
        if self.music_path.as_deref() != path {
            self.music_load = None;
            self.music_path = path.map(Path::to_path_buf);
            if path.is_none() {
                self.music = None;
            }
            if let Some(output) = &self.output
                && let Some(path) = self.music_path.clone()
            {
                let (sample_rate, music_step) = (output.sample_rate, self.music_step);
                let (send, receive) = std::sync::mpsc::channel();
                match std::thread::Builder::new()
                    .name("jill-cmf".into())
                    .spawn(move || {
                        let _ = send.send(cmf::decode(&path, sample_rate, music_step).map(|mut pcm| {
                            mix_music(&mut pcm, sample_rate);
                            pcm
                        }));
                    }) {
                    Ok(_) => self.music_load = Some(receive),
                    Err(error) => {
                        self.music = None;
                        eprintln!("could not start music decoder: {error}");
                    }
                }
            }
        }
        let Some(load) = &self.music_load else { return };
        let decoded = match load.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("music decoder stopped".into()),
        };
        self.music_load = None;
        let Some(output) = self.output.as_ref() else {
            return;
        };
        match decoded.and_then(|samples| {
            let sink = Sink::try_new(&output.handle).map_err(|error| error.to_string())?;
            sink.set_volume(self.volume());
            sink.append(FmMusicSource::new(
                samples,
                output.sample_rate,
                self.soft_cymbals.clone(),
            ));
            Ok(sink)
        }) {
            Ok(sink) => self.music = Some(sink),
            Err(error) => {
                self.music = None;
                eprintln!(
                    "could not play {:?}: {error}",
                    self.music_path
                );
            }
        }
    }
}

/// Converts a VCL sound to `f32` as DOS plays it: unsigned 8-bit at the format's rate, minus its trimmed tail bytes.
fn decode(sound: &VclSound, format: VocFormat) -> DecodedSound {
    let pcm = sound.pcm();
    DecodedSound {
        sample_rate: format.rate,
        samples: pcm[..pcm.len().saturating_sub(format.trim)].iter().map(|&s| (f32::from(s as u8) - 128.0) / 128.0).collect::<Vec<_>>().into(),
    }
}

/// Maps a [`SoundEvent`] to its VCL sound slot index.
///
/// The four player cues are confirmed by ear against `JILL1.VCL`. Future cues
/// (pickups, enemies, doors, menu) need a slot each, but the original
/// event->sound mapping is not recorded by either port and could not be
/// identified by ear - it must be reverse-engineered from `JILL.EXE`. See the
/// "Sound index -> event mapping" section of `docs/port/08-audio-runtime.md`.
///
/// Returns `None` for events with no assigned sound (including future
/// `#[non_exhaustive]` variants).
fn effect_gain(event: SoundEvent) -> f32 {
    match event {
        // Full Sound Blaster scale (DOSBox bird9: 234 output units per step), scaled to the music mix.
        SoundEvent::Vcl { .. } => VOC_GAIN,
        SoundEvent::PlayerJump => JUMP_GAIN,
        _ => EFFECT_GAIN,
    }
}

fn vcl_index(event: SoundEvent) -> Option<usize> {
    let index = match event {
        SoundEvent::PlayerJump => 1,
        SoundEvent::PlayerFire => 2,
        SoundEvent::PlayerHurt => 3,
        SoundEvent::PlayerDie => 4,
        SoundEvent::PreviewSample(index) | SoundEvent::Vcl { index, .. } => index,
        _ => return None,
    };
    Some(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_opl_music_is_raised_without_pumping_or_consuming_effect_headroom() {
        let mut samples = vec![0.01; 48_000 * 4];
        samples[48_000 * 2..].fill(0.02);
        mix_music(&mut samples, 48_000);
        assert!(samples[20_000] > 0.04);
        assert!((samples[140_000] / samples[20_000] - 2.0).abs() < 0.001);
        assert!(
            samples
                .iter()
                .all(|sample| sample.abs() + EFFECT_GAIN <= 1.0)
        );
    }

    #[test]
    fn gameplay_jump_is_quieter_than_other_effects_and_the_noisemaker_sample() {
        let relative_db = 20.0 * (effect_gain(SoundEvent::PlayerJump) / EFFECT_GAIN).log10();
        assert!((-9.3..-9.0).contains(&relative_db));
        assert_eq!(effect_gain(SoundEvent::PlayerFire), EFFECT_GAIN);
        assert_eq!(effect_gain(SoundEvent::PreviewSample(1)), EFFECT_GAIN);
        assert_eq!(vcl_index(SoundEvent::PlayerJump), Some(1));
    }

    #[test]
    fn fm_treble_shelf_reduces_the_cymbal_band_and_preserves_midrange() {
        for rate in [44_100, 48_000, 96_000] {
            let samples: Vec<f32> = (0..rate / 10)
                .flat_map(|frame| {
                    let t = std::f32::consts::TAU * frame as f32 / rate as f32;
                    [(1600.0 * t).sin(), (9500.0 * t).sin()]
                })
                .collect();
            let count = samples.len();
            let samples: Vec<_> =
                FmMusicSource::new(samples, rate, Arc::new(AtomicBool::new(true)))
                    .take(count)
                    .collect();
            let mut energy = [0.0; 2];
            let steady = &samples[(rate / 20 * 2) as usize..];
            for frame in steady.chunks_exact(2) {
                energy[0] += frame[0] * frame[0];
                energy[1] += frame[1] * frame[1];
            }
            let [mid, high] =
                energy.map(|power| 10.0 * (power / (steady.len() as f32 / 4.0)).log10());
            println!("{rate} Hz output: 1.6 kHz {mid:.2} dB, 9.5 kHz {high:.2} dB");
            assert!(mid.abs() < 0.20);
            assert!((-5.6..-4.6).contains(&high));
        }
    }

    #[test]
    fn toggling_fm_treble_retains_playback_position_and_ramps() {
        let rate = 48_000;
        let samples: Vec<_> = (0..rate / 10 * 2)
            .map(|index| (index as f32 * 0.19).sin())
            .collect();
        let enabled = Arc::new(AtomicBool::new(false));
        let mut source = FmMusicSource::new(samples.clone(), rate, enabled.clone());
        for sample in &samples[..2000] {
            assert_eq!(source.next(), Some(*sample));
        }
        enabled.store(true, Ordering::Relaxed);
        assert!((source.next().unwrap() - samples[2000]).abs() < 0.01);
        assert!(source.blend > 0.0 && source.blend < 0.01);
        for _ in 0..2000 {
            source.next();
        }
        assert_eq!(source.blend, 1.0);
        enabled.store(false, Ordering::Relaxed);
        for _ in 0..2000 {
            source.next();
        }
        assert_eq!(source.blend, 0.0);
        assert_eq!(source.next(), Some(samples[6001]));
    }

    /// Writes `JILL_SONG` rendered raw and through `mix_music` as 48 kHz WAVs into `JILL_SONG_OUT` (DOSBox level checks).
    #[test]
    #[ignore = "needs JILL_SONG, JILL_SONG_OUT and JILL_TEST_CMF_LIBRARY"]
    fn render_song_for_dos_comparison() {
        let (Some(song), Some(out), Some(library)) = (std::env::var_os("JILL_SONG"), std::env::var_os("JILL_SONG_OUT"), std::env::var_os("JILL_TEST_CMF_LIBRARY")) else { return };
        let rate = 48_000;
        let raw = cmf::decode_with_library(Path::new(&song), Path::new(&library), rate, 0).unwrap();
        let mut mixed = raw.clone();
        mix_music(&mut mixed, rate);
        let wav = |pcm: &[f32]| {
            let mut b = Vec::new();
            let len = (pcm.len() * 2) as u32;
            b.extend_from_slice(b"RIFF");
            b.extend_from_slice(&(36 + len).to_le_bytes());
            b.extend_from_slice(b"WAVEfmt ");
            for v in [16u32, 0x0002_0001, rate, rate * 4, 0x0010_0004] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.extend_from_slice(b"data");
            b.extend_from_slice(&len.to_le_bytes());
            for s in pcm {
                b.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
            }
            b
        };
        std::fs::write(Path::new(&out).join("raw.wav"), wav(&raw)).unwrap();
        std::fs::write(Path::new(&out).join("mixed.wav"), wav(&mixed)).unwrap();
    }

    #[test]
    fn level_one_music_is_balanced_through_the_reported_distortion_window() {
        let (Some(data), Some(library)) = (
            std::env::var_os("JILL_DATA_DIR"),
            std::env::var_os("JILL_TEST_CMF_LIBRARY"),
        ) else {
            return;
        };
        let data = jill_data::DataDirectory::new(data);
        let rate = 48_000;
        let rms = |pcm: &[f32]| {
            (pcm.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / pcm.len() as f64).sqrt()
        };
        let mut levels = Vec::new();
        for file in ["FUNKY.DDT", "ZEPPELIN.DDT", "STEALTH.DDT"] {
            let file_path = data.resolve_path_case_insensitive(file).unwrap();
            let mut pcm = cmf::decode_with_library(&file_path, Path::new(&library), rate, 0).unwrap();
            mix_music(&mut pcm, rate);
            let peak = pcm.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
            assert!(peak <= MUSIC_PEAK + f32::EPSILON);
            assert!(pcm.iter().all(|s| s.is_finite()));
            let bands = (18..36)
                .step_by(2)
                .map(|second| {
                    rms(&pcm[second * 2 * rate as usize..(second + 2) * 2 * rate as usize])
                })
                .collect::<Vec<_>>();
            assert!(bands.iter().all(|&rms| rms > 0.025), "{file}: {bands:?}");
            let track_rms = rms(&pcm);
            println!("{file} rms {track_rms:.3}, peak {peak:.3}, 18–36s 2s RMS {bands:.3?}");
            levels.push(track_rms);
        }
        assert!((levels[0] - levels[1]).abs() < 0.02);
    }

    /// Builds a minimal in-memory VCL whose sound slot `index` carries `pcm` at
    /// `frequency`, located just past the table region.
    fn vcl_with_sound(index: usize, pcm: &[i8], frequency: u16) -> VclFile {
        // Sound tables (400) + text tables (240) = 640-byte table region.
        const TABLES_END: usize = 400 + (40 * 4) + (40 * 2);
        let payload_offset = TABLES_END;
        let mut bytes = vec![0u8; payload_offset + pcm.len()];

        // Sound slot: offset (u32 @ index*4), length (u16 @ 200 + index*2),
        // frequency (u16 @ 300 + index*2).
        bytes[index * 4..index * 4 + 4].copy_from_slice(&(payload_offset as u32).to_le_bytes());
        let length_pos = 200 + index * 2;
        bytes[length_pos..length_pos + 2].copy_from_slice(&(pcm.len() as u16).to_le_bytes());
        let freq_pos = 300 + index * 2;
        bytes[freq_pos..freq_pos + 2].copy_from_slice(&frequency.to_le_bytes());

        for (i, &sample) in pcm.iter().enumerate() {
            bytes[payload_offset + i] = sample as u8;
        }

        VclFile::from_bytes(bytes).expect("synthetic VCL should parse")
    }

    /// Unit under test: `AudioBackend::new` decodes VCL PCM as DOS plays it (unsigned, 6250 Hz, last 2 bytes dropped).
    #[test]
    fn decodes_vcl_pcm_to_f32() {
        // Slot 1 is the PlayerJump mapping; bytes 0x80 (silence), 0xC0, 0x00, 0xFF as the parser stores them.
        let vcl = vcl_with_sound(1, &[-128, -64, 0, -1, 5, 6], 6000);
        let backend = AudioBackend::new(&vcl);

        let sound = backend.sounds[1]
            .as_ref()
            .expect("slot 1 must decode to a sound");
        assert_eq!(sound.sample_rate, 6250, "getvoc's time constant 0x60, not the VCL header");
        assert_eq!(sound.samples.to_vec(), vec![0.0, 0.5, -1.0, 127.0 / 128.0], "unsigned 8-bit, centred on 0x80");
    }

    /// Ep1 plays WORX 6250 Hz blocks minus their 2-byte header; Ep2/Ep3 play whole sounds at PIT divisor 196 (1193182 / 196 Hz).
    #[test]
    fn voc_format_follows_each_exe() {
        assert_eq!(VocFormat::for_episode(1), VocFormat { rate: 6250, trim: 2 });
        for ep in [2, 3] {
            let f = VocFormat::for_episode(ep);
            assert_eq!((f.rate, f.trim), ((1_193_182.0f64 / 196.0).round() as u32, 0));
        }
    }

    /// Unit under test: DOS channel rules: a lower priority waits out the playing sound; equal or higher cuts it; `oldpri` outlives the sound.
    #[test]
    fn voc_channel_follows_snd_play_priority() {
        let s = |v: f32| -> Arc<[f32]> { vec![v; 3].into() };
        let mut c = VocChannel::default();
        assert!(c.start(Some(s(0.1)), 5));
        assert!(!c.start(Some(s(0.2)), 4), "busy channel ignores a lower priority");
        assert_eq!(c.next_sample(), 0.1);
        assert!(c.start(Some(s(0.3)), 5), "equal priority cuts in");
        assert_eq!((c.next_sample(), c.next_sample(), c.next_sample(), c.next_sample()), (0.3, 0.3, 0.3, 0.0));
        assert!(c.start(Some(s(0.4)), 1), "an idle channel takes any priority");
        assert!(!c.start(None, 3), "an empty slot plays nothing");
        assert_eq!((c.oldpri, c.next_sample()), (3, 0.4), "but takes oldpri while the old sound plays on");
        assert!(!c.start(Some(s(0.5)), 2), "so a lower priority is now refused");
    }

    /// Unit under test: ducking halves the volume, mute wins, and the digital channel follows.
    #[test]
    fn ducking_halves_volume_and_mute_wins() {
        let mut b = AudioBackend::new(&vcl_with_sound(1, &[0, 1, 2, 3], 6000));
        assert_eq!(b.volume(), 1.0);
        b.set_ducked(true);
        assert_eq!(b.volume(), DUCK_GAIN);
        assert!(b.voc.lock().unwrap().ducked);
        b.set_muted(true);
        assert_eq!(b.volume(), 0.0);
        b.set_muted(false);
        b.set_ducked(false);
        assert_eq!(b.volume(), 1.0);
        assert!(!b.voc.lock().unwrap().ducked);
    }

    /// Unit under test: the event mapping resolves the wired (confirmed) player
    /// cues to distinct, valid VCL slots.
    #[test]
    fn maps_player_events_to_distinct_slots() {
        let slots = [
            vcl_index(SoundEvent::PlayerJump),
            vcl_index(SoundEvent::PlayerFire),
            vcl_index(SoundEvent::PlayerHurt),
            vcl_index(SoundEvent::PlayerDie),
        ];
        assert_eq!(slots, [Some(1), Some(2), Some(3), Some(4)]);
    }

    /// Unit under test: constructing the backend and playing through it never
    /// panics, even with no audio device (headless / CI) - `play` is a silent
    /// no-op, and muting is honored.
    #[test]
    fn play_is_a_safe_no_op_without_a_device() {
        let vcl = vcl_with_sound(1, &[0, 1, 2, 3], 6000);
        let mut backend = AudioBackend::new(&vcl);

        // Whether or not a device exists on the test machine, these must not panic.
        backend.play(SoundEvent::PlayerJump);
        backend.set_muted(true);
        backend.play(SoundEvent::PlayerFire);
        backend.set_muted(false);
    }
}
