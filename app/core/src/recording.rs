//! Saves what others hear, and your original voice if wanted, without ever holding up the sound itself: that is
//! only copied, and all the rest happens on a thread of its own.
use crate::engine::loudest;
use crate::session::LAST_WORDS;
use crate::wav::{self, header};
use sherpa_onnx::LinearResampler;
use std::fs::{self, File};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Samples per second of every recording.
pub const RATE: usize = 48_000;
const WAKE: Duration = Duration::from_millis(100);
/// How far a recording may be off the clock before that is put right.
const SLACK: Duration = Duration::from_millis(250);
const QUIET: f32 = 0.01;
/// Only a computer that was asleep hears nothing from any device for so long. A session ends sooner.
const ASLEEP: Duration = Duration::from_secs(10);
/// A WAV file has no room for much more.
const LONGEST: Duration = Duration::from_secs(12 * 60 * 60);

fn samples(time: Duration) -> usize {
    (time.as_secs_f64() * RATE as f64) as usize
}

struct Block {
    track: usize,
    at: Instant,
    rate: usize,
    sound: Vec<f32>,
}

/// A place that sound passes, where it can be copied from.
#[derive(Default)]
pub struct Tap {
    open: AtomicBool,
    to: Mutex<Option<(usize, Sender<Block>)>>,
}

impl Tap {
    /// Called as the sound is played or heard, so it never waits for anything.
    pub fn pass(&self, rate: usize, sound: impl Iterator<Item = f32>) {
        if !self.open.load(Relaxed) {
            return;
        }
        if let Ok(to) = self.to.try_lock()
            && let Some((track, to)) = &*to
        {
            let _ = to.send(Block {
                track: *track,
                at: Instant::now(),
                rate,
                sound: sound.collect(),
            });
        }
    }

    fn open(&self, track: usize, to: Sender<Block>) {
        *self.to.lock().unwrap() = Some((track, to));
        self.open.store(true, Relaxed);
    }

    fn close(&self) {
        self.open.store(false, Relaxed);
        *self.to.lock().unwrap() = None;
    }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    at_once: AtomicBool,
    /// Samples saved so far.
    length: AtomicUsize,
}

/// A recording under way. Dropping it saves it at once.
pub struct Recording {
    shared: Arc<Shared>,
    writer: Option<JoinHandle<Result<PathBuf, String>>>,
}

impl Recording {
    /// `busy` tells whether something that was said is still to be heard.
    pub fn start(
        folder: PathBuf,
        voice: Arc<Tap>,
        original: Option<Arc<Tap>>,
        busy: impl Fn() -> bool + Send + 'static,
    ) -> Self {
        let mut sources = vec![Source {
            tap: voice,
            suffix: "",
        }];
        sources.extend(original.map(|tap| Source {
            tap,
            suffix: ", original voice",
        }));
        let (to, blocks) = channel();
        let clock = Clock::start();
        for (track, source) in sources.iter().enumerate() {
            source.tap.open(track, to.clone());
        }
        let shared = Arc::new(Shared::default());
        let known = shared.clone();
        let work = move || {
            let saved = create(&folder, &sources)
                .map_err(|e| format!("Nothing can be recorded to {}: {e}", folder.display()))
                .and_then(|(tracks, path)| {
                    record(&sources, &blocks, tracks, clock, &known, busy)
                        .map(|()| path)
                        .map_err(|e| format!("The recording stopped: {e}"))
                });
            sources.iter().for_each(|source| source.tap.close());
            saved
        };
        Self {
            shared,
            writer: Some(std::thread::spawn(work)),
        }
    }

    pub fn length(&self) -> Duration {
        Duration::from_secs_f64(self.shared.length.load(Relaxed) as f64 / RATE as f64)
    }

    /// Ends it once your last words have been heard too.
    pub fn stop(&self) {
        self.shared.stop.store(true, Relaxed);
        self.wake();
    }

    /// Whether it is about to end, and only waits for the last words.
    pub fn stopping(&self) -> bool {
        self.shared.stop.load(Relaxed)
    }

    /// Once it has ended, where the new voice was saved or what went wrong.
    pub fn result(&mut self) -> Option<Result<PathBuf, String>> {
        let writer = self.writer.take_if(|writer| writer.is_finished())?;
        Some(outcome(writer))
    }

    /// Ends it at once, without waiting for the last words.
    pub fn finish(mut self) -> Option<Result<PathBuf, String>> {
        self.hurry()
    }

    fn hurry(&mut self) -> Option<Result<PathBuf, String>> {
        self.shared.at_once.store(true, Relaxed);
        self.wake();
        self.writer.take().map(outcome)
    }

    fn wake(&self) {
        if let Some(writer) = &self.writer {
            writer.thread().unpark();
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.hurry();
    }
}

fn outcome(writer: JoinHandle<Result<PathBuf, String>>) -> Result<PathBuf, String> {
    let broken = |_| Err("The recording stopped: something went wrong.".into());
    writer.join().unwrap_or_else(broken)
}

struct Source {
    tap: Arc<Tap>,
    suffix: &'static str,
}

/// Tells how far into the recording something was heard.
struct Clock {
    began: Instant,
    newest: Instant,
}

impl Clock {
    fn start() -> Self {
        let now = Instant::now();
        Self {
            began: now,
            newest: now,
        }
    }

    /// Leaves out the time that the computer was asleep, which some systems count and others do not.
    fn place(&mut self, at: Instant) -> Duration {
        let away = at.saturating_duration_since(self.newest);
        if away > ASLEEP {
            self.began += away;
        }
        self.newest = self.newest.max(at);
        at.saturating_duration_since(self.began)
    }
}

fn create(folder: &Path, sources: &[Source]) -> io::Result<(Vec<Track>, PathBuf)> {
    fs::create_dir_all(folder)?;
    let time = jiff::Zoned::now().strftime("%Y-%m-%d %H.%M.%S");
    let path = |again: usize, suffix: &str| {
        let again = match again {
            1 => String::new(),
            _ => format!(" ({again})"),
        };
        folder.join(format!("Chvox {time}{again}{suffix}.wav"))
    };
    let free = |again: &usize| sources.iter().all(|s| !path(*again, s.suffix).exists());
    let again = (1..).find(free).unwrap_or(1);
    let tracks = sources
        .iter()
        .map(|source| Track::create(&path(again, source.suffix)))
        .collect::<io::Result<_>>()?;
    Ok((tracks, path(again, sources[0].suffix)))
}

/// Writes until told to stop. The first source is the new voice, which goes on until the last words.
fn record(
    sources: &[Source],
    blocks: &Receiver<Block>,
    mut tracks: Vec<Track>,
    mut clock: Clock,
    shared: &Shared,
    busy: impl Fn() -> bool,
) -> io::Result<()> {
    let (mut stopped, mut idle) = (None, 0);
    for round in 1.. {
        std::thread::park_timeout(WAKE);
        if longest(&tracks) > samples(LONGEST) {
            shared.stop.store(true, Relaxed);
        }
        let at_once = shared.at_once.load(Relaxed);
        if stopped.is_none() && (at_once || shared.stop.load(Relaxed)) {
            stopped = Some(Instant::now());
            sources[1..].iter().for_each(|source| source.tap.close());
        }
        idle = if busy() { 0 } else { idle + 1 };
        // Twice, as the very last of the sound may still be passing the tap.
        let over = stopped.is_some_and(|t| at_once || idle > 1 || t.elapsed() > LAST_WORDS);
        if over {
            sources[0].tap.close();
        }
        for block in blocks.try_iter() {
            let place = clock.place(block.at);
            tracks[block.track].add(block, place)?;
        }
        shared.length.store(longest(&tracks), Relaxed);
        for track in &mut tracks {
            track.write()?;
            // So that it can be played even if Chvox or the computer breaks off.
            if round % 10 == 0 || over {
                track.write_header()?;
            }
        }
        if over {
            break;
        }
    }
    let length = longest(&tracks);
    for track in &mut tracks {
        track.lengthen(length)?;
        track.write_header()?;
    }
    Ok(())
}

fn longest(tracks: &[Track]) -> usize {
    tracks.iter().map(|track| track.length).max().unwrap_or(0)
}

struct Track {
    file: File,
    length: usize,
    /// When the last block came.
    heard: Duration,
    waiting: Vec<u8>,
    resampler: Option<(usize, LinearResampler)>,
}

impl Track {
    fn create(path: &Path) -> io::Result<Self> {
        let mut file = File::create_new(path)?;
        file.write_all(&header(0, RATE))?;
        Ok(Self {
            file,
            length: 0,
            heard: Duration::ZERO,
            waiting: vec![],
            resampler: None,
        })
    }

    /// Adds a block that was heard this far into the recording. No two clocks run quite the same, so now and
    /// then a silence is made longer or shorter to keep up.
    fn add(&mut self, block: Block, place: Duration) -> io::Result<()> {
        let was_away = place.saturating_sub(self.heard) > SLACK;
        self.heard = place;
        let sound = self.at_our_rate(block);
        let (due, end, slack) = (samples(place), self.length + sound.len(), samples(SLACK));
        let quiet = loudest(&sound) < QUIET;
        if self.length == 0 || due > end + slack && (was_away || quiet) {
            self.write()?;
            self.lengthen(due.saturating_sub(sound.len()))?;
        } else if end > due + slack && quiet {
            return Ok(());
        }
        self.waiting.extend(wav::samples(&sound));
        self.length += sound.len();
        Ok(())
    }

    fn at_our_rate(&mut self, block: Block) -> Vec<f32> {
        if block.rate == RATE {
            self.resampler = None;
            return block.sound;
        }
        if self.resampler.as_ref().map(|(rate, _)| *rate) != Some(block.rate) {
            let resampler = LinearResampler::create(block.rate as i32, RATE as i32);
            self.resampler = resampler.map(|resampler| (block.rate, resampler));
        }
        let resampler = self.resampler.as_ref();
        resampler.map_or(vec![], |(_, r)| r.resample(&block.sound, false))
    }

    fn write(&mut self) -> io::Result<()> {
        self.file.write_all(&self.waiting)?;
        self.waiting.clear();
        Ok(())
    }

    fn write_header(&mut self) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&header(self.length, RATE))?;
        self.file.seek(SeekFrom::End(0)).map(drop)
    }

    fn lengthen(&mut self, length: usize) -> io::Result<()> {
        while self.length < length {
            let more = (length - self.length).min(RATE);
            self.file.write_all(&vec![0; more * 2])?;
            self.length += more;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wav::HEADER;
    use std::ops::Range;
    use std::thread::sleep;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("chvox-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    fn read(path: &Path) -> Vec<f32> {
        let wav = fs::read(path).unwrap();
        let samples = (wav.len() - HEADER) / 2;
        assert_eq!(wav[..HEADER], header(samples, RATE), "{}", path.display());
        let samples = wav[HEADER..].as_chunks::<2>().0.iter();
        samples
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32767.0)
            .collect()
    }

    fn files(folder: &Path) -> Vec<PathBuf> {
        let mut files: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|file| file.unwrap().path())
            .collect();
        files.sort();
        files
    }

    fn end(mut recording: Recording) -> Result<PathBuf, String> {
        loop {
            if let Some(result) = recording.result() {
                return result;
            }
            sleep(Duration::from_millis(5));
        }
    }

    fn tone(rate: usize, from: usize, count: usize) -> Vec<f32> {
        let at = |i: usize| (std::f32::consts::TAU * 440.0 * i as f32 / rate as f32).sin() * 0.5;
        (from..from + count).map(at).collect()
    }

    /// Whether this is an even 440 Hz tone, as loud as `tone` makes it.
    fn is_tone(sound: &[f32]) -> bool {
        let rises = sound.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0);
        let pitch = rises.count() as f32 * RATE as f32 / sound.len() as f32;
        (pitch - 440.0).abs() < 10.0 && (loudest(sound) - 0.5).abs() < 0.02
    }

    /// A track that got these blocks: when each came in milliseconds, its rate, and its sound.
    fn track(name: &str, blocks: Vec<(u64, usize, Vec<f32>)>) -> Vec<f32> {
        let folder = folder(name);
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("track.wav");
        let mut track = Track::create(&path).unwrap();
        for (place, rate, sound) in blocks {
            let block = Block {
                track: 0,
                at: Instant::now(),
                rate,
                sound,
            };
            track.add(block, Duration::from_millis(place)).unwrap();
        }
        track.write().unwrap();
        track.write_header().unwrap();
        let sound = read(&path);
        fs::remove_dir_all(&folder).unwrap();
        sound
    }

    fn steady(rate: usize, from: u64, to: u64) -> Vec<(u64, usize, Vec<f32>)> {
        let part = rate / 100;
        (from / 10..to / 10)
            .map(|i| ((i + 1) * 10, rate, tone(rate, i as usize * part, part)))
            .collect()
    }

    #[test]
    fn nothing_is_copied_unless_recording() {
        let tap = Tap::default();
        tap.pass(RATE, std::iter::from_fn(|| panic!("it was looked at")));
        let (to, blocks) = channel();
        tap.open(0, to);
        tap.pass(RATE, [0.1, 0.2].into_iter());
        assert_eq!(blocks.recv().unwrap().sound, [0.1, 0.2]);
        tap.close();
        tap.pass(RATE, [0.3].into_iter());
        assert!(blocks.recv().is_err());
    }

    #[test]
    fn a_tone_sounds_the_same_from_any_device() {
        for rate in [16_000, 24_000, 44_100, 48_000] {
            let sound = track("rates", steady(rate, 0, 2000));
            assert!(sound.len().abs_diff(RATE * 2) < RATE / 50, "{rate}");
            assert!(is_tone(&sound[RATE / 10..RATE * 19 / 10]), "{rate}");
        }
    }

    #[test]
    fn a_device_that_was_away_leaves_a_silence() {
        let mut blocks = steady(48_000, 0, 1000);
        blocks.extend(steady(24_000, 3000, 4000));
        let sound = track("gap", blocks);
        assert!(
            sound.len().abs_diff(RATE * 4) < RATE / 50,
            "{}",
            sound.len()
        );
        assert!(is_tone(&sound[..RATE]));
        assert_eq!(loudest(&sound[RATE * 11 / 10..RATE * 29 / 10]), 0.0);
        assert!(is_tone(&sound[RATE * 31 / 10..RATE * 39 / 10]));
    }

    /// The same blocks from a device whose clock runs faster or slower than ours.
    fn drifting(speed: f64, volume: f32) -> Vec<f32> {
        let blocks = steady(48_000, 0, 2000).into_iter();
        let shifted = blocks.map(|(at, rate, sound)| {
            let sound = sound.iter().map(|v| v * volume).collect();
            ((at as f64 / speed) as u64, rate, sound)
        });
        track(&format!("drift-{speed}-{volume}"), shifted.collect())
    }

    #[test]
    fn another_clock_never_breaks_into_a_word() {
        for speed in [0.5, 2.0] {
            let talk = drifting(speed, 1.0);
            assert!(talk.len().abs_diff(RATE * 2) < RATE / 50, "{speed}");
            assert!(is_tone(&talk), "{speed}");
            let quiet = drifting(speed, 0.0).len();
            let wanted = (RATE as f64 * 2.0 / speed) as usize;
            assert!(
                quiet.abs_diff(wanted) <= samples(SLACK) + RATE / 50,
                "{speed}"
            );
        }
    }

    #[test]
    fn a_night_asleep_is_left_out() {
        let mut clock = Clock::start();
        let after = |seconds: u64| Duration::from_secs(seconds);
        let began = clock.began;
        assert_eq!(clock.place(began + after(3)), after(3));
        assert_eq!(clock.place(began + after(9)), after(9), "headset away");
        let night = after(8 * 60 * 60);
        assert_eq!(clock.place(began + after(9) + night), after(9));
        assert_eq!(clock.place(began + after(10) + night), after(10));
    }

    /// Plays these hundredths of a second to both taps, as the devices would. Each comes with the time that it is
    /// due, so that it makes no difference how busy the computer is.
    fn play(taps: [&Tap; 2], start: Instant, parts: Range<usize>) {
        for i in parts {
            let at = start + Duration::from_millis(i as u64 * 10);
            sleep(at.saturating_duration_since(Instant::now()));
            for (tap, rate) in taps.into_iter().zip([48_000, 16_000]) {
                if let Some((track, to)) = &*tap.to.lock().unwrap() {
                    let block = Block {
                        track: *track,
                        at,
                        rate,
                        sound: tone(rate, i * rate / 100, rate / 100),
                    };
                    let _ = to.send(block);
                }
            }
        }
    }

    /// Waits for as long as a busy computer could need.
    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
            sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn both_voices_are_saved_side_by_side() {
        let (folder, taps) = (folder("both"), [Arc::new(Tap::default()), Arc::default()]);
        let busy = Arc::new(AtomicBool::new(true));
        let still = busy.clone();
        let [voice, original] = taps.clone();
        let before = Instant::now();
        let start = Recording::start(folder.join("new"), voice, Some(original), move || {
            still.load(Relaxed)
        });
        let began = Instant::now();
        play([&taps[0], &taps[1]], began, 0..50);
        let length = || start.length().as_secs_f64();
        wait_until("its length is told", || length() > 0.45);
        let longest = (began - before).as_secs_f64() + 0.52;
        assert!(!start.stopping() && length() < longest, "{}", length());
        start.stop();
        assert!(start.stopping());
        wait_until("your voice ends", || !taps[1].open.load(Relaxed));
        play([&taps[0], &taps[1]], began, 50..100);
        busy.store(false, Relaxed);
        let path = end(start).unwrap();

        let files = files(&folder.join("new"));
        assert_eq!(files.len(), 2);
        assert!(files.contains(&path), "{files:?}");
        let original = files.iter().find(|file| **file != path).unwrap();
        assert!(original.to_string_lossy().ends_with(", original voice.wav"));
        let (voice, original) = (read(&path), read(original));
        assert_eq!(voice.len(), original.len());
        assert!(voice.len() > RATE * 9 / 10, "{}", voice.len());
        assert!(is_tone(&voice[RATE / 5..RATE * 4 / 5]), "the last words");
        assert!(is_tone(&original[RATE / 10..RATE * 4 / 10]));
        assert_eq!(loudest(&original[RATE * 7 / 10..]), 0.0, "after the stop");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn your_original_voice_is_only_saved_if_wanted() {
        let (folder, taps) = (folder("one"), [Arc::new(Tap::default()), Arc::default()]);
        for count in 1..=2 {
            let recording = Recording::start(folder.clone(), taps[0].clone(), None, || false);
            play([&taps[0], &taps[1]], Instant::now(), 0..10);
            recording.stop();
            assert!(
                !end(recording)
                    .unwrap()
                    .to_string_lossy()
                    .contains("original")
            );
            assert_eq!(files(&folder).len(), count, "even within a second");
        }
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn it_can_be_played_even_if_it_breaks_off() {
        let (folder, taps) = (folder("cut"), [Arc::new(Tap::default()), Arc::default()]);
        let recording = Recording::start(folder.clone(), taps[0].clone(), None, || true);
        play([&taps[0], &taps[1]], Instant::now(), 0..150);
        wait_until("it can be played", || {
            let unfinished = fs::read(&files(&folder)[0]).unwrap();
            let size = u32::from_le_bytes(unfinished[40..44].try_into().unwrap()) as usize;
            assert!(size <= unfinished.len() - HEADER, "{size}");
            size > RATE
        });
        let path = recording.finish().unwrap().unwrap();
        assert!(read(&path).len() > RATE * 14 / 10, "even while busy");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_folder_that_cannot_be_used_is_said_so() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let tap = Arc::new(Tap::default());
        let recording = Recording::start(file.join("inside"), tap.clone(), None, || false);
        let problem = end(recording).unwrap_err();
        assert!(
            problem.starts_with("Nothing can be recorded to"),
            "{problem}"
        );
        assert!(!tap.open.load(Relaxed));
    }
}
