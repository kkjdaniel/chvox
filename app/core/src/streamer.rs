//! Decides what to say next from microphone chunks, while you are still talking.
//!
//! What you have said so far is recognised again several times a second. Words are spoken once
//! two passes in a row agree, because the newest words often change as more sound arrives.
//!
//! The settings were tuned with examples/bench.rs and approved by ear. Measure before changing.
use crate::engine::{Engine, LOUDNESS, MIC_RATE, loudness};
use crate::words::{is_sound, joins, opens, plain};
use std::sync::Arc;

/// Seconds of new sound between passes.
const EVERY: f64 = 0.15;
/// Seconds between you starting to talk and the voice starting.
const HOLD: f64 = 0.4;
/// Fewest words to break after at a natural pause.
const PIECE: usize = 3;
/// Speak this many even without a natural pause.
const BIG: usize = 7;
/// Accept this few if the listener is about to hear a gap.
const HURRY_PIECE: usize = 2;
/// Seconds of sound after which finished words are dropped.
const LONG: f64 = 4.0;
/// Already spoken words kept, so the next ones are still understood.
const CONTEXT: usize = 6;
/// Seconds of speech left to play that counts as "about to".
const LOW: f64 = 1.0;
/// With less than this left, even one word is better than a gap.
const DRY: f64 = 0.3;

/// A few words to say next.
#[derive(Clone, Debug, Default)]
pub struct Piece {
    pub text: String,
    /// Last piece of what you were saying.
    pub ended: bool,
    /// How loud to say it, to match how you said it.
    pub loudness: f32,
    /// Your own laugh or murmur, played instead of the text.
    pub sound: Option<Vec<f32>>,
}

pub struct Streamer {
    engine: Arc<Engine>,
    /// Sound from just before speech is noticed.
    before: Vec<f32>,
    pub talking: bool,
    audio: Vec<f32>,
    /// Samples since the last pass.
    fresh: usize,
    /// Samples since you started talking.
    length: usize,
    /// Samples since the last piece, and how loud that was.
    unspoken: usize,
    loudness: Option<f32>,
    last: Vec<String>,
    said: Vec<String>,
}

fn seconds(samples: usize) -> f64 {
    samples as f64 / MIC_RATE as f64
}

impl Streamer {
    pub fn new(engine: Arc<Engine>) -> Self {
        Self {
            engine,
            before: vec![],
            talking: false,
            audio: vec![],
            fresh: 0,
            length: 0,
            unspoken: 0,
            loudness: None,
            last: vec![],
            said: vec![],
        }
    }

    /// Returns a piece when there is something to say.
    ///
    /// `queued`: seconds of speech still waiting to be played.
    /// `behind`: more microphone sound is already waiting, so skip optional work.
    pub fn feed(&mut self, chunk: &[f32], queued: f64, behind: bool) -> Option<Piece> {
        let was = self.talking;
        self.talking = self.engine.talking(chunk);
        if self.talking && !was {
            self.audio = self.before.clone();
            (self.fresh, self.length, self.unspoken) = (0, 0, 0);
            self.last.clear();
            self.said.clear();
        }
        self.before.extend_from_slice(chunk);
        self.before
            .drain(..self.before.len().saturating_sub(MIC_RATE / 2));
        let ended = was && !self.talking;
        if !self.talking && !ended {
            return None;
        }
        self.audio.extend_from_slice(chunk);
        self.fresh += chunk.len();
        self.length += chunk.len();
        self.unspoken += chunk.len();
        if !ended && (behind || seconds(self.fresh) < EVERY) {
            return None;
        }
        self.next_piece(ended, queued)
    }

    /// Finish off whatever you were in the middle of saying, and start afresh. Only words are said: a
    /// sound cut short by pausing may be the start of something that others were not meant to hear.
    pub fn flush(&mut self, queued: f64) -> Option<Piece> {
        let was = std::mem::take(&mut self.talking);
        self.engine.reset();
        self.before.clear();
        if was {
            self.next_piece(true, queued)
                .filter(|piece| piece.sound.is_none())
        } else {
            None
        }
    }

    fn next_piece(&mut self, ended: bool, queued: f64) -> Option<Piece> {
        self.fresh = 0;
        let (now, starts) = self.engine.recognise(&self.audio);
        let resume = resume_point(&now, &self.said);
        let mut ready = now[resume..].to_vec();
        if !ended {
            let wait = if self.said.is_empty() {
                HOLD - seconds(self.length)
            } else {
                0.0
            };
            let count = settled(
                &now,
                resume,
                &self.last,
                !self.said.is_empty(),
                queued.max(wait),
            );
            self.last = now.clone();
            ready.truncate(count);
            if ready.is_empty() {
                return None;
            }
        }
        if self.said.iter().chain(&ready).all(|w| is_sound(w)) {
            if !ended {
                return None; // may be a laugh or "mm-hmm": wait and see
            }
            let sound = self.engine.own_sound(&self.audio);
            let text = if now.is_empty() {
                "your own sound".to_string()
            } else {
                now.join(" ")
            };
            return (!sound.is_empty()).then(|| Piece {
                text: format!("[{text}]"),
                ended: true,
                sound: Some(sound),
                ..Default::default()
            });
        }
        self.said.extend_from_slice(&ready);
        if !ended {
            self.forget(&starts, resume + ready.len());
        }
        let spoken: Vec<&str> = ready
            .iter()
            .filter(|w| !is_sound(w))
            .map(String::as_str)
            .collect();
        if spoken.is_empty() {
            return None;
        }
        Some(Piece {
            text: spoken.join(" "),
            ended,
            loudness: self.listen_to_loudness(),
            sound: None,
        })
    }

    /// How loud you were for the words about to be said, eased so that pieces do not jump.
    fn listen_to_loudness(&mut self) -> f32 {
        let recent = self.unspoken.max(MIC_RATE / 2).min(self.audio.len());
        self.unspoken = 0;
        let now = loudness(&self.audio[self.audio.len() - recent..]);
        let now = now.clamp(*LOUDNESS.start(), *LOUDNESS.end());
        let eased = self.loudness.map_or(now, |before| (before * now).sqrt());
        self.loudness = Some(eased);
        eased
    }

    /// Drop sound that has been dealt with, so long sentences stay as quick as short ones.
    fn forget(&mut self, starts: &[f32], spoken: usize) {
        let cut = spoken.saturating_sub(CONTEXT);
        if seconds(self.audio.len()) < LONG || cut == 0 || cut >= starts.len() {
            return;
        }
        let from = ((f64::from(starts[cut]) - 0.1) * MIC_RATE as f64).max(0.0) as usize;
        self.audio.drain(..from.min(self.audio.len()));
        self.said.drain(..self.said.len().saturating_sub(CONTEXT));
        self.last.drain(..cut.min(self.last.len()));
    }
}

/// How many words after `resume` are safe to speak already, cut at a natural place; may be none.
fn settled(now: &[String], resume: usize, last: &[String], started: bool, queued: f64) -> usize {
    let agreed = now
        .iter()
        .zip(last)
        .take_while(|(a, b)| plain(a) == plain(b))
        .count();
    let ready = &now[resume..];
    let count = agreed
        .min(now.len().saturating_sub(1))
        .saturating_sub(resume);
    let dry = started && queued < DRY; // never open with a lone word: a gap would follow it
    let fewest = if dry { 1 } else { PIECE };
    for end in (fewest..=count).rev() {
        let word = &ready[end - 1];
        if word.ends_with(['.', '?', '!', ',']) || opens(&ready[end]) && !joins(word) {
            return end;
        }
    }
    let end = ready[..count]
        .iter()
        .rposition(|w| !joins(w))
        .map_or(0, |i| i + 1);
    let least = if dry {
        1
    } else if queued < LOW {
        HURRY_PIECE
    } else {
        BIG
    };
    if end >= least { end } else { 0 }
}

/// Where in the latest transcript the already spoken words end.
fn resume_point(now: &[String], said: &[String]) -> usize {
    if said.is_empty() {
        return 0;
    }
    let words: Vec<String> = now.iter().map(|w| plain(w)).collect();
    let tail: Vec<String> = said[said.len().saturating_sub(4)..]
        .iter()
        .map(|w| plain(w))
        .collect();
    let expected = said.len();
    let score = |end: usize| {
        let same = words[..end]
            .iter()
            .rev()
            .zip(tail.iter().rev())
            .filter(|(a, b)| a == b)
            .count();
        same as f64 - 0.1 * end.abs_diff(expected) as f64
    };
    let (from, to) = (
        now.len().min(expected).saturating_sub(3),
        now.len().min(expected + 3),
    );
    // The earliest of equally good places, as max_by would give the last.
    (from..=to).fold(
        from,
        |best, end| if score(end) > score(best) { end } else { best },
    )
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

    fn ready(now: &str, last: &str, resume: usize, queued: f64) -> String {
        let now = words(now);
        let count = settled(&now, resume, &words(last), resume > 0, queued);
        now[resume..resume + count].join(" ")
    }

    #[test]
    fn only_words_two_passes_agree_on() {
        assert_eq!(ready("I think we should", "I think we", 0, 0.5), "I think");
        assert_eq!(ready("I think we should", "", 0, 0.5), "");
    }

    #[test]
    fn breaks_at_punctuation_and_before_new_thoughts() {
        let now = "wait over there, my friend is coming now";
        assert_eq!(ready(now, now, 0, 2.0), "wait over there,");
        let now = "my phone died because I left it on";
        assert_eq!(ready(now, now, 0, 2.0), "my phone died");
    }

    #[test]
    fn one_word_only_when_running_dry_and_never_first() {
        assert_eq!(
            ready("on the way home and by", "on the way home and by", 3, 0.1),
            "home"
        );
        assert_eq!(
            ready("on the way home and by", "on the way home and by", 3, 0.5),
            ""
        );
        assert_eq!(ready("home and by", "home and by", 0, 0.1), "");
    }

    #[test]
    fn finds_its_place_when_earlier_words_change() {
        assert_eq!(
            resume_point(
                &words("well I do not wish to see"),
                &words("Well I don't wish")
            ),
            4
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
    }
}
