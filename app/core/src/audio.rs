use crate::engine::{CHUNK, MIC_RATE, RATE};
use crate::recording::{self, Tap};
use crate::system;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, DeviceType, ErrorKind, FromSample, Host, SampleFormat, SizedSample, Stream};
use cpal::{InterfaceType, StreamConfig};
use sherpa_onnx::LinearResampler;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) const EDGE: f32 = RATE as f32 / 50.0;

pub struct Player {
    waiting: Mutex<VecDeque<f32>>,
    over: Mutex<VecDeque<f32>>,
    peak: AtomicU32,
    volume: AtomicU32,
    gain: AtomicU32,
    fades: AtomicBool,
    edge: AtomicU32,
    direct: Mutex<Direct>,
    pub tap: Arc<Tap>,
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
            fades: AtomicBool::default(),
            edge: full(),
            direct: Mutex::default(),
            tap: Arc::default(),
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

    pub fn fade_when_late(&self, fades: bool) {
        self.fades.store(fades, Relaxed);
    }

    /// Plays something on top of the speech from now on, in place of anything else played like this.
    pub fn lay_over(&self, sound: &[f32]) {
        *self.over.lock().unwrap() = sound.iter().copied().collect();
    }

    pub fn seconds(&self) -> f64 {
        self.waiting.lock().unwrap().len() as f64 / RATE as f64
    }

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
        let fades = self.fades.load(Relaxed);
        let mut edge = f32::from_bits(self.edge.load(Relaxed));
        for frame in out.chunks_mut(channels) {
            gain += (volume - gain) * 0.002;
            if (volume - gain).abs() < 0.0005 {
                gain = volume;
            }
            let next = |queue: &mut VecDeque<f32>| queue.pop_front().unwrap_or(0.0);
            edge = match fades {
                true => (edge + 1.0 / EDGE)
                    .min(waiting.len() as f32 / EDGE)
                    .min(1.0),
                false => 1.0,
            };
            let sample = limit((next(&mut waiting) * edge + next(&mut over)) * gain);
            peak = peak.max(sample.abs());
            frame.fill(sample);
        }
        self.peak.store(peak.to_bits(), Relaxed);
        self.gain.store(gain.to_bits(), Relaxed);
        self.edge.store(edge.to_bits(), Relaxed);
    }

    fn fill_direct(&self, out: &mut [f32], channels: usize) {
        let loudest = self.direct.lock().unwrap().fill(out, channels);
        let peak = f32::from_bits(self.peak.load(Relaxed)).max(loudest);
        self.peak.store(peak.to_bits(), Relaxed);
    }

    /// The loudest sound played since this was last asked, 0 to 1.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Relaxed))
    }
}

#[derive(Default)]
struct Direct {
    waiting: VecDeque<f32>,
    rate: usize,
    given: usize,
    flowing: bool,
}

impl Direct {
    fn add(&mut self, sound: &[f32]) {
        self.given = sound.len().max(self.given - self.given / 50);
        self.waiting.extend(sound);
    }

    fn fill(&mut self, out: &mut [f32], channels: usize) -> f32 {
        let enough = self.given + out.len() / channels;
        // The two devices never run at quite the same speed, so it would be heard later and later.
        if self.waiting.len() > enough * 2 + self.rate / 50 {
            self.waiting.drain(..self.waiting.len() - enough);
        }
        self.flowing |= self.given > 0 && self.waiting.len() >= enough;
        let mut loudest = 0f32;
        for frame in out.chunks_mut(channels) {
            if !self.flowing {
                break;
            }
            let Some(sample) = self.waiting.pop_front() else {
                self.flowing = false;
                break;
            };
            loudest = loudest.max(sample.abs());
            for v in frame {
                *v = match *v == 0.0 {
                    true => sample,
                    false => limit(*v + sample),
                };
            }
        }
        loudest
    }
}

struct Shortcut<O> {
    player: Arc<Player>,
    open: O,
    was_open: bool,
    resampler: Option<LinearResampler>,
}

impl<O: Fn() -> bool> Shortcut<O> {
    fn new(player: Arc<Player>, rate: usize, open: O) -> Self {
        let wanted = player.direct.lock().unwrap().rate;
        let resampler = if rate == wanted {
            None
        } else {
            LinearResampler::create(rate as i32, wanted as i32)
        };
        Self {
            player,
            open,
            was_open: false,
            resampler,
        }
    }

    fn pass(&mut self, sound: &[f32]) {
        let was = std::mem::replace(&mut self.was_open, (self.open)());
        if !self.was_open {
            return;
        }
        let converted = self.resampler.as_ref().map(|r| r.resample(sound, false));
        let mut direct = self.player.direct.lock().unwrap();
        if !was {
            *direct = Direct {
                rate: direct.rate,
                ..Default::default()
            };
        }
        direct.add(converted.as_deref().unwrap_or(sound));
    }
}

fn limit(sample: f32) -> f32 {
    let over = sample.abs() - 0.8;
    if over <= 0.0 {
        return sample;
    }
    (0.8 + 0.18 * (over / 0.18).tanh()).copysign(sample)
}

#[derive(Clone, PartialEq, Debug)]
pub struct Picked {
    pub id: String,
    pub name: String,
}

const NOBODY: &str = "none";

impl Picked {
    pub fn nobody() -> Self {
        Self {
            id: NOBODY.into(),
            name: "None (recording only)".into(),
        }
    }

    pub fn is_nobody(&self) -> bool {
        self.id == NOBODY
    }
}

/// The devices to use; None means whatever suits best.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Choice {
    pub mic: Option<Picked>,
    pub cable: Option<Picked>,
    pub headset: Option<Picked>,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Lists {
    pub mics: Vec<Picked>,
    pub outputs: Vec<Picked>,
}

impl Lists {
    pub fn find() -> Self {
        let list = |all: Vec<Device>| all.iter().filter_map(picked).collect();
        let (mics, outputs) = ask(all).unwrap_or_default();
        Self {
            mics: list(mics),
            outputs: list(outputs),
        }
    }
}

/// Asks the system about its sound devices, always through the same host. Devices are looked up again and
/// again, and on Linux most new hosts leave a connection open for good, until the sound server takes no more.
fn ask<T>(question: impl Fn(&Host) -> Result<T, cpal::Error>) -> Result<T, cpal::Error> {
    static HOST: Mutex<Option<Host>> = Mutex::new(None);
    let mut kept = HOST.lock().unwrap_or_else(|e| e.into_inner());
    // The sound server may have started since, and is better than doing without.
    let best = cpal::available_hosts().first().copied();
    if let Some(host) = kept.as_ref().filter(|host| Some(host.id()) == best)
        && let Ok(answer) = question(host)
    {
        return Ok(answer);
    }
    question(kept.insert(cpal::default_host()))
}

fn all(host: &Host) -> Result<(Vec<Device>, Vec<Device>), cpal::Error> {
    Ok((
        host.input_devices()?.collect(),
        host.output_devices()?.collect(),
    ))
}

fn picked(device: &Device) -> Option<Picked> {
    let id = device.id().ok()?.to_string();
    Some(Picked {
        id,
        name: name(device),
    })
}

pub fn is_cable(name: &str) -> bool {
    let name = name.to_lowercase();
    system::CABLE_PARTS.iter().any(|part| name.contains(part))
}

fn is_loudspeaker(device: &Device) -> bool {
    let Ok(about) = device.description() else {
        return false;
    };
    if is_cable(about.name()) {
        return false;
    }
    let id = device.id().map(|id| id.to_string()).unwrap_or_default();
    about.device_type() == DeviceType::Speaker
        || about.interface_type() == InterfaceType::Hdmi
        || sounds_loud(&format!("{} {id}", about.name()))
}

fn sounds_loud(name: &str) -> bool {
    let name = name.to_lowercase();
    let parts = ["speaker", "built-in audio", "hdmi"];
    parts.iter().any(|part| name.contains(part))
}

pub struct Devices {
    mic: Device,
    cable: Option<Device>,
    headset: Device,
    pub mic_name: String,
    pub cable_name: String,
    pub headset_name: String,
    pub absent: Vec<String>,
}

pub enum Missing {
    /// Nowhere for the voice to go: no virtual cable, nor the output that was picked, if one was.
    Cable(Option<String>),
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
        let found = ask(|host| {
            let defaults = (host.default_input_device(), host.default_output_device());
            Ok((all(host)?, defaults))
        });
        let ((mics, outputs), (usual_mic, usual_output)) =
            found.map_err(|e| Missing::Other(format!("{}: {e}", system::AUDIO)))?;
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

        let cable = match &choice.cable {
            Some(pick) if pick.is_nobody() => None,
            pick => Some(
                wanted(pick, &outputs)
                    .or_else(|| {
                        let called =
                            |start: &&str| outputs.iter().find(|d| name(d).starts_with(*start));
                        system::CABLES.iter().find_map(called).cloned()
                    })
                    .ok_or_else(|| {
                        let device = pick.as_ref().filter(|pick| !is_cable(&pick.name));
                        Missing::Cable(device.map(|pick| pick.name.clone()))
                    })?,
            ),
        };
        let mic = match wanted(&choice.mic, &mics) {
            Some(mic) => mic,
            None => suitable(usual_mic, &mics, "microphone")?,
        };
        let headset = match wanted(&choice.headset, &outputs) {
            Some(headset) => headset,
            None => suitable(usual_output, &outputs, "headset")?,
        };
        Ok(Self {
            mic_name: name(&mic),
            cable_name: cable.as_ref().map(name).unwrap_or_default(),
            headset_name: name(&headset),
            mic,
            cable,
            headset,
            absent,
        })
    }

    pub fn shared_output(&self) -> bool {
        let cable = self.cable.as_ref().map(Device::id);
        matches!((cable, self.headset.id()), (Some(Ok(a)), Ok(b)) if a == b)
    }

    pub fn takes_your_voice(&self) -> bool {
        self.cable
            .as_ref()
            .is_some_and(|cable| !is_loudspeaker(cable))
    }

    pub fn play_to_cable(
        &self,
        player: Arc<Player>,
        lost: Sender<String>,
    ) -> Result<Playing, String> {
        let Some(cable) = &self.cable else {
            let playing = play_to_nobody(player).ok_or("The voice could not be converted.")?;
            return Ok(Playing::ToNobody(playing));
        };
        play(cable, player, lost)
            .map(Playing::ToDevice)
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
    /// While `direct` says so, it also goes straight to `output`, which has to be open already. `taps` get it
    /// just as the microphone gives it.
    pub fn listen(
        &self,
        output: Arc<Player>,
        direct: impl Fn() -> bool + Send + 'static,
        taps: [Arc<Tap>; 2],
        hear: impl FnMut(Vec<f32>) + Send + 'static,
        lost: Sender<String>,
    ) -> Result<Stream, String> {
        let problem = |e: cpal::Error| match e.kind() {
            ErrorKind::PermissionDenied => system::MIC_BLOCKED.to_string(),
            _ => format!("{} could not be opened: {e}", self.mic_name),
        };
        let supported = self.mic.default_input_config().map_err(problem)?;
        let config = supported.config();
        let shortcut = Shortcut::new(output, config.sample_rate as usize, direct);
        let stream = match supported.sample_format() {
            SampleFormat::F32 => record::<f32>(&self.mic, config, shortcut, taps, hear, lost),
            SampleFormat::I16 => record::<i16>(&self.mic, config, shortcut, taps, hear, lost),
            SampleFormat::I32 => record::<i32>(&self.mic, config, shortcut, taps, hear, lost),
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

/// After nearly any error cpal gives up on the device, so only the few it carries on after are left out.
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
    // Your own voice would lose its high tones at the rate of the voice. Besides, a Mac would switch the
    // whole device to another rate, and most devices cannot run at that one.
    let sample_rate = usual.sample_rate();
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

/// Goes on until it is dropped.
pub enum Playing {
    ToDevice(Stream),
    ToNobody(Sender<()>),
}

fn play_to_nobody(player: Arc<Player>) -> Option<Sender<()>> {
    const PART: Duration = Duration::from_millis(10);
    let mut feed = Feed::new(player, recording::RATE)?;
    let (playing, dropped) = channel();
    std::thread::spawn(move || {
        let mut part = [0.0; recording::RATE / 100];
        let mut next = Instant::now() + PART;
        let wait =
            |next: Instant| dropped.recv_timeout(next.saturating_duration_since(Instant::now()));
        while wait(next) == Err(RecvTimeoutError::Timeout) {
            feed.fill(&mut part, 1);
            next += PART;
            if next.elapsed() > PART * 10 {
                next = Instant::now();
            }
        }
    });
    Some(playing)
}

fn record<T>(
    device: &Device,
    config: StreamConfig,
    mut shortcut: Shortcut<impl Fn() -> bool + Send + 'static>,
    taps: [Arc<Tap>; 2],
    mut hear: impl FnMut(Vec<f32>) + Send + 'static,
    lost: Sender<String>,
) -> Result<Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let mut slicer = Slicer::new(config.sample_rate as usize);
    let mut mixer = Mixer::new(config.channels.into());
    let slice = move |data: &[T], _: &_| {
        let sound = mixer.mix(data.iter().map(|v| f32::from_sample_(*v)));
        shortcut.pass(&sound);
        for tap in &taps {
            tap.pass(config.sample_rate as usize, sound.iter().copied());
        }
        slicer.add(&sound, &mut hear);
    };
    let stream = device.build_input_stream(config, slice, report(lost), None)?;
    stream.play()?;
    Ok(stream)
}

struct Feed {
    player: Arc<Player>,
    rate: usize,
    resampler: Option<LinearResampler>,
    ready: VecDeque<f32>,
}

impl Feed {
    fn new(player: Arc<Player>, rate: usize) -> Option<Self> {
        let resampler = if rate == RATE {
            None
        } else {
            Some(LinearResampler::create(RATE as i32, rate as i32)?)
        };
        *player.direct.lock().unwrap() = Direct {
            rate,
            ..Default::default()
        };
        Some(Self {
            player,
            rate,
            resampler,
            ready: VecDeque::new(),
        })
    }

    fn fill(&mut self, out: &mut [f32], channels: usize) {
        self.fill_voice(out, channels);
        self.player.fill_direct(out, channels);
        let heard = out.iter().step_by(channels).copied();
        self.player.tap.pass(self.rate, heard);
    }

    fn fill_voice(&mut self, out: &mut [f32], channels: usize) {
        let Some(resampler) = &self.resampler else {
            return self.player.fill(out, channels);
        };
        while self.ready.len() < out.len() / channels {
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

struct Mixer {
    power: Vec<f32>,
}

impl Mixer {
    fn new(channels: usize) -> Self {
        Self {
            power: vec![0.0; channels.max(1)],
        }
    }

    fn mix(&mut self, samples: impl Iterator<Item = f32>) -> Vec<f32> {
        let samples: Vec<f32> = samples.collect();
        let count = self.power.len();
        let frames = samples.chunks_exact(count);
        for (channel, power) in self.power.iter_mut().enumerate() {
            let now = frames.clone().map(|f| f[channel] * f[channel]).sum::<f32>();
            *power = (now / frames.len().max(1) as f32).max(*power * 0.998);
        }
        let least = self.power.iter().copied().fold(0.0, f32::max) / 100.0;
        let used: Vec<usize> = (0..count).filter(|c| self.power[*c] >= least).collect();
        frames
            .map(|f| used.iter().map(|c| f[*c]).sum::<f32>() / used.len() as f32)
            .collect()
    }
}

struct Slicer {
    resampler: Option<LinearResampler>,
    waiting: Vec<f32>,
}

impl Slicer {
    fn new(rate: usize) -> Self {
        let resampler = if rate == MIC_RATE {
            None
        } else {
            LinearResampler::create(rate as i32, MIC_RATE as i32)
        };
        Self {
            resampler,
            waiting: vec![],
        }
    }

    fn add(&mut self, sound: &[f32], mut send: impl FnMut(Vec<f32>)) {
        match &self.resampler {
            Some(resampler) => self.waiting.extend(resampler.resample(sound, false)),
            None => self.waiting.extend(sound),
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
    use crate::recording::Recording;

    #[test]
    fn player_plays_in_order_then_silence() {
        let player = Player::default();
        player.add(&[0.1, 0.2]);
        let mut out = [9.0; 6];
        player.fill(&mut out, 2);
        assert_eq!(out, [0.1, 0.1, 0.2, 0.2, 0.0, 0.0]);
    }

    #[test]
    fn speech_that_runs_out_fades_and_comes_back_as_gently() {
        let player = Player::default();
        player.fade_when_late(true);
        let mut out = [0.0; RATE / 5];
        player.add(&[0.5; RATE / 10]);
        player.fill(&mut out, 1);
        player.add(&[0.5; RATE / 5]);
        let mut more = [0.0; RATE / 10];
        player.fill(&mut more, 1);
        assert_eq!(more[more.len() - 1], 0.5);
        let all = [&out[..], &more[..]].concat();
        assert!(all.windows(2).all(|w| (w[1] - w[0]).abs() < 0.002));
    }

    #[test]
    fn storyteller_stays_as_loud_when_its_next_piece_only_just_comes() {
        let player = Player::default();
        player.add(&[0.5; EDGE as usize / 2]);
        for _ in 0..5 {
            player.add(&[0.5; RATE * 64 / 1000]);
            let mut out = [0.0; RATE * 64 / 1000];
            player.fill(&mut out, 1);
            assert!(out.iter().all(|v| *v == 0.5));
        }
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

    fn heard_at(rate: usize) -> (Vec<f32>, f64) {
        let player = Arc::new(Player::default());
        let tone = |i| (std::f32::consts::TAU * 440.0 * i as f32 / RATE as f32).sin() * 0.5;
        player.add(&(0..RATE * 2).map(tone).collect::<Vec<_>>());
        let mut feed = Feed::new(player.clone(), rate).unwrap();
        let mut heard = vec![0.0; rate * 2];
        heard.chunks_mut(2 * 441).for_each(|out| feed.fill(out, 2));
        assert!(heard.chunks(2).all(|f| f[0] == f[1]), "{rate}");
        (heard.iter().step_by(2).copied().collect(), player.seconds())
    }

    #[test]
    fn the_voice_sounds_the_same_at_any_rate() {
        for rate in [16000, 24000, 44100, 48000, 96000] {
            let (heard, left) = heard_at(rate);
            assert!((left - 1.0).abs() < 0.003, "{rate}: {left}");
            for (i, v) in heard.iter().enumerate().skip(rate / 100) {
                let t = i as f32 / rate as f32;
                let tone = (std::f32::consts::TAU * 440.0 * t).sin() * 0.5;
                assert!((v - tone).abs() < 0.01, "{rate}: {v} and not {tone} at {i}");
            }
        }
    }

    #[test]
    fn a_voice_that_nobody_hears_still_takes_its_time() {
        let player = Arc::new(Player::default());
        player.add(&[0.5; RATE * 5]);
        let playing = play_to_nobody(player.clone()).unwrap();
        let wait_until = |what: &str, done: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !done() {
                assert!(start.elapsed() < Duration::from_secs(20), "{what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait_until("it plays", &|| player.seconds() < 4.95);
        assert!(player.seconds() > 3.0, "{}", player.seconds());
        assert!(player.take_peak() > 0.4);
        drop(playing);
        wait_until("it ends", &|| Arc::strong_count(&player) == 1);
        let left = player.seconds();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(player.seconds(), left, "it went on");
    }

    #[test]
    fn recording_changes_nothing_that_is_heard() {
        let folder = std::env::temp_dir().join(format!("chvox-heard-{}", std::process::id()));
        let play = |recorded: bool| {
            let player = Arc::new(Player::default());
            player.add(&[0.5; RATE]);
            let start = || Recording::start(folder.clone(), player.tap.clone(), None, || false);
            let recording = recorded.then(start);
            let heard = passed(&player, 44100, 50, |block| block > 20);
            drop(recording);
            heard
        };
        assert_eq!(play(false), play(true));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    fn passed(
        player: &Arc<Player>,
        rate: usize,
        blocks: usize,
        open: impl Fn(usize) -> bool,
    ) -> Vec<f32> {
        let mut feed = Feed::new(player.clone(), 48000).unwrap();
        let now = std::cell::Cell::new(0);
        let mut shortcut = Shortcut::new(player.clone(), rate, || open(now.get()));
        let mut heard = vec![];
        for block in 0..blocks {
            now.set(block);
            let tone = |i| (std::f32::consts::TAU * 440.0 * i as f32 / rate as f32).sin() * 0.95;
            let sound: Vec<f32> = (block * rate / 100..(block + 1) * rate / 100)
                .map(tone)
                .collect();
            shortcut.pass(&sound);
            let mut out = [0.0; 480 * 2];
            feed.fill(&mut out, 2);
            assert!(out.chunks(2).all(|f| f[0] == f[1]));
            heard.extend(out.iter().step_by(2));
        }
        heard
    }

    #[test]
    fn your_own_voice_passes_untouched_and_soon() {
        let player = Arc::new(Player::default());
        player.set_volume(0.0);
        for rate in [48000, 44100, 24000, 16000] {
            let heard = passed(&player, rate, 100, |_| true);
            let begins = heard.iter().position(|v| *v != 0.0).unwrap();
            assert!(begins <= 960, "{rate}: {begins}");
            let steps = heard[begins + 480..].windows(2);
            assert!(steps.clone().all(|w| (w[1] - w[0]).abs() < 0.06), "{rate}");
            assert!((loudest(&heard[4800..]) - 0.95).abs() < 0.01, "{rate}");
            assert!(player.take_peak() > 0.9);
        }
        let heard = passed(&player, 48000, 100, |_| true);
        let tone = |i: usize| (std::f32::consts::TAU * 440.0 * i as f32 / 48000.0).sin() * 0.95;
        let begins = heard.iter().position(|v| *v != 0.0).unwrap() - 1;
        let same = |(i, v): (usize, &f32)| *v == tone(i);
        assert!(heard[begins..].iter().enumerate().all(same));
    }

    #[test]
    fn your_own_voice_only_passes_while_paused() {
        let player = Arc::new(Player::default());
        assert!(
            passed(&player, 48000, 50, |_| false)
                .iter()
                .all(|v| *v == 0.0)
        );
        let heard = passed(&player, 48000, 50, |block| (10..20).contains(&block));
        let (before, after) = (loudest(&heard[..4800]), loudest(&heard[480 * 22..]));
        assert_eq!((before, after), (0.0, 0.0));
        assert!(loudest(&heard[480 * 12..480 * 20]) > 0.9);
    }

    #[test]
    fn your_own_voice_never_falls_behind() {
        let player = Arc::new(Player::default());
        let mut feed = Feed::new(player.clone(), 48000).unwrap();
        let mut shortcut = Shortcut::new(player.clone(), 48000, || true);
        for _ in 0..1000 {
            shortcut.pass(&[0.1; 490]);
            feed.fill(&mut [0.0; 480], 1);
            let waiting = player.direct.lock().unwrap().waiting.len();
            assert!(waiting < 48000 / 15, "{waiting}");
        }
    }

    #[test]
    fn a_stall_only_holds_your_voice_up_for_a_moment() {
        let player = Arc::new(Player::default());
        let mut feed = Feed::new(player.clone(), 48000).unwrap();
        let mut shortcut = Shortcut::new(player.clone(), 48000, || true);
        shortcut.pass(&[0.1; 14400]);
        let mut waiting = 0;
        for _ in 0..400 {
            shortcut.pass(&[0.1; 480]);
            feed.fill(&mut [0.0; 480], 1);
            waiting = player.direct.lock().unwrap().waiting.len();
        }
        assert!(waiting < 48000 / 15, "{waiting}");
    }

    #[test]
    fn your_own_voice_and_the_last_words_never_distort() {
        let player = Arc::new(Player::default());
        player.add(&[0.9; RATE]);
        let heard = passed(&player, 48000, 50, |_| true);
        let both = loudest(&heard[960..]);
        assert!(both > 0.95 && both < 1.0, "{both}");
    }

    #[test]
    fn an_empty_socket_does_not_make_you_quieter() {
        let mut mixer = Mixer::new(8);
        let hum = |i: usize| if i % 16 < 8 { 0.0005 } else { -0.0005 };
        let quiet = mixer.mix((0..8 * 480).map(hum));
        assert!((loudest(&quiet) - 0.0005).abs() < 1e-6);
        let only_first = |i: usize| if i.is_multiple_of(8) { 0.5 } else { hum(i) };
        assert_eq!(mixer.mix((0..8 * 480).map(only_first)), [0.5; 480]);
        assert_eq!(mixer.mix((0..8 * 480).map(hum)).len(), 480);
        assert_eq!(mixer.mix((0..8 * 480).map(only_first)), [0.5; 480]);
        let both = Mixer::new(2).mix([0.4, 0.2].into_iter().cycle().take(960));
        assert!(both.iter().all(|v| (v - 0.3).abs() < 1e-6));
    }

    #[test]
    fn loudspeakers_are_told_from_headphones() {
        for name in [
            "MacBook Pro-Lautsprecher coreaudio:BuiltInSpeakerDevice",
            "Speakers (Realtek(R) Audio)",
            "Built-in Audio Analog Stereo",
        ] {
            assert!(sounds_loud(name), "{name}");
        }
        for name in [
            "AirPods Pro",
            "External Headphones coreaudio:BuiltInHeadphoneOutputDevice",
            "Loopback Audio",
        ] {
            assert!(!sounds_loud(name), "{name}");
        }
    }

    #[test]
    fn stereo_48k_becomes_mono_16k_chunks() {
        let (mut slicer, mut mixer) = (Slicer::new(48000), Mixer::new(2));
        let tone =
            |i: usize| (std::f32::consts::TAU * 440.0 * (i / 2) as f32 / 48000.0).sin() * 0.5;
        let mut chunks = vec![];
        for start in 0..100 {
            let sound = mixer.mix((start * 960..(start + 1) * 960).map(tone));
            slicer.add(&sound, |c| chunks.push(c));
        }
        assert_eq!(chunks.len(), 31);
        assert!(chunks.iter().all(|c| c.len() == CHUNK));
        let peak = crate::engine::loudest(&chunks[10]);
        assert!((peak - 0.5).abs() < 0.03, "{peak}");
    }
}
