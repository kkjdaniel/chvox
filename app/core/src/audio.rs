//! Microphone, cable and headset.
use crate::engine::{CHUNK, MIC_RATE, RATE};
use crate::system;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, ErrorKind, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use sherpa_onnx::LinearResampler;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

/// Speech waiting to be played on one output.
pub struct Player {
    waiting: Mutex<VecDeque<f32>>,
    /// A sample heard at the same time as the speech, so that neither holds the other up.
    over: Mutex<VecDeque<f32>>,
    /// The loudest sample played since last asked, as bits.
    peak: AtomicU32,
    /// The volume wanted and the volume now, as bits. The second follows the first smoothly.
    volume: AtomicU32,
    gain: AtomicU32,
}

impl Default for Player {
    fn default() -> Self {
        let full = || AtomicU32::new(1f32.to_bits());
        Self {
            waiting: Mutex::default(),
            over: Mutex::default(),
            peak: AtomicU32::default(),
            volume: full(),
            gain: full(),
        }
    }
}

impl Player {
    pub fn add(&self, sound: &[f32]) {
        self.waiting.lock().unwrap().extend(sound);
    }

    /// Sets the volume: 1 leaves the sound as it is, 2 sounds about twice as loud, 0 is silent.
    pub fn set_volume(&self, volume: f32) {
        let gain = volume.clamp(0.0, 2.0).powf(1.66);
        self.volume.store(gain.to_bits(), Relaxed);
    }

    /// Plays something on top of the speech from now on, in place of anything else played like this.
    pub fn lay_over(&self, sound: &[f32]) {
        *self.over.lock().unwrap() = sound.iter().copied().collect();
    }

    /// Seconds of sound still to be played.
    pub fn seconds(&self) -> f64 {
        self.waiting.lock().unwrap().len() as f64 / RATE as f64
    }

    /// A short tone laid over whatever is playing right now.
    pub fn beep(&self, pitch: f32) {
        let mut waiting = self.waiting.lock().unwrap();
        let length = RATE * 9 / 100;
        if waiting.len() < length {
            waiting.resize(length, 0.0);
        }
        for (i, v) in waiting.iter_mut().take(length).enumerate() {
            let t = i as f32 / RATE as f32;
            *v += 0.12 * (std::f32::consts::TAU * pitch * t).sin() * ((0.09 - t) / 0.02).min(1.0);
        }
    }

    /// Hands over the next samples, the same on every channel, with silence once they run out.
    pub fn fill(&self, out: &mut [f32], channels: usize) {
        let mut waiting = self.waiting.lock().unwrap();
        let mut over = self.over.lock().unwrap();
        let mut peak = f32::from_bits(self.peak.load(Relaxed));
        let volume = f32::from_bits(self.volume.load(Relaxed));
        let mut gain = f32::from_bits(self.gain.load(Relaxed));
        for frame in out.chunks_mut(channels) {
            gain += (volume - gain) * 0.002;
            if (volume - gain).abs() < 0.0005 {
                gain = volume;
            }
            let next = |queue: &mut VecDeque<f32>| queue.pop_front().unwrap_or(0.0);
            let sample = limit((next(&mut waiting) + next(&mut over)) * gain);
            peak = peak.max(sample.abs());
            frame.fill(sample);
        }
        self.peak.store(peak.to_bits(), Relaxed);
        self.gain.store(gain.to_bits(), Relaxed);
    }

    /// The loudest sound played since this was last asked, 0 to 1.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Relaxed))
    }
}

/// Rounds off peaks that would otherwise be cut off harshly. Leaves everything below 0.8 alone.
fn limit(sample: f32) -> f32 {
    let over = sample.abs() - 0.8;
    if over <= 0.0 {
        return sample;
    }
    (0.8 + 0.18 * (over / 0.18).tanh()).copysign(sample)
}

/// A device someone picked. The name is kept so it can still be shown when unplugged.
#[derive(Clone, PartialEq, Debug)]
pub struct Picked {
    pub id: String,
    pub name: String,
}

/// The devices to use; None means whatever suits best.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Choice {
    pub mic: Option<Picked>,
    /// Where the voice goes for Discord to pick up.
    pub cable: Option<Picked>,
    pub headset: Option<Picked>,
}

/// Everything there is to choose from.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Lists {
    pub mics: Vec<Picked>,
    pub outputs: Vec<Picked>,
}

impl Lists {
    pub fn find() -> Self {
        let host = cpal::default_host();
        let list = |all: Result<Vec<Device>, cpal::Error>| {
            all.unwrap_or_default().iter().filter_map(picked).collect()
        };
        Self {
            mics: list(host.input_devices().map(Iterator::collect)),
            outputs: list(host.output_devices().map(Iterator::collect)),
        }
    }
}

fn picked(device: &Device) -> Option<Picked> {
    let id = device.id().ok()?.to_string();
    Some(Picked {
        id,
        name: name(device),
    })
}

/// Part of the virtual cable, so never a real microphone or headset.
pub fn is_cable(name: &str) -> bool {
    let name = name.to_lowercase();
    system::CABLE_PARTS.iter().any(|part| name.contains(part))
}

pub struct Devices {
    mic: Device,
    cable: Device,
    headset: Device,
    pub mic_name: String,
    pub cable_name: String,
    pub headset_name: String,
    /// Picked devices that are not there, so something else is used.
    pub absent: Vec<String>,
}

/// What can go wrong while finding the devices.
pub enum Missing {
    Cable,
    Other(String),
}

fn name(device: &Device) -> String {
    device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_default()
}

impl Devices {
    /// Finds all three: the picked ones if they are there, or else the most suitable.
    pub fn find(choice: &Choice) -> Result<Self, Missing> {
        let host = cpal::default_host();
        let list = |found: Result<_, cpal::Error>| {
            found.map_err(|e| Missing::Other(format!("{}: {e}", system::AUDIO)))
        };
        let mics: Vec<Device> = list(host.input_devices().map(Iterator::collect))?;
        let outputs: Vec<Device> = list(host.output_devices().map(Iterator::collect))?;
        let mut absent = vec![];
        let mut wanted = |pick: &Option<Picked>, all: &[Device]| {
            let pick = pick.as_ref()?;
            let same = |d: &&Device| d.id().is_ok_and(|id| id.to_string() == pick.id);
            let found = all.iter().find(same).cloned();
            if found.is_none() {
                absent.push(pick.name.clone());
            }
            found
        };
        let suitable = |default: Option<Device>, all: &[Device], kind: &str| {
            let usable = |d: &&Device| !is_cable(&name(d));
            let headset = |d: &&Device| usable(d) && name(d).to_lowercase().contains("head");
            (default.filter(|d| usable(&d)))
                .or_else(|| all.iter().find(headset).cloned())
                .or_else(|| all.iter().find(usable).cloned())
                .ok_or_else(|| Missing::Other(format!("No {kind} was found.")))
        };

        let cable = wanted(&choice.cable, &outputs)
            .or_else(|| {
                let called = |start: &&str| outputs.iter().find(|d| name(d).starts_with(*start));
                system::CABLES.iter().find_map(called).cloned()
            })
            .ok_or(Missing::Cable)?;
        let mic = match wanted(&choice.mic, &mics) {
            Some(mic) => mic,
            None => suitable(host.default_input_device(), &mics, "microphone")?,
        };
        let headset = match wanted(&choice.headset, &outputs) {
            Some(headset) => headset,
            None => suitable(host.default_output_device(), &outputs, "headset")?,
        };
        Ok(Self {
            mic_name: name(&mic),
            cable_name: name(&cable),
            headset_name: name(&headset),
            mic,
            cable,
            headset,
            absent,
        })
    }

    /// Whether Discord and the headset share a device, which would play everything twice.
    pub fn shared_output(&self) -> bool {
        matches!((self.cable.id(), self.headset.id()), (Ok(a), Ok(b)) if a == b)
    }

    pub fn play_to_cable(
        &self,
        player: Arc<Player>,
        lost: Sender<String>,
    ) -> Result<Stream, String> {
        play(&self.cable, player, lost)
            .map_err(|e| format!("{} could not be opened: {e}", self.cable_name))
    }

    pub fn play_to_headset(
        &self,
        player: Arc<Player>,
        lost: Sender<String>,
    ) -> Result<Stream, String> {
        play(&self.headset, player, lost)
            .map_err(|e| format!("{} could not be opened: {e}", self.headset_name))
    }

    /// Hands over the microphone as chunks of the size and rate the speech detector wants, as they come.
    pub fn listen(
        &self,
        hear: impl FnMut(Vec<f32>) + Send + 'static,
        lost: Sender<String>,
    ) -> Result<Stream, String> {
        let problem = |e: cpal::Error| match e.kind() {
            ErrorKind::PermissionDenied => system::MIC_BLOCKED.to_string(),
            _ => format!("{} could not be opened: {e}", self.mic_name),
        };
        let supported = self.mic.default_input_config().map_err(problem)?;
        let config = supported.config();
        let stream = match supported.sample_format() {
            SampleFormat::F32 => record::<f32>(&self.mic, config, hear, lost),
            SampleFormat::I16 => record::<i16>(&self.mic, config, hear, lost),
            SampleFormat::I32 => record::<i32>(&self.mic, config, hear, lost),
            other => {
                return Err(format!(
                    "{} uses an unsupported format ({other}).",
                    self.mic_name
                ));
            }
        };
        stream.map_err(problem)
    }
}

/// Reports a device that has stopped working. After nearly any error cpal gives up on the device, so only
/// the few it carries on after are left out.
fn report(lost: Sender<String>) -> impl FnMut(cpal::Error) + Send + 'static {
    move |e| {
        if !matches!(
            e.kind(),
            ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged
        ) {
            let _ = lost.send("A sound device was unplugged or changed.".to_string());
        }
    }
}

fn play(device: &Device, player: Arc<Player>, lost: Sender<String>) -> Result<Stream, cpal::Error> {
    let usual = device.default_output_config()?;
    let channels = usual.channels().min(2);
    let sample_rate = if system::CONVERTS {
        RATE as u32
    } else {
        usual.sample_rate()
    };
    let config = StreamConfig {
        channels,
        sample_rate,
        buffer_size: cpal::BufferSize::Default,
    };
    let mut feed = Feed::new(player, sample_rate as usize).ok_or(ErrorKind::UnsupportedConfig)?;
    let fill = move |out: &mut [f32], _: &_| feed.fill(out, channels.into());
    let stream = device.build_output_stream(config, fill, report(lost), None)?;
    stream.play()?;
    Ok(stream)
}

fn record<T>(
    device: &Device,
    config: StreamConfig,
    mut hear: impl FnMut(Vec<f32>) + Send + 'static,
    lost: Sender<String>,
) -> Result<Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let mut slicer = Slicer::new(config.sample_rate as usize, config.channels.into());
    let slice = move |data: &[T], _: &_| {
        slicer.add(data.iter().map(|v| f32::from_sample_(*v)), &mut hear);
    };
    let stream = device.build_input_stream(config, slice, report(lost), None)?;
    stream.play()?;
    Ok(stream)
}

/// Brings what a player hands over to the rate of the device.
struct Feed {
    player: Arc<Player>,
    resampler: Option<LinearResampler>,
    /// Converted, but not asked for yet.
    ready: VecDeque<f32>,
}

impl Feed {
    /// None if the rate makes no sense.
    fn new(player: Arc<Player>, rate: usize) -> Option<Self> {
        let resampler = if rate == RATE {
            None
        } else {
            Some(LinearResampler::create(RATE as i32, rate as i32)?)
        };
        Some(Self {
            player,
            resampler,
            ready: VecDeque::new(),
        })
    }

    fn fill(&mut self, out: &mut [f32], channels: usize) {
        let Some(resampler) = &self.resampler else {
            return self.player.fill(out, channels);
        };
        while self.ready.len() < out.len() / channels {
            // Only a little at a time, because whatever is left over is heard that much later.
            let mut block = [0.0; RATE / 500];
            self.player.fill(&mut block, 1);
            let converted = resampler.resample(&block, false);
            if converted.is_empty() {
                break; // it failed, and silence is better than never returning
            }
            self.ready.extend(converted);
        }
        for frame in out.chunks_mut(channels) {
            frame.fill(self.ready.pop_front().unwrap_or(0.0));
        }
    }
}

/// Turns whatever the microphone gives into mono chunks at the recogniser's rate.
struct Slicer {
    channels: usize,
    resampler: Option<LinearResampler>,
    waiting: Vec<f32>,
}

impl Slicer {
    fn new(rate: usize, channels: usize) -> Self {
        let resampler = if rate == MIC_RATE {
            None
        } else {
            LinearResampler::create(rate as i32, MIC_RATE as i32)
        };
        Self {
            channels: channels.max(1),
            resampler,
            waiting: vec![],
        }
    }

    fn add(&mut self, samples: impl Iterator<Item = f32>, mut send: impl FnMut(Vec<f32>)) {
        let samples: Vec<f32> = samples.collect();
        let mono: Vec<f32> = samples
            .chunks_exact(self.channels)
            .map(|f| f.iter().sum::<f32>() / self.channels as f32)
            .collect();
        match &self.resampler {
            Some(resampler) => self.waiting.extend(resampler.resample(&mono, false)),
            None => self.waiting.extend(mono),
        }
        while self.waiting.len() >= CHUNK {
            send(self.waiting.drain(..CHUNK).collect());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::loudest;

    #[test]
    fn player_plays_in_order_then_silence() {
        let player = Player::default();
        player.add(&[0.1, 0.2]);
        let mut out = [9.0; 6];
        player.fill(&mut out, 2);
        assert_eq!(out, [0.1, 0.1, 0.2, 0.2, 0.0, 0.0]);
    }

    #[test]
    fn a_sample_is_heard_with_the_speech_and_stops_alone() {
        let player = Player::default();
        player.add(&[0.1; 4]);
        player.lay_over(&[0.2; 4]);
        let mut out = [0.0; 2];
        player.fill(&mut out, 1);
        assert!(out.iter().all(|v| (v - 0.3).abs() < 1e-6), "{out:?}");
        player.lay_over(&[]);
        player.fill(&mut out, 1);
        assert_eq!(out, [0.1, 0.1]);
    }

    #[test]
    fn volume_changes_smoothly() {
        let player = Player::default();
        player.add(&[0.7; 8000]);
        player.set_volume(0.5);
        let mut out = [0.0; 8000];
        player.fill(&mut out, 1);
        assert!(
            out[0] > 0.69 && (out[7999] - 0.2215).abs() < 0.001,
            "{}",
            out[7999]
        );
        assert!(out.windows(2).all(|w| (w[1] - w[0]).abs() < 0.002));
    }

    #[test]
    fn extra_volume_never_distorts() {
        let player = Player::default();
        player.set_volume(2.0);
        player.add(&[0.9; 8000]);
        let mut out = [0.0; 8000];
        player.fill(&mut out, 1);
        assert!(loudest(&out) < 1.0 && out[7999] > 0.95);
        assert_eq!(limit(-0.5), -0.5);
    }

    /// One second of a tone, as a device at this rate gets it.
    fn heard_at(rate: usize) -> (Vec<f32>, f64) {
        let player = Arc::new(Player::default());
        let tone = |i| (std::f32::consts::TAU * 440.0 * i as f32 / RATE as f32).sin() * 0.5;
        player.add(&(0..RATE * 2).map(tone).collect::<Vec<_>>());
        let mut feed = Feed::new(player.clone(), rate).unwrap();
        let mut heard = vec![0.0; rate * 2];
        // Not a round number, so that there is always something left over.
        heard.chunks_mut(2 * 441).for_each(|out| feed.fill(out, 2));
        assert!(heard.chunks(2).all(|f| f[0] == f[1]), "{rate}");
        (heard.iter().step_by(2).copied().collect(), player.seconds())
    }

    #[test]
    fn the_voice_sounds_the_same_at_any_rate() {
        for rate in [16000, 24000, 44100, 48000, 96000] {
            let (heard, left) = heard_at(rate);
            // Played at the right speed, with next to nothing held back.
            assert!((left - 1.0).abs() < 0.003, "{rate}: {left}");
            // The same tone, without a gap or a jump anywhere. It takes a moment to begin.
            for (i, v) in heard.iter().enumerate().skip(rate / 100) {
                let t = i as f32 / rate as f32;
                let tone = (std::f32::consts::TAU * 440.0 * t).sin() * 0.5;
                assert!((v - tone).abs() < 0.01, "{rate}: {v} and not {tone} at {i}");
            }
        }
    }

    #[test]
    fn stereo_48k_becomes_mono_16k_chunks() {
        let mut slicer = Slicer::new(48000, 2);
        let tone =
            |i: usize| (std::f32::consts::TAU * 440.0 * (i / 2) as f32 / 48000.0).sin() * 0.5;
        let mut chunks = vec![];
        for start in 0..100 {
            slicer.add((start * 960..(start + 1) * 960).map(tone), |c| {
                chunks.push(c)
            });
        }
        // One second in, so just under one second out: 31 full chunks.
        assert_eq!(chunks.len(), 31);
        assert!(chunks.iter().all(|c| c.len() == CHUNK));
        let peak = crate::engine::loudest(&chunks[10]);
        assert!((peak - 0.5).abs() < 0.03, "{peak}");
    }
}
