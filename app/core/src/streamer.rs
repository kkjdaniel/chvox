use crate::engine::{Engine, LOUDNESS, MIC_RATE, loudness};
use crate::logbook;
use crate::words::{is_sound, joined, plain, sound_to_say};
use std::sync::Arc;
use std::time::Instant;

/// The most seconds of new sound between two goes at recognising it.
const EVERY: f64 = 0.15;
const LONG: f64 = 4.0;
const CONTEXT: usize = 6;
const FADE: f64 = 0.3;

const LEAD: f64 = 0.2;
const WORD_UNCHANGED_SECS: f64 = 0.25;
const LAST_WORD_UNCHANGED_SECS: f64 = 0.35;
const QUIET_SECS: f64 = 0.16;
const QUIET_LOUDNESS_RATIO: f32 = 0.2;
const FIRST_PIECE_MIN_WORDS: usize = 2;
const LOOK_AHEAD_WORDS: usize = 3;
/// A number can become this many fewer words, as "five pounds and twenty pence" does. Words further back than this
/// that look like the last ones said are from earlier on, and would all be said again.
const MOST_WORDS_BACK: usize = 6;
const MARKS: [char; 6] = ['.', ',', '?', '!', ';', ':'];

#[derive(Clone, Debug, Default)]
pub struct Piece {
    pub text: String,
    pub ended: bool,
    pub loudness: f32,
    /// What will probably follow. The voice does not say it, but shapes the words as if it were coming.
    /// Without any text, this is all that has changed.
    pub next: String,
}

impl Piece {
    fn phrase_end() -> Self {
        Self {
            ended: true,
            ..Default::default()
        }
    }

    fn look_ahead_only(next: String) -> Self {
        Self {
            next,
            ..Default::default()
        }
    }
}

struct Candidate {
    word: String,
    unchanged_secs: f64,
}

#[derive(Default)]
pub struct Gate {
    /// Sound has to be this loud to count as you talking. With 0, all of it does.
    pub least: f32,
    faint: usize,
}

impl Gate {
    fn open(&mut self, chunk: &[f32]) -> bool {
        let power = chunk.iter().map(|v| v * v).sum::<f32>() / chunk.len().max(1) as f32;
        self.faint = match power.sqrt() >= self.least {
            true => 0,
            false => self.faint.saturating_add(chunk.len()),
        };
        seconds(self.faint) <= FADE
    }
}

/// How loud sound has to be at this sensitivity, from 0 to 1. At 1 anything goes. Just below that only the
/// faintest sound is left out, at 50 dB under the loudest there can be, and at 0 all but a raised voice.
pub fn least(sensitivity: f32) -> f32 {
    match sensitivity {
        s if s >= 1.0 => 0.0,
        s => 10f32.powf((-18.0 - 32.0 * s.max(0.0)) / 20.0),
    }
}

pub struct Streamer {
    engine: Arc<Engine>,
    pub gate: Gate,
    before: Vec<f32>,
    pub talking: bool,
    heard: bool,
    audio: Vec<f32>,
    every: f64,
    fresh: usize,
    unspoken: usize,
    loudness: Option<f32>,
    candidates: Vec<Candidate>,
    said: Vec<String>,
    told_look_ahead: String,
    voice_mid_phrase: bool,
}

fn seconds(samples: usize) -> f64 {
    samples as f64 / MIC_RATE as f64
}

impl Streamer {
    pub fn new(engine: Arc<Engine>) -> Self {
        Self {
            every: engine.recognise_every_secs,
            engine,
            gate: Gate::default(),
            before: vec![],
            talking: false,
            heard: false,
            audio: vec![],
            fresh: 0,
            unspoken: 0,
            loudness: None,
            candidates: vec![],
            said: vec![],
            told_look_ahead: String::new(),
            voice_mid_phrase: false,
        }
    }

    /// Returns a piece when there is something to say.
    ///
    /// `behind`: more microphone sound is already waiting, so skip optional work.
    pub fn feed(&mut self, chunk: &[f32], behind: bool) -> Option<Piece> {
        let was = self.talking;
        let others = std::mem::replace(&mut self.heard, self.engine.talking(chunk));
        self.talking = self.gate.open(chunk) && self.heard;
        if self.talking && !was {
            let most = if others { LEAD } else { 1.0 };
            let skip = self
                .before
                .len()
                .saturating_sub((most * MIC_RATE as f64) as usize);
            self.audio = self.before[skip..].to_vec();
            self.unspoken = 0;
            self.candidates.clear();
            self.said.clear();
            self.told_look_ahead.clear();
            self.voice_mid_phrase = false;
            self.make_recognition_due();
            logbook::talking_begins();
        }
        self.before.extend_from_slice(chunk);
        self.before
            .drain(..self.before.len().saturating_sub(MIC_RATE / 2));
        let ended = was && !self.talking;
        if ended && self.heard {
            self.before.clear();
        }
        if !self.talking && !ended {
            return None;
        }
        self.audio.extend_from_slice(chunk);
        self.fresh += chunk.len();
        self.unspoken += chunk.len();
        if !ended && (behind || seconds(self.fresh) < self.every) {
            return None;
        }
        self.next_piece(ended)
    }

    /// Finish off whatever you were in the middle of saying, and start afresh.
    pub fn flush(&mut self) -> Option<Piece> {
        let was = std::mem::take(&mut self.talking);
        self.engine.reset();
        self.heard = false;
        self.before.clear();
        if was { self.next_piece(true) } else { None }
    }

    fn make_recognition_due(&mut self) {
        self.fresh = (self.every * MIC_RATE as f64) as usize;
    }

    fn next_piece(&mut self, ended: bool) -> Option<Piece> {
        let fresh = seconds(std::mem::take(&mut self.fresh));
        let start = Instant::now();
        let (now, starts) = self.engine.recognise(&self.audio);
        logbook::recognised(&now);
        // Leaves a slow computer time for other things.
        self.every =
            (1.5 * start.elapsed().as_secs_f64()).clamp(self.engine.recognise_every_secs, EVERY);
        let resume = resume_point(&now, &self.said);
        let mut ready = now[resume..].to_vec();
        let mut phrase_ends = ended;
        if !ended {
            self.candidates = candidates(&ready, &self.candidates, fresh);
            let count = settled(&self.candidates, quiet(&self.audio));
            phrase_ends = count > 0 && count == ready.len();
            ready.truncate(count);
            let words = ready.iter().filter(|w| !is_sound(w)).count();
            if !self.voice_mid_phrase && !phrase_ends && words < FIRST_PIECE_MIN_WORDS {
                ready.clear();
            }
            if ready.is_empty() {
                return self.changed_look_ahead();
            }
        }

        if self.said.iter().chain(&ready).all(|w| is_sound(w)) {
            let text = now.iter().find_map(|w| sound_to_say(w));
            return text.filter(|_| ended).map(|text| Piece {
                text: text.to_string(),
                ended: true,
                loudness: self.listen_to_loudness(),
                ..Default::default()
            });
        }
        self.said.extend_from_slice(&ready);
        if !ended {
            self.candidates.drain(..ready.len());
            self.forget(&starts, resume + ready.len());
        }
        let spoken: Vec<&str> = ready
            .iter()
            .filter(|w| !is_sound(w))
            .map(String::as_str)
            .collect();
        if spoken.is_empty() {
            let voice_stops = phrase_ends && !ended && std::mem::take(&mut self.voice_mid_phrase);
            return voice_stops.then(Piece::phrase_end);
        }
        self.voice_mid_phrase = !phrase_ends;
        self.told_look_ahead = match phrase_ends {
            true => String::new(),
            false => look_ahead(&self.candidates),
        };
        Some(Piece {
            text: spoken.join(" "),
            ended: phrase_ends,
            loudness: self.listen_to_loudness(),
            next: self.told_look_ahead.clone(),
        })
    }

    fn changed_look_ahead(&mut self) -> Option<Piece> {
        let ahead = look_ahead(&self.candidates);
        if !self.voice_mid_phrase || ahead == self.told_look_ahead {
            return None;
        }
        self.told_look_ahead = ahead;
        Some(Piece::look_ahead_only(self.told_look_ahead.clone()))
    }

    fn listen_to_loudness(&mut self) -> f32 {
        let recent = self.unspoken.max(MIC_RATE / 2).min(self.audio.len());
        self.unspoken = 0;
        let now = loudness(&self.audio[self.audio.len() - recent..]);
        let now = now.clamp(*LOUDNESS.start(), *LOUDNESS.end());
        let eased = self.loudness.map_or(now, |before| (before * now).sqrt());
        self.loudness = Some(eased);
        eased
    }

    fn forget(&mut self, starts: &[f32], spoken: usize) {
        let cut = spoken.saturating_sub(CONTEXT);
        if seconds(self.audio.len()) < LONG || cut == 0 || cut >= starts.len() {
            return;
        }
        let from = ((f64::from(starts[cut]) - 0.1) * MIC_RATE as f64).max(0.0) as usize;
        self.audio.drain(..from.min(self.audio.len()));
        self.said.drain(..self.said.len().saturating_sub(CONTEXT));
    }
}

fn candidates(now: &[String], before: &[Candidate], fresh_secs: f64) -> Vec<Candidate> {
    let same = (now.iter().zip(before))
        .take_while(|(word, was)| plain(word) == plain(&was.word))
        .count();
    let unchanged_secs = |i: usize| match i < same {
        true => before[i].unchanged_secs + fresh_secs,
        false => 0.0,
    };
    let aged = now.iter().enumerate().map(|(i, word)| Candidate {
        word: word.clone(),
        unchanged_secs: unchanged_secs(i),
    });
    aged.collect()
}

fn look_ahead(candidates: &[Candidate]) -> String {
    let words = candidates.iter().map(|candidate| candidate.word.as_str());
    let all = words.filter(|word| !is_sound(word));
    let words: Vec<&str> = all.clone().take(LOOK_AHEAD_WORDS).collect();
    let text = words.join(" ");
    // The recogniser ends whatever it has heard with a full stop, so the mark after the last word heard says
    // nothing yet. The voice would get ready to end the sentence there.
    match words.len() == all.count() {
        true => text.trim_end_matches(MARKS).to_string(),
        false => text,
    }
}

fn quiet(audio: &[f32]) -> bool {
    let from = audio
        .len()
        .saturating_sub((QUIET_SECS * MIC_RATE as f64) as usize);
    let power =
        audio[from..].iter().map(|v| v * v).sum::<f32>() / (audio.len() - from).max(1) as f32;
    power.sqrt() < QUIET_LOUDNESS_RATIO * loudness(audio)
}

/// The recogniser changes its mind about the last words it heard as more of them comes in, so a word has to
/// stay for a while. The last one may be half a word, so it waits for the next, or until you have gone quiet.
fn settled(candidates: &[Candidate], speaker_quiet: bool) -> usize {
    let unchanged = unchanged_long_enough(candidates, speaker_quiet);
    without_a_word_cut_off_from_the_next(candidates, unchanged)
}

fn unchanged_long_enough(candidates: &[Candidate], speaker_quiet: bool) -> usize {
    let Some((last, earlier)) = candidates.split_last() else {
        return 0;
    };
    let long_enough = |word: &&Candidate| word.unchanged_secs >= WORD_UNCHANGED_SECS;
    let count = earlier.iter().take_while(long_enough).count();
    let last_too =
        count == earlier.len() && speaker_quiet && last.unchanged_secs >= LAST_WORD_UNCHANGED_SECS;
    count + usize::from(last_too)
}

fn without_a_word_cut_off_from_the_next(candidates: &[Candidate], count: usize) -> usize {
    let belongs_with_next = |i: usize| {
        let next = candidates.get(i + 1).map_or("", |next| next.word.as_str());
        joined(&candidates[i].word, next)
    };
    let last_whole = (0..count).rev().find(|&i| !belongs_with_next(i));
    last_whole.map_or(0, |i| i + 1)
}

/// How many of the words there are now have been said. The recogniser changes its mind about earlier words, and
/// can make two of one ("don't", "do not") or one of two, so this lines up the last words said with those.
fn resume_point(now: &[String], said: &[String]) -> usize {
    let full = |word: &String| match plain(word).as_str() {
        "gonna" => "goingto".to_string(),
        "wanna" => "wantto".to_string(),
        word => word.to_string(),
    };
    let words = |all: &[String]| -> Vec<String> { all.iter().map(full).collect() };
    let (now, expected) = (words(now), said.len());
    let tail = words(&said[expected.saturating_sub(4)..]);
    let split = |a: &str, b: &str| match unlike(a, b) {
        close if close <= 0.4 => close,
        _ => f64::INFINITY,
    };
    // How badly the first so many words of the tail fit those that end at each place in `now`.
    let mut rows = vec![vec![0.0; now.len() + 1]];
    for i in 1..=tail.len() {
        let mut row: Vec<f64> = vec![];
        for j in 0..=now.len() {
            let mut fits = vec![rows[i - 1][j] + 1.0];
            if j > 0 {
                fits.push(row[j - 1] + 1.0);
                fits.push(rows[i - 1][j - 1] + unlike(&tail[i - 1], &now[j - 1]));
            }
            if j > 1 {
                fits.push(rows[i - 1][j - 2] + split(&tail[i - 1], &now[j - 2..j].concat()));
            }
            if i > 1 && j > 0 {
                fits.push(rows[i - 2][j - 1] + split(&tail[i - 2..i].concat(), &now[j - 1]));
            }
            row.push(fits.into_iter().fold(f64::INFINITY, f64::min));
        }
        rows.push(row);
    }
    let misfit = |end: usize| rows[tail.len()][end] + 0.01 * end.abs_diff(expected) as f64;
    let earliest = expected.saturating_sub(MOST_WORDS_BACK).min(now.len());
    // The earliest of equally good places.
    (earliest..=now.len()).fold(earliest, |best, end| {
        if misfit(end) < misfit(best) {
            end
        } else {
            best
        }
    })
}

/// From 0 for the same letters to 1 for nothing in common.
fn unlike(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let swap = corner + usize::from(x != y);
            corner = row[j + 1];
            row[j + 1] = swap.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()] as f64 / a.len().max(b.len()).max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split(' ')
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    }

    fn heard(text: &str, unchanged_secs: &[f64]) -> Vec<Candidate> {
        let secs = unchanged_secs.iter().copied().chain(std::iter::repeat(0.0));
        let both = words(text).into_iter().zip(secs);
        both.map(|(word, unchanged_secs)| Candidate {
            word,
            unchanged_secs,
        })
        .collect()
    }

    fn ready(now: &str, unchanged_secs: &[f64], quiet: bool) -> String {
        let now = heard(now, unchanged_secs);
        let settled: Vec<&str> = now[..settled(&now, quiet)]
            .iter()
            .map(|candidate| candidate.word.as_str())
            .collect();
        settled.join(" ")
    }

    #[test]
    fn a_word_that_changes_starts_waiting_again_and_so_do_those_after_it() {
        let before = heard("I think we shut", &[0.4, 0.3, 0.2, 0.1]);
        let now = candidates(&words("I Think, he should go"), &before, 0.1);
        let secs: Vec<f64> = now.iter().map(|word| word.unchanged_secs).collect();
        assert_eq!(secs, [0.5, 0.4, 0.0, 0.0, 0.0]);
        assert_eq!(now[1].word, "Think,");
    }

    #[test]
    fn only_loud_sound_opens_the_gate_and_it_closes_slowly() {
        let (loud, faint) = ([0.1; 1600], [0.01; 1600]);
        let mut gate = Gate::default();
        assert!((0..9).all(|_| gate.open(&[0.0; 1600])), "all goes at first");
        gate.least = least(0.5);
        assert!(![(); 4].map(|()| gate.open(&faint))[3]);
        assert!(gate.open(&loud));
        let after = [(); 5].map(|()| gate.open(&faint));
        assert_eq!(after, [true, true, true, false, false]);
    }

    #[test]
    fn less_sensitive_needs_louder_sound() {
        assert_eq!(least(1.0), 0.0);
        let all = [0.99, 0.75, 0.5, 0.25, 0.0].map(least);
        assert!(
            all.is_sorted() && all[0] < 0.004 && all[4] < 0.13,
            "{all:?}"
        );
    }

    #[test]
    fn only_words_that_have_stayed_for_a_while() {
        let now = "I think we should";
        assert_eq!(ready(now, &[0.5, 0.3, 0.2, 0.0], false), "I think");
        assert_eq!(
            ready(now, &[0.2, 0.3, 0.3, 0.3], false),
            "",
            "the first has not"
        );
        assert_eq!(ready(now, &[0.0; 4], false), "");
        assert_eq!(ready("", &[], true), "");
    }

    #[test]
    fn the_last_word_waits_for_the_next_or_until_you_go_quiet() {
        let now = "go left now";
        assert_eq!(ready(now, &[0.5; 3], false), "go left");
        assert_eq!(ready(now, &[0.5; 3], true), now);
        assert_eq!(
            ready(now, &[0.5, 0.5, 0.3], true),
            "go left",
            "half a word, perhaps"
        );
    }

    #[test]
    fn a_word_waits_for_the_one_it_belongs_with() {
        let old = [1.0; 5];
        assert_eq!(ready("come at 7:30 p.m.", &old[..4], false), "come at");
        assert_eq!(
            ready("come at 7:30 p.m. today", &old, false),
            "come at 7:30 p.m."
        );
        assert_eq!(
            ready("come at 7:30", &old[..3], true),
            "come at",
            "more may follow a number"
        );
        assert_eq!(
            ready("it made $5 million last", &old, false),
            "it made $5 million"
        );
        assert_eq!(ready("I have read", &old[..3], false), "I");
        assert_eq!(ready("I have read", &old[..3], true), "I have read");
        assert_eq!(ready("I never use it now", &old, false), "I never use it");
    }

    #[test]
    fn quiet_is_much_fainter_than_your_words() {
        let mut sound = vec![0.1; MIC_RATE];
        assert!(!quiet(&sound));
        sound.extend(vec![0.001; MIC_RATE / 5]);
        assert!(quiet(&sound));
        sound.extend(vec![0.1; MIC_RATE / 10]);
        assert!(!quiet(&sound), "talking again");
        assert!(!quiet(&[]));
    }

    #[test]
    fn the_voice_is_told_what_follows_without_the_mark_that_says_nothing() {
        assert_eq!(look_ahead(&heard("so wait for me.", &[])), "so wait for");
        assert_eq!(look_ahead(&heard("wall, so wait.", &[])), "wall, so wait");
        assert_eq!(look_ahead(&heard("um, wait.", &[])), "wait");
        assert_eq!(look_ahead(&[]), "");
    }

    #[test]
    fn finds_its_place_when_earlier_words_change() {
        assert_eq!(
            resume_point(
                &words("well I do not wish to see"),
                &words("Well I don't wish")
            ),
            5
        );
        assert_eq!(
            resume_point(
                &words("oh well I don't wish to see"),
                &words("Well I don't wish")
            ),
            5
        );
        assert_eq!(resume_point(&words("one two three"), &words("one two")), 2);
        assert_eq!(resume_point(&[], &words("one two")), 0);
        assert_eq!(resume_point(&words("one two"), &[]), 0);
    }

    #[test]
    fn finds_its_place_when_the_last_word_said_changes() {
        let left = |now: &str, said: &str| {
            let now = words(now);
            now[resume_point(&now, &words(said))..].join(" ")
        };
        assert_eq!(left("I do not want to go", "I don't"), "want to go");
        assert_eq!(left("I don't want to go", "I do not"), "want to go");
        assert_eq!(
            left("we were going to win this", "we were gonna"),
            "win this"
        );
        assert_eq!(left("every day people say it", "everyday people"), "say it");
        assert_eq!(left("I think there now", "I think here"), "now");
        assert_eq!(left("a big dog ran", "a big cat"), "ran");
        assert_eq!(left("I think we should", "I I think"), "we should");
        assert_eq!(left("no no no no", "no no"), "no no");
        let now = "I was going to call you yesterday, but my phone died on the way home, and by the time I had charged it";
        let said = "I was going to call you yesterday but my phone died on the way home. and by the time I was in the call";
        let again = left(now, said);
        assert!(again.split(' ').count() < 6, "says it all again: {again}");
        let now = "it costs five pounds and twenty pence but he paid ten euros for it";
        assert_eq!(left(now, "it costs £5.20 but he paid 10 euros"), "for it");
    }
}
