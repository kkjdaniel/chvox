//! Storyteller, our own voice model. It turns your voice straight into another one, without any text in between.
//!
//! A finished recording could be converted in one go. Live, the end is always missing. So for every bit of new sound,
//! the last 3 seconds are converted all over again, and only a short piece from just before the end is kept. The very
//! end has to wait, as the model needs to hear what follows a sound before it can say it well. The pieces are then
//! joined where their waves meet.
use crate::audio::Player;
use crate::engine::{CHUNK, LOUDNESS, MIC_RATE, RATE, loudest};
use crate::library::{self, BACKEND, Backend, LastError};
use crate::melody::{Melody, PER_CHUNK};
use crate::models::{DETECTOR, STORYTELLER, storyteller_voice};
use crate::session::Step;
use sherpa_onnx::{SileroVadModelConfig, VadModelConfig, VoiceActivityDetector};
use std::collections::VecDeque;
use std::ffi::{CString, c_char, c_float, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const LOADING: Step = Step {
    title: "Loading Storyteller",
    about: "Moving it onto your graphics card.",
    slow: "The first time can take 20 seconds or more. After that it is quick.",
    done: 0.5,
};

/// Samples in one frame of the model.
const HOP: usize = 256;
/// Frames that are converted each time: 3 seconds.
const FRAMES: usize = 288;
const HEARD: usize = FRAMES / PER_CHUNK * CHUNK;
/// Frames that it hears of what follows a sound before that is said. More sounds better, and is later.
const AHEAD: usize = 12;
/// Chunks that are converted together. When the graphics card cannot keep up there are more, which is less work.
const FEWEST: usize = 2;
const MOST: usize = 8;
/// The first frame to make sound of. The vocoder has to see some before those that are kept.
const FIRST: usize = FRAMES - AHEAD - MOST * PER_CHUNK - 40;
/// Samples in which one piece fades into the next, and how far a piece may move so that their waves meet.
const FADE: usize = RATE / 50;
const SEARCH: usize = 256;

/// The loudness that the model knows. Yours is brought to this, and back again afterwards.
const LEVEL: f32 = 0.06;
const LOUDEST: f32 = 0.15;
/// How sure the detector has to be that there is speech. It takes a moment, so some frames before it count too. At 0.4 it
/// now and then noticed the first word too late and its start was lost, and at 0.1 much more typing comes through.
const SURE: f32 = 0.2;
const NOTICED_LATE: usize = 16;
/// Soft beginnings and endings are kept: so many frames before and after what is loud enough.
const BEFORE: usize = 10;
const AFTER: usize = 28;

/// The melody is judged over the last half minute.
const REMEMBERED: usize = 3000;

const TOO_SLOW: Duration = Duration::from_millis(200);
/// A Mac may put the model away once it has rested for 3 minutes, so it gets something to do before that. Otherwise the
/// next word would have to wait for it.
const REST: Duration = Duration::from_secs(120);

type Play = Box<dyn FnMut(&[f32]) + Send>;

enum Job {
    /// How loud sound has to be to count as you talking, and a chunk of it.
    Hear(f32, Vec<f32>),
    SpeakAs(usize),
    Reset,
}

/// Storyteller, loaded and at work on its own thread. Dropping it stops it.
pub struct Converter {
    jobs: Sender<Job>,
    voice: AtomicUsize,
    play: Arc<Mutex<Option<Play>>>,
    trouble: Arc<Mutex<Option<String>>>,
}

impl Converter {
    /// `voice` is its place in `voices::STORYTELLERS`.
    pub fn start(
        models: &Path,
        voice: usize,
        tell: impl Fn(Step) + Send + 'static,
    ) -> Result<Self, String> {
        let models = models.to_path_buf();
        let (jobs, work) = channel();
        let (ready, started) = channel();
        let converter = Self {
            jobs,
            voice: voice.into(),
            play: Arc::default(),
            trouble: Arc::default(),
        };
        let (play, trouble) = (converter.play.clone(), converter.trouble.clone());
        std::thread::spawn(move || {
            let loaded = Live::load(&models, voice, tell);
            let mut live = match loaded.and_then(|live| live.keeps_up().map(|()| live)) {
                Ok(live) => live,
                Err(problem) => return drop(ready.send(Err(problem))),
            };
            let _ = ready.send(Ok(()));
            if let Err(problem) = run(&mut live, &work, &play) {
                *trouble.lock().unwrap() = Some(problem);
            }
        });
        let ended = |_| Err("Storyteller stopped while loading.".into());
        started.recv().unwrap_or_else(ended).map(|()| converter)
    }

    pub fn play_to(&self, play: impl FnMut(&[f32]) + Send + 'static) {
        *self.play.lock().unwrap() = Some(Box::new(play));
    }

    /// `least`: how loud sound has to be to count as you talking. `chunk` is `CHUNK` samples from the microphone.
    pub fn feed(&self, least: f32, chunk: Vec<f32>) -> Result<(), String> {
        self.send(Job::Hear(least, chunk))
    }

    /// Speaks with another voice from now on.
    pub fn speak_as(&self, voice: usize) -> Result<(), String> {
        match self.voice.swap(voice, Relaxed) == voice {
            true => Ok(()),
            false => self.send(Job::SpeakAs(voice)),
        }
    }

    /// Forgets what it heard.
    pub fn reset(&self) -> Result<(), String> {
        self.send(Job::Reset)
    }

    fn send(&self, job: Job) -> Result<(), String> {
        self.jobs.send(job).map_err(|_| {
            let trouble = self.trouble.lock().unwrap().clone();
            format!("Storyteller stopped: {}", trouble.unwrap_or_default())
        })
    }
}

fn run(live: &mut Live, work: &Receiver<Job>, play: &Mutex<Option<Play>>) -> Result<(), String> {
    let mut new = 0;
    while let Ok(job) = work.recv() {
        for job in std::iter::once(job).chain(work.try_iter()) {
            match job {
                Job::Hear(least, chunk) => {
                    live.hear(least, &chunk);
                    new += 1;
                }
                Job::SpeakAs(voice) => live.speak_as(voice)?,
                Job::Reset => {
                    live.reset();
                    new = 0;
                }
            }
        }
        if new >= FEWEST {
            // What did not fit is left out: it is far behind, for example after the computer slept.
            let piece = live.next(new.min(MOST))?;
            new = 0;
            if let Some(play) = play.lock().unwrap().as_mut() {
                play(&piece);
            }
        }
    }
    Ok(())
}

pub struct Live {
    models: PathBuf,
    model: Model,
    detector: VoiceActivityDetector,
    melody: Melody,
    /// The last 3 seconds.
    heard: Vec<f32>,
    /// Which frames have speech in them, and are loud enough.
    speech: Vec<bool>,
    least: f32,
    /// How loud you speak, and at which pitches lately, in octaves.
    power: Option<f32>,
    pitches: VecDeque<f32>,
    /// The end of the last piece, which fades into the next.
    tail: Option<Vec<f32>>,
    gain: f32,
    worked: Instant,
}

impl Live {
    pub fn load(models: &Path, voice: usize, tell: impl Fn(Step)) -> Result<Self, String> {
        tell(LOADING);
        let config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(models.join(DETECTOR).to_string_lossy().into_owned()),
                threshold: SURE,
                min_silence_duration: 0.01,
                min_speech_duration: 0.01,
                window_size: CHUNK as i32,
                max_speech_duration: 12.0,
            },
            sample_rate: MIC_RATE as i32,
            num_threads: 1,
            ..Default::default()
        };
        let detector = VoiceActivityDetector::create(&config, 30.0)
            .ok_or("The speech detector could not be loaded.")?;
        let mut live = Self {
            models: models.into(),
            model: Model::load(&models.join(STORYTELLER), tell)?,
            detector,
            melody: Melody::new(FRAMES),
            heard: vec![0.0; HEARD],
            speech: vec![false; FRAMES],
            least: 0.0,
            power: None,
            pitches: VecDeque::new(),
            tail: None,
            gain: 1.0,
            worked: Instant::now(),
        };
        live.speak_as(voice)?;
        // The first time is slow, as the graphics card has to be prepared.
        live.practise()?;
        Ok(live)
    }

    /// What it knows of how you speak stays, as you are still the same person.
    pub fn speak_as(&mut self, voice: usize) -> Result<(), String> {
        self.model
            .speak_as(&self.models.join(storyteller_voice(voice)))
    }

    fn keeps_up(&self) -> Result<(), String> {
        let mut took = [Duration::ZERO; 5];
        for took in &mut took {
            *took = self.practise()?;
        }
        took.sort_unstable();
        match took[2] < TOO_SLOW {
            true => Ok(()),
            false => Err("This graphics card is too slow for Storyteller. \
                          Choose Standard as the voice model in Settings."
                .into()),
        }
    }

    fn practise(&self) -> Result<Duration, String> {
        let begun = Instant::now();
        let made = self.model.convert(&[0.01; HEARD], &[0.0; FRAMES]);
        made.map(|_| begun.elapsed())
    }

    pub fn reset(&mut self) {
        self.heard.fill(0.0);
        self.speech.fill(false);
        self.melody.reset();
        self.detector.reset();
        self.tail = None;
    }

    /// Takes in a chunk from the microphone.
    pub fn hear(&mut self, least: f32, chunk: &[f32]) {
        self.least = least;
        self.heard.rotate_left(CHUNK);
        self.heard[HEARD - CHUNK..].copy_from_slice(chunk);
        self.melody.hear(&self.heard, 1);
        self.speech.rotate_left(PER_CHUNK);
        self.speech[FRAMES - PER_CHUNK..].fill(false);
        self.detector.accept_waveform(chunk);
        while !self.detector.is_empty() {
            self.detector.pop();
        }
        if self.detector.detected() {
            self.speech[FRAMES - PER_CHUNK - NOTICED_LATE..].fill(true);
        }
    }

    /// The next piece of the new voice, as long as so many chunks. It is `AHEAD` frames behind what was heard.
    pub fn next(&mut self, chunks: usize) -> Result<Vec<f32>, String> {
        let new = chunks * PER_CHUNK;
        let size = new * HOP;
        let open = self.open();
        // It begins as soon as there is a sound, a little before that has to be said, so that a slow start is not heard.
        if !open[FRAMES - new - AHEAD - 4..].contains(&true) {
            self.tail = None;
            if self.worked.elapsed() > REST {
                self.practise()?;
                self.worked = Instant::now();
            }
            return Ok(vec![0.0; size]);
        }
        let pitch = self.tune(new);
        let level = self.level();
        let sound: Vec<f32> = self.heard.iter().map(|v| v * level).collect();
        let mut made = self.model.convert(&sound, &pitch)?;
        self.worked = Instant::now();
        hush(&mut made, &open);
        let start = (FRAMES - AHEAD - new - FIRST) * HOP - FADE;
        let mut piece = self.join(&made[start - SEARCH..start + FADE + size]);
        self.tail = Some(piece.split_off(size));
        // As loud as you are, without a jump from the last piece.
        let wanted = self.loudness().clamp(*LOUDNESS.start(), LOUDEST) / LEVEL;
        for (i, v) in piece.iter_mut().enumerate() {
            let gain = self.gain + (wanted - self.gain) * i as f32 / size as f32;
            *v = (*v * gain).clamp(-1.0, 1.0);
        }
        self.gain = wanted;
        Ok(piece)
    }

    /// The frames in which you are heard.
    fn open(&self) -> Vec<bool> {
        let least = (0.02 * self.loudness()).max(self.least).max(2e-5);
        let edge = |frame: usize| frame * CHUNK / PER_CHUNK;
        let loud = |i: usize| {
            let frame = &self.heard[edge(i)..edge(i + 1)];
            let power = frame.iter().map(|v| v * v).sum::<f32>() / frame.len() as f32;
            power.sqrt() > least
        };
        let loud: Vec<bool> = (0..FRAMES).map(|i| self.speech[i] && loud(i)).collect();
        let near = |i: usize| i.saturating_sub(AFTER)..(i + BEFORE + 1).min(FRAMES);
        (0..FRAMES).map(|i| loud[near(i)].contains(&true)).collect()
    }

    fn loudness(&self) -> f32 {
        self.power.unwrap_or(0.0).sqrt()
    }

    /// What brings your voice to the loudness that the model knows, judged by the parts with speech in them.
    fn level(&mut self) -> f32 {
        const PART: usize = 192;
        let power = |part: &[f32]| part.iter().map(|v| v * v).sum::<f32>() / PART as f32;
        let powers: Vec<f32> = self.heard.chunks(PART).map(power).collect();
        let most = loudest(&powers);
        if most > 1e-7 {
            let spoken = powers.iter().filter(|p| **p > most / 100.0);
            let spoken = spoken.clone().sum::<f32>() / spoken.count() as f32;
            let slowly = |power: f32| spoken.max(0.97 * power + 0.03 * spoken);
            self.power = Some(self.power.map_or(spoken, slowly));
        }
        (LEVEL / self.power.unwrap_or(1.0).sqrt()).min(50.0)
    }

    /// Your melody at the pitch of the new voice. What is usual for you is judged over the last half minute.
    fn tune(&mut self, new: usize) -> Vec<f32> {
        let mean = self.heard.iter().sum::<f32>() / HEARD as f32;
        let peak = self
            .heard
            .iter()
            .fold(0.0, |p: f32, v| p.max((v - mean).abs()));
        let mut pitch = self.melody.pitch(peak);
        let voiced = |pitch: &[f32]| -> Vec<f32> {
            let voiced = pitch.iter().filter(|p| **p > 0.0);
            voiced.map(|p| p.log2()).collect()
        };
        let now = voiced(&pitch);
        self.pitches
            .extend(voiced(&pitch[FRAMES - AHEAD - new..FRAMES - AHEAD]));
        let old = self.pitches.len().saturating_sub(REMEMBERED);
        self.pitches.drain(..old);
        let mut known = match self.pitches.len() > 30 {
            true => self.pitches.iter().copied().collect(),
            false => now.clone(),
        };
        if now.len() < 3 || known.len() < 3 {
            return pitch;
        }
        // Someone who speaks evenly gets a little livelier, and the other way round.
        let livelier = match self.pitches.len() > 200 {
            true => (self.model.spread / spread(&known).max(1e-3)).clamp(0.7, 1.3),
            false => 1.0,
        };
        let usual = median(&mut known);
        for pitch in pitch.iter_mut().filter(|p| **p > 0.0) {
            let moved = ((pitch.log2() - usual) * livelier).clamp(-0.8, 0.8);
            *pitch = (moved + self.model.usual).exp2();
        }
        pitch
    }

    /// Cuts the start off this sound where it goes on best from the last piece, and fades from that into it.
    fn join(&self, sound: &[f32]) -> Vec<f32> {
        let size = sound.len() - SEARCH;
        let rise = |i: usize| {
            (i as f32 / (FADE - 1) as f32 * std::f32::consts::FRAC_PI_2)
                .sin()
                .powi(2)
        };
        let Some(tail) = &self.tail else {
            let mut piece = sound[SEARCH..].to_vec();
            (0..FADE).for_each(|i| piece[i] *= rise(i));
            return piece;
        };
        let alike = |from: usize| {
            let there = &sound[from..from + FADE];
            let product: f32 = there.iter().zip(tail).map(|(a, b)| a * b).sum();
            product / (there.iter().map(|v| v * v).sum::<f32>() + 1e-6).sqrt()
        };
        let best = (0..=SEARCH).max_by(|a, b| alike(*a).total_cmp(&alike(*b)));
        let mut piece = sound[best.unwrap_or(0)..][..size].to_vec();
        for (i, (new, old)) in piece.iter_mut().zip(tail).enumerate() {
            *new = *new * rise(i) + old * (1.0 - rise(i));
        }
        piece
    }
}

/// Silent where you are, however sure the model is that someone should be speaking.
fn hush(made: &mut [f32], open: &[bool]) {
    let share = |frame: usize| {
        let near = &open[frame.saturating_sub(2)..(frame + 3).min(FRAMES)];
        near.iter().filter(|open| **open).count() as f32 / 5.0
    };
    let shares: Vec<f32> = (FIRST..FRAMES).map(share).collect();
    for (i, v) in made.iter_mut().enumerate() {
        let (frame, part) = (i / HOP, (i % HOP) as f32 / HOP as f32);
        *v *= shares[frame] * (1.0 - part) + shares[frame + 1] * part;
    }
}

fn median(values: &mut [f32]) -> f32 {
    let middle = values.len() / 2;
    *values.select_nth_unstable_by(middle, f32::total_cmp).1
}

fn spread(values: &[f32]) -> f32 {
    let count = values.len() as f32;
    let mean = values.iter().sum::<f32>() / count;
    let far = values.iter().map(|v| (v - mean).powi(2)).sum::<f32>();
    (far / count).sqrt()
}

/// Hands the pieces to a player. They never come quite evenly, so a little sound always has to be waiting to be played.
/// Where it is quiet, that is put right without anyone hearing it: silence is added if there is too little, and left out
/// if there is too much, which would only make the voice later than it has to be.
pub struct Cushion {
    seconds: f64,
    /// Whether the last piece ended in the middle of speech.
    speaking: bool,
}

impl Default for Cushion {
    fn default() -> Self {
        Self {
            seconds: Self::LEAST,
            speaking: false,
        }
    }
}

impl Cushion {
    const LEAST: f64 = 0.05;
    const MOST: f64 = 0.2;
    /// A slow graphics card needs a larger one. It grows when it was too small, and shrinks again within minutes.
    const GROWS: f64 = 0.04;
    const SHRINKS: f64 = 0.00005;
    /// Half as loud as the faintest sounds of speech.
    const QUIET: f32 = 0.002;

    pub fn add(&mut self, player: &Player, sound: &[f32]) {
        const EDGE: usize = RATE / 1000;
        let quiet = |sound: &[f32]| loudest(sound) < Self::QUIET;
        let waiting = player.seconds();
        self.seconds = match self.speaking && waiting == 0.0 {
            true => (self.seconds + Self::GROWS).min(Self::MOST),
            false => (self.seconds - Self::SHRINKS).max(Self::LEAST),
        };
        self.speaking = !quiet(&sound[sound.len().saturating_sub(EDGE)..]);
        if waiting > self.seconds && quiet(sound) {
            return;
        }
        let starts_quiet = quiet(&sound[..EDGE.min(sound.len())]);
        if waiting < self.seconds && (starts_quiet || waiting == 0.0) {
            player.add(&vec![
                0.0;
                ((self.seconds - waiting) * RATE as f64) as usize
            ]);
        }
        player.add(sound);
    }
}

type ChooseVoice =
    unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_float, *mut c_float) -> c_int;
type Convert = unsafe extern "C" fn(
    *mut c_void,
    *const c_float,
    usize,
    *const c_float,
    usize,
    usize,
    *mut c_float,
) -> c_int;

/// The model on the graphics card. `voice/engine/storyteller.h` says what goes in and comes out.
struct Model {
    model: *mut c_void,
    /// The pitch of its voice, and how much that varies, in octaves.
    usual: f32,
    spread: f32,
    voice: ChooseVoice,
    convert: Convert,
    free: unsafe extern "C" fn(*mut c_void),
    last_error: LastError,
}

impl Model {
    fn load(file: &Path, tell: impl Fn(Step)) -> Result<Self, String> {
        let library = library::load(&tell)?;
        tell(LOADING);
        macro_rules! call {
            ($name:literal) => {
                library::call!(library, $name)
            };
        }
        let load: unsafe extern "C" fn(*const c_char, *const Backend, *mut *mut c_void) -> c_int =
            call!("audiocpp_storyteller_load");
        let mut model = Self {
            model: null_mut(),
            usual: 0.0,
            spread: 0.0,
            voice: call!("audiocpp_storyteller_voice"),
            convert: call!("audiocpp_storyteller_convert"),
            free: call!("audiocpp_storyteller_free"),
            last_error: call!("audiocpp_last_error"),
        };
        let file = path(file)?;
        // SAFETY: the texts live until the call ends.
        unsafe {
            let status = load(file.as_ptr(), &BACKEND, &mut model.model);
            library::check(model.last_error, status)?;
        }
        Ok(model)
    }

    /// Speaks with the voice in this file.
    fn speak_as(&mut self, file: &Path) -> Result<(), String> {
        let file = path(file)?;
        // SAFETY: the text lives until the call ends, and the numbers have room for one each.
        let status =
            unsafe { (self.voice)(self.model, file.as_ptr(), &mut self.usual, &mut self.spread) };
        library::check(self.last_error, status)
    }

    /// The sound of the frames from `FIRST` on, in the new voice.
    fn convert(&self, sound: &[f32], pitch: &[f32]) -> Result<Vec<f32>, String> {
        let mut made = vec![0.0; (pitch.len() - FIRST - 1) * HOP];
        // SAFETY: the lengths are those of the slices, and `made` is as long as the engine asks for.
        let status = unsafe {
            (self.convert)(
                self.model,
                sound.as_ptr(),
                sound.len(),
                pitch.as_ptr(),
                pitch.len(),
                FIRST,
                made.as_mut_ptr(),
            )
        };
        library::check(self.last_error, status).map(|()| made)
    }
}

fn path(file: &Path) -> Result<CString, String> {
    CString::new(file.to_string_lossy().as_ref()).map_err(|e| e.to_string())
}

impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: nothing uses it any more. The engine takes null for nothing.
        unsafe { (self.free)(self.model) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_catches_up_in_silence_but_never_leaves_out_speech() {
        let (player, mut cushion) = (Player::default(), Cushion::default());
        let (speech, silence) = ([0.1; RATE * 64 / 1000], [0.0; RATE * 64 / 1000]);
        let waits = |seconds: f64| {
            let waiting = player.seconds();
            assert!((waiting - seconds).abs() < 0.001, "{waiting} {seconds}");
        };
        let play = |ms: usize| player.fill(&mut vec![0.0; RATE * ms / 1000], 1);
        cushion.add(&player, &speech);
        waits(0.114);
        cushion.add(&player, &speech);
        waits(0.178);
        cushion.add(&player, &silence);
        waits(0.178);
        play(173);
        cushion.add(&player, &speech);
        waits(0.069); // nothing goes in between two loud pieces
        play(64);
        cushion.add(&player, &silence);
        waits(0.114);
        play(109);
        let mut begins = speech;
        begins[..RATE / 1000].fill(0.0);
        cushion.add(&player, &begins);
        waits(0.114);
        // It ran dry in the middle of speech, so more is kept waiting from then on.
        play(200);
        cushion.add(&player, &speech);
        waits(0.154);
    }

    #[test]
    fn only_what_you_say_is_heard() {
        let mut open = vec![false; FRAMES];
        open[FIRST + 20..FIRST + 40].fill(true);
        let mut made = vec![1.0; (FRAMES - FIRST - 1) * HOP];
        hush(&mut made, &open);
        assert!(made[..17 * HOP].iter().all(|v| *v == 0.0));
        assert!(made[22 * HOP..37 * HOP].iter().all(|v| *v == 1.0));
        assert!(made[43 * HOP..].iter().all(|v| *v == 0.0));
        let steps = made.windows(2).map(|two| (two[1] - two[0]).abs());
        assert!(steps.fold(0.0, f32::max) < 0.001, "it fades");
    }

    #[test]
    fn the_middle_and_the_spread() {
        assert_eq!(median(&mut [3.0, 9.0, 1.0]), 3.0);
        assert!((spread(&[1.0, 3.0]) - 1.0).abs() < 1e-6);
    }
}
