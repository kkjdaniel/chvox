//! A development build keeps a logbook of everything that is said, so that what went wrong can be looked up
//! afterwards: what the microphone heard, what the new voice made of it, and what the recogniser and the voice
//! did on the way. Only a build with the `logbook` feature keeps one. In any other, the functions here do nothing.
use crate::engine::{MIC_RATE, RATE};
use crate::streamer::Piece;
use crate::{settings, wav};
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

const SECS_KEPT_FROM_BEFORE_TALKING: f64 = 1.0;
const SECS_OF_QUIET_THAT_END_AN_ENTRY: f64 = 1.0;
const LONGEST_ENTRY_SECS: f64 = 300.0;
const SHORTEST_WAIT_NOTED_SECS: f64 = 0.05;
const MOST_BYTES_KEPT: u64 = 1 << 30;
const INDEX: &str = "logbook.txt";

fn secs(samples: usize, rate: usize) -> f64 {
    samples as f64 / rate as f64
}

/// One stretch of talking, from a second before it until the voice has said the last of it.
pub struct Entry {
    /// What the microphone heard, at `MIC_RATE`.
    pub you: Vec<f32>,
    /// What the voice said, at `RATE`. It starts at the same moment as `you`.
    pub voice: Vec<f32>,
    /// What happened, with the seconds into the entry and who did it.
    pub lines: Vec<(f64, &'static str, String)>,
    /// The words that went to the voice.
    pub given: String,
    pub about: Vec<(&'static str, String)>,
}

impl Entry {
    pub fn text(&self, number: usize, when: &str) -> String {
        let about = self
            .about
            .iter()
            .map(|(what, value)| format!(". {what}: {value}"));
        let mut text = format!(
            "Entry {number}, {when}, Chvox {}{}.\nTimes are seconds into \"{number:04} you.wav\" and \
             \"{number:04} voice.wav\", which start at the same moment.\n\n",
            env!("CARGO_PKG_VERSION"),
            about.collect::<String>(),
        );
        for (at, who, line) in &self.lines {
            text += &format!("{at:7.2}  {who:<5}  {line}\n");
        }
        text
    }

    pub fn save(&self, folder: &Path, number: usize, when: &str) -> io::Result<()> {
        let file = |rest: &str| folder.join(format!("{number:04}{rest}"));
        save_sound(&file(" you.wav"), &self.you, MIC_RATE)?;
        save_sound(&file(" voice.wav"), &self.voice, RATE)?;
        fs::write(file(".txt"), self.text(number, when))?;
        let mut index = OpenOptions::new()
            .create(true)
            .append(true)
            .open(folder.join(INDEX))?;
        let length = secs(self.you.len(), MIC_RATE);
        writeln!(index, "{number:04}  {when}  {length:5.1} s  {}", self.given)
    }
}

fn save_sound(path: &Path, sound: &[f32], rate: usize) -> io::Result<()> {
    let mut bytes = wav::header(sound.len(), rate).to_vec();
    bytes.extend(wav::samples(sound));
    fs::write(path, bytes)
}

/// Collects what belongs to the entry under way. Every change comes with the moment it happened.
pub struct Book {
    began: Instant,
    open: bool,
    you: Vec<f32>,
    /// When each stretch of the sound from before the entry came, and how long it is.
    came: VecDeque<(Instant, usize)>,
    voice: Vec<f32>,
    voice_heard_until: Instant,
    quiet_samples: usize,
    lines: Vec<(Instant, &'static str, String)>,
    given: Vec<String>,
    recognised: String,
    voice_waiting: Option<(Instant, f64)>,
    about: Vec<(&'static str, String)>,
}

impl Book {
    pub fn new(now: Instant) -> Self {
        Self {
            began: now,
            open: false,
            you: vec![],
            came: VecDeque::new(),
            voice: vec![],
            voice_heard_until: now,
            quiet_samples: 0,
            lines: vec![],
            given: vec![],
            recognised: String::new(),
            voice_waiting: None,
            about: vec![],
        }
    }

    /// Takes in what the microphone heard just now, and gives back an entry that has ended. The sound is the
    /// entry's clock, so this comes before anything slow is done with the sound.
    ///
    /// `busy`: you are talking, or the voice has not said everything yet.
    pub fn heard(&mut self, chunk: &[f32], busy: bool, now: Instant) -> Option<Entry> {
        self.you.extend_from_slice(chunk);
        if !self.open {
            self.came.push_back((now, chunk.len()));
            let kept = (SECS_KEPT_FROM_BEFORE_TALKING * MIC_RATE as f64) as usize;
            while let Some(&(_, oldest)) = self.came.front()
                && self.you.len() - oldest >= kept
            {
                self.you.drain(..oldest);
                self.came.pop_front();
            }
            let began = self.began_by_the_promptest_sound().unwrap_or(now);
            self.lines.retain(|(at, ..)| *at >= began);
            (self.began, self.open, self.quiet_samples) = (began, busy, 0);
            if self.open {
                self.came.clear();
            }
            return None;
        }
        self.quiet_samples = match busy {
            true => 0,
            false => self.quiet_samples + chunk.len(),
        };
        let over = secs(self.quiet_samples, MIC_RATE) >= SECS_OF_QUIET_THAT_END_AN_ENTRY
            || secs(self.you.len(), MIC_RATE) >= LONGEST_ENTRY_SECS;
        over.then(|| self.close()).flatten()
    }

    /// Sound may come late, when the thread that listens was held up, but never early. So the stretch that puts
    /// the beginning earliest came with the least delay, and is the one to go by.
    fn began_by_the_promptest_sound(&self) -> Option<Instant> {
        let mut samples = 0;
        let began = self.came.iter().filter_map(|&(came, length)| {
            samples += length;
            came.checked_sub(Duration::from_secs_f64(secs(samples, MIC_RATE)))
        });
        began.min()
    }

    /// Takes in sound that was handed over to be played. It is heard at once, or after what was handed over before.
    pub fn played(&mut self, sound: &[f32], now: Instant) {
        if !self.open {
            return;
        }
        let heard_at = now.max(self.voice_heard_until);
        self.voice_heard_until = heard_at + Duration::from_secs_f64(secs(sound.len(), RATE));
        let into = heard_at.saturating_duration_since(self.began).as_secs_f64();
        let place = ((into * RATE as f64) as usize).max(self.voice.len());
        self.voice.resize(place, 0.0);
        self.voice.extend_from_slice(sound);
    }

    pub fn note(&mut self, who: &'static str, text: String, now: Instant) {
        self.lines.push((now, who, text));
    }

    pub fn talking_begins(&mut self, now: Instant) {
        self.recognised.clear();
        self.note("you", "start talking".into(), now);
    }

    /// Notes what the recogniser makes of the sound so far, whenever that has changed.
    pub fn recognised(&mut self, words: &[String], now: Instant) {
        let all = words.join(" ");
        if all != self.recognised {
            self.note("heard", format!("\"{all}\""), now);
            self.recognised = all;
        }
    }

    pub fn given(&mut self, piece: &Piece, now: Instant) {
        let then = match piece.next.as_str() {
            "" => String::new(),
            next => format!(" then probably \"{next}\""),
        };
        let text = match (&piece.sound, piece.text.as_str()) {
            (Some(_), text) => format!("{text} as your own sound"),
            (None, "") if then.is_empty() => return,
            (None, "") => then.trim_start().to_string(),
            (None, text) => {
                self.given.push(text.to_string());
                format!("\"{text}\"{then}")
            }
        };
        self.note("given", text, now);
    }

    pub fn voice_waits(&mut self, unsaid_phonemes: f64, now: Instant) {
        self.voice_waiting.get_or_insert((now, unsaid_phonemes));
    }

    pub fn voice_goes_on(&mut self, now: Instant) {
        let Some((since, unsaid)) = self.voice_waiting.take() else {
            return;
        };
        let waited = now.saturating_duration_since(since).as_secs_f64();
        if waited >= SHORTEST_WAIT_NOTED_SECS {
            let text = format!("waited {waited:.2} s for words, with {unsaid:.0} phonemes unsaid");
            self.note("voice", text, since);
        }
    }

    pub fn about(&mut self, what: &'static str, value: &str) {
        self.about.retain(|(known, _)| *known != what);
        self.about.push((what, value.to_string()));
    }

    pub fn close(&mut self) -> Option<Entry> {
        if !std::mem::take(&mut self.open) {
            self.you.clear();
            self.came.clear();
            return None;
        }
        let began = self.began;
        let mut lines = std::mem::take(&mut self.lines);
        lines.sort_by_key(|(at, ..)| *at);
        let into = |at: Instant| at.saturating_duration_since(began).as_secs_f64();
        let you = std::mem::take(&mut self.you);
        let mut voice = std::mem::take(&mut self.voice);
        voice.resize(voice.len().max(you.len() * RATE / MIC_RATE), 0.0);
        self.recognised.clear();
        self.voice_waiting = None;
        Some(Entry {
            you,
            voice,
            lines: (lines.into_iter())
                .map(|(at, who, text)| (into(at), who, text))
                .collect(),
            given: std::mem::take(&mut self.given).join(" "),
            about: self.about.clone(),
        })
    }
}

/// The folder with a folder for every time a development build was run. `CHVOX_LOGBOOK` names another.
pub fn root() -> PathBuf {
    match std::env::var_os("CHVOX_LOGBOOK") {
        Some(folder) => PathBuf::from(folder),
        None => settings::folder().join("logbook"),
    }
}

fn bytes_in(folder: &Path) -> u64 {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    files
        .filter_map(|file| file.metadata().ok())
        .map(|file| file.len())
        .sum()
}

/// Removes the oldest logbooks, until those left take up no more room than this. Only folders with a logbook's
/// index in them are counted or touched.
fn remove_oldest(root: &Path, most_bytes: u64) {
    let folders = fs::read_dir(root).into_iter().flatten().flatten();
    let mut books: Vec<(PathBuf, u64)> = folders
        .map(|folder| folder.path())
        .filter(|folder| folder.join(INDEX).is_file())
        .map(|folder| {
            let bytes = bytes_in(&folder);
            (folder, bytes)
        })
        .collect();
    books.sort();
    let mut all: u64 = books.iter().map(|(_, bytes)| bytes).sum();
    for (book, bytes) in books {
        if all <= most_bytes {
            break;
        }
        if fs::remove_dir_all(&book).is_ok() {
            all -= bytes;
        }
    }
}

enum Work {
    Save(Entry, jiff::Zoned),
    TellWhenAllIsSaved(Sender<()>),
}

/// Saves one entry after the other, away from the thread that listens. The folder is named after the moment the
/// first entry of this run began.
fn saver() -> &'static Sender<Work> {
    static SAVER: OnceLock<Sender<Work>> = OnceLock::new();
    SAVER.get_or_init(|| {
        let (saver, work) = channel();
        std::thread::spawn(move || {
            let (mut folder, mut number) = (None, 0);
            for work in work {
                let (entry, began) = match work {
                    Work::Save(entry, began) => (entry, began),
                    Work::TellWhenAllIsSaved(asker) => {
                        let _ = asker.send(());
                        continue;
                    }
                };
                let folder = folder.get_or_insert_with(|| {
                    let root = root();
                    remove_oldest(&root, MOST_BYTES_KEPT);
                    root.join(began.strftime("%Y-%m-%d %H.%M.%S").to_string())
                });
                number += 1;
                let when = began.strftime("%Y-%m-%d %H:%M:%S").to_string();
                let saved =
                    fs::create_dir_all(&*folder).and_then(|()| entry.save(folder, number, &when));
                if let Err(trouble) = saved {
                    eprintln!(
                        "The logbook in {} could not be written: {trouble}",
                        folder.display()
                    );
                }
            }
        });
        saver
    })
}

fn save(entry: Entry) {
    let now = jiff::Zoned::now();
    let length = Duration::from_secs_f64(secs(entry.you.len(), MIC_RATE));
    let began = now.checked_sub(length).unwrap_or(now);
    let _ = saver().send(Work::Save(entry, began));
}

#[cfg(feature = "logbook")]
fn with<T>(change: impl FnOnce(&mut Book, Instant) -> T) -> Option<T> {
    static BOOK: std::sync::Mutex<Option<Book>> = std::sync::Mutex::new(None);
    let now = Instant::now();
    let mut book = BOOK.lock().unwrap();
    Some(change(book.get_or_insert_with(|| Book::new(now)), now))
}

#[cfg(not(feature = "logbook"))]
#[inline(always)]
fn with<T>(_: impl FnOnce(&mut Book, Instant) -> T) -> Option<T> {
    None
}

/// What a build that keeps a logbook says about it, once each time it is run.
pub fn notice() -> Option<String> {
    static TOLD: AtomicBool = AtomicBool::new(false);
    let tell = cfg!(feature = "logbook") && !TOLD.swap(true, Relaxed);
    tell.then(|| "Development build: everything you say is saved in the logbook.".into())
}

/// See [`Book::heard`], also for when to call this. An entry that has ended is saved without holding this up.
pub fn heard(chunk: &[f32], busy: impl FnOnce() -> bool) {
    if !cfg!(feature = "logbook") {
        return;
    }
    let busy = busy();
    if let Some(Some(entry)) = with(|book, now| book.heard(chunk, busy, now)) {
        save(entry);
    }
}

/// Ends the entry under way, as when listening pauses. It is saved without holding this up.
pub fn end_entry() {
    if let Some(Some(entry)) = with(|book, _| book.close()) {
        save(entry);
    }
}

/// Ends the entry under way, and comes back when every entry has been saved, as before the program ends.
pub fn finish() {
    end_entry();
    if cfg!(feature = "logbook") {
        let (asker, all_saved) = channel();
        let _ = saver().send(Work::TellWhenAllIsSaved(asker));
        let _ = all_saved.recv();
    }
}

pub fn played(sound: &[f32]) {
    with(|book, now| book.played(sound, now));
}

pub fn talking_begins() {
    with(|book, now| book.talking_begins(now));
}

pub fn recognised(words: &[String]) {
    with(|book, now| book.recognised(words, now));
}

pub fn given(piece: &Piece) {
    with(|book, now| book.given(piece, now));
}

pub fn note(who: &'static str, text: impl FnOnce() -> String) {
    with(|book, now| book.note(who, text(), now));
}

pub fn voice_waits(unsaid_phonemes: f64) {
    with(|book, now| book.voice_waits(unsaid_phonemes, now));
}

pub fn voice_goes_on() {
    with(|book, now| book.voice_goes_on(now));
}

pub fn about(what: &'static str, value: &str) {
    with(|book, _| book.about(what, value));
}

#[cfg(test)]
mod tests {
    use super::*;

    const TENTH: usize = MIC_RATE / 10;

    struct Clock(Instant);

    impl Clock {
        fn at(&self, seconds: f64) -> Instant {
            self.0 + Duration::from_secs_f64(seconds)
        }
    }

    /// Feeds tenths of a second, numbered from one, and gives back the entries that ended on the way.
    fn feed(
        book: &mut Book,
        clock: &Clock,
        tenths: std::ops::RangeInclusive<usize>,
        busy: bool,
    ) -> Vec<Entry> {
        let chunk =
            |tenth: usize| book.heard(&[tenth as f32; TENTH], busy, clock.at(tenth as f64 / 10.0));
        tenths.filter_map(chunk).collect()
    }

    fn started() -> (Book, Clock) {
        let clock = Clock(Instant::now());
        (Book::new(clock.0), clock)
    }

    #[test]
    fn an_entry_runs_from_a_second_before_you_talk_until_a_second_after_all_is_said() {
        let (mut book, clock) = started();
        assert!(feed(&mut book, &clock, 1..=30, false).is_empty());
        assert!(feed(&mut book, &clock, 31..=50, true).is_empty());
        assert!(feed(&mut book, &clock, 51..=59, false).is_empty());
        let ended = feed(&mut book, &clock, 60..=60, false);
        let [entry] = &ended[..] else {
            panic!("{} entries", ended.len())
        };
        assert_eq!(entry.you.len(), 39 * TENTH);
        assert_eq!((entry.you[0], entry.you[39 * TENTH - 1]), (22.0, 60.0));
        assert_eq!(
            entry.voice.len(),
            39 * RATE / 10,
            "as long as what was heard"
        );
        assert!(
            feed(&mut book, &clock, 61..=90, false).is_empty(),
            "nothing more to save"
        );
    }

    #[test]
    fn sound_that_comes_late_does_not_move_the_entry() {
        let (mut book, clock) = started();
        feed(&mut book, &clock, 1..=10, false);
        book.heard(&[0.0; TENTH], true, clock.at(1.14));
        book.note("voice", "at one second".into(), clock.at(1.0));
        let entry = book.close().unwrap();
        assert_eq!(entry.you.len(), 10 * TENTH);
        assert!(
            (entry.lines[0].0 - 0.9).abs() < 1e-6,
            "{}",
            entry.lines[0].0
        );
    }

    #[test]
    fn talking_on_within_a_second_stays_in_the_same_entry() {
        let (mut book, clock) = started();
        feed(&mut book, &clock, 1..=5, true);
        feed(&mut book, &clock, 6..=14, false);
        feed(&mut book, &clock, 15..=20, true);
        assert!(feed(&mut book, &clock, 21..=29, false).is_empty());
        assert_eq!(feed(&mut book, &clock, 30..=30, false).len(), 1);
    }

    #[test]
    fn the_voice_is_put_where_it_was_heard() {
        let (mut book, clock) = started();
        feed(&mut book, &clock, 1..=25, true);
        let frame = vec![0.5; RATE * 2 / 25];
        book.played(&frame, clock.at(1.5));
        book.played(&frame, clock.at(1.51));
        book.played(&frame, clock.at(2.0));
        let entry = book.close().unwrap();
        let begins: Vec<usize> = (1..entry.voice.len())
            .filter(|&i| entry.voice[i] != 0.0 && entry.voice[i - 1] == 0.0)
            .collect();
        assert_eq!(
            begins,
            [RATE * 3 / 2, RATE * 2],
            "the second follows the first"
        );
        let end = RATE * 3 / 2 + 2 * frame.len();
        assert_eq!((entry.voice[end - 1], entry.voice[end]), (0.5, 0.0));
    }

    #[test]
    fn sound_played_while_nothing_is_being_said_is_left_out() {
        let (mut book, clock) = started();
        feed(&mut book, &clock, 1..=5, false);
        book.played(&[0.5; 100], clock.at(0.5));
        feed(&mut book, &clock, 6..=8, true);
        assert!(book.close().unwrap().voice.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn notes_are_in_order_with_their_seconds_into_the_entry() {
        let (mut book, clock) = started();
        book.note("voice", "long ago".into(), clock.at(0.1));
        feed(&mut book, &clock, 1..=30, false);
        book.talking_begins(clock.at(3.05));
        book.recognised(&["Hello".to_string()], clock.at(3.06));
        feed(&mut book, &clock, 31..=40, true);
        book.voice_waits(1.0, clock.at(3.5));
        book.recognised(&["Hello".to_string()], clock.at(3.6));
        book.voice_waits(0.0, clock.at(3.6));
        book.voice_goes_on(clock.at(3.75));
        book.voice_waits(0.0, clock.at(3.8));
        book.voice_goes_on(clock.at(3.81));
        book.note("voice", "done".into(), clock.at(3.7));
        let entry = book.close().unwrap();
        let lines: Vec<String> = (entry.lines.iter())
            .map(|(at, who, text)| format!("{at:.2} {who} {text}"))
            .collect();
        let wanted = [
            "0.95 you start talking",
            "0.96 heard \"Hello\"",
            "1.40 voice waited 0.25 s for words, with 1 phonemes unsaid",
            "1.60 voice done",
        ];
        assert_eq!(lines, wanted);
    }

    #[test]
    fn what_went_to_the_voice_is_noted_and_summed_up() {
        let (mut book, clock) = started();
        feed(&mut book, &clock, 1..=5, true);
        let piece = |text: &str, next: &str, sound: Option<Vec<f32>>| Piece {
            text: text.into(),
            next: next.into(),
            sound,
            ..Default::default()
        };
        book.given(&piece("I think", "we should", None), clock.at(0.5));
        book.given(&piece("", "we should go", None), clock.at(0.5));
        book.given(&piece("", "", None), clock.at(0.5));
        book.given(&piece("we should", "", None), clock.at(0.5));
        book.given(&piece("[laugh]", "", Some(vec![])), clock.at(0.5));
        let entry = book.close().unwrap();
        let lines: Vec<&str> = entry.lines.iter().map(|(.., text)| text.as_str()).collect();
        let wanted = [
            "\"I think\" then probably \"we should\"",
            "then probably \"we should go\"",
            "\"we should\"",
            "[laugh] as your own sound",
        ];
        assert_eq!(lines, wanted);
        assert_eq!(entry.given, "I think we should");
    }

    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("chvox-logbook-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn an_entry_is_saved_as_two_sounds_a_text_and_a_line_in_the_index() {
        let folder = scratch("save");
        let (mut book, clock) = started();
        book.about("Voice", "Somebody");
        feed(&mut book, &clock, 1..=10, true);
        book.given(
            &Piece {
                text: "Hello".into(),
                ..Default::default()
            },
            clock.at(0.5),
        );
        let entry = book.close().unwrap();
        entry.save(&folder, 7, "2026-12-28 17:05:31").unwrap();
        entry.save(&folder, 8, "2026-12-28 17:05:40").unwrap();
        let size = |name: &str| fs::metadata(folder.join(name)).unwrap().len() as usize;
        assert_eq!(size("0007 you.wav"), wav::HEADER + 2 * MIC_RATE);
        assert_eq!(size("0007 voice.wav"), wav::HEADER + 2 * RATE);
        let text = fs::read_to_string(folder.join("0007.txt")).unwrap();
        assert!(
            text.starts_with("Entry 7, 2026-12-28 17:05:31, Chvox "),
            "{text}"
        );
        assert!(text.contains(". Voice: Somebody.\n"), "{text}");
        assert!(text.ends_with("   0.50  given  \"Hello\"\n"), "{text}");
        let index = fs::read_to_string(folder.join(INDEX)).unwrap();
        let wanted = "0007  2026-12-28 17:05:31    1.0 s  Hello\n0008  2026-12-28 17:05:40    1.0 s  Hello\n";
        assert_eq!(index, wanted);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_oldest_logbooks_go_when_they_take_up_too_much_room() {
        let root = scratch("room");
        let book = |name: &str, index: bool| {
            fs::create_dir_all(root.join(name)).unwrap();
            fs::write(root.join(name).join("0001 you.wav"), [0; 1000]).unwrap();
            if index {
                fs::write(root.join(name).join(INDEX), [0; 24]).unwrap();
            }
        };
        book("2026-12-26 10.00.00", true);
        book("2026-12-27 10.00.00", true);
        book("2026-12-28 10.00.00", true);
        book("2026-12-25 something else", false);
        remove_oldest(&root, 2100);
        let mut left: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .map(|folder| folder.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        let wanted = [
            "2026-12-25 something else",
            "2026-12-27 10.00.00",
            "2026-12-28 10.00.00",
        ];
        assert_eq!(left, wanted);
        fs::remove_dir_all(root).unwrap();
    }
}
