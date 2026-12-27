use crate::engine::{Engine, LOUDNESS, MIC_RATE, loudness};
use crate::words::{is_sound, joined, plain};
use std::sync::Arc;
use std::time::Instant;

/// The most seconds of new sound between two goes at recognising it.
const EVERY: f64 = 0.15;
const LONG: f64 = 4.0;
const CONTEXT: usize = 6;
const FADE: f64 = 0.3;

const LEAD: f64 = 0.2;

#[derive(Clone, Debug, Default)]
pub struct Piece {
    pub text: String,
    pub ended: bool,
    pub loudness: f32,
    /// Your own laugh or murmur, played instead of the text.
    pub sound: Option<Vec<f32>>,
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
    last: Vec<String>,
    said: Vec<String>,
}

fn seconds(samples: usize) -> f64 {
    samples as f64 / MIC_RATE as f64
}

impl Streamer {
    pub fn new(engine: Arc<Engine>) -> Self {
        Self {
            every: engine.every,
            engine,
            gate: Gate::default(),
            before: vec![],
            talking: false,
            heard: false,
            audio: vec![],
            fresh: 0,
            unspoken: 0,
            loudness: None,
            last: vec![],
            said: vec![],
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
            (self.fresh, self.unspoken) = (0, 0);
            self.last.clear();
            self.said.clear();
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

    /// Finish off whatever you were in the middle of saying, and start afresh. Only words are said: when
    /// pausing cuts a sound short, others hear the rest of it from you.
    pub fn flush(&mut self) -> Option<Piece> {
        let was = std::mem::take(&mut self.talking);
        self.engine.reset();
        self.heard = false;
        self.before.clear();
        if was {
            self.next_piece(true).filter(|piece| piece.sound.is_none())
        } else {
            None
        }
    }

    fn next_piece(&mut self, ended: bool) -> Option<Piece> {
        self.fresh = 0;
        let start = Instant::now();
        let (now, starts) = self.engine.recognise(&self.audio);
        // Leaves a slow computer time for other things.
        self.every = (1.5 * start.elapsed().as_secs_f64()).clamp(self.engine.every, EVERY);
        let resume = resume_point(&now, &self.said);
        let mut ready = now[resume..].to_vec();
        if !ended {
            let count = settled(&now, resume, &self.last);
            self.last = now.clone();
            ready.truncate(count);
            if ready.is_empty() {
                return None;
            }
        }
        if self.said.iter().chain(&ready).all(|w| is_sound(w)) {
            if !ended {
                return None;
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
        self.last.drain(..cut.min(self.last.len()));
    }
}

/// How many words after `resume` are certain, so that the voice can have them: those that two goes agree on.
/// Not the last one, which may be half a word, and none that belong with the word after them.
fn settled(now: &[String], resume: usize, last: &[String]) -> usize {
    let agreed = now
        .iter()
        .zip(last)
        .take_while(|(a, b)| plain(a) == plain(b))
        .count();
    let certain = agreed.min(now.len().saturating_sub(1)).max(resume);
    let ends = (resume..certain).rev();
    ends.map(|i| (i, joined(&now[i], &now[i + 1])))
        .find(|(_, joined)| !joined)
        .map_or(0, |(i, _)| i + 1 - resume)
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
    // The earliest of equally good places.
    (0..=now.len()).fold(0, |best, end| {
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

    fn ready(now: &str, last: &str, resume: usize) -> String {
        let now = words(now);
        let count = settled(&now, resume, &words(last));
        now[resume..resume + count].join(" ")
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
    fn only_words_two_passes_agree_on() {
        assert_eq!(ready("I think we should", "I think we", 0), "I think");
        assert_eq!(ready("Wait there now", "Wait here now", 0), "Wait");
        assert_eq!(ready("I think we should", "", 0), "");
        assert_eq!(ready("I think we", "I think", 3), "", "all said already");
    }

    #[test]
    fn a_word_waits_for_the_one_it_belongs_with() {
        let now = "on the way home and by";
        assert_eq!(ready(now, now, 0), "on the way home");
        assert_eq!(ready("on the way", "on the way", 0), "");
        assert_eq!(ready(now, now, 3), "home");
        assert_eq!(ready("come at 7:30 p.m.", "come at 7:30 p.m.", 0), "come");
        let now = "come at 7:30 p.m. today";
        assert_eq!(ready(now, now, 0), "come at 7:30 p.m.");
        let now = "it made $5 million last";
        assert_eq!(ready(now, now, 0), "it made $5 million");
        assert_eq!(ready("I have read", "I have read", 0), "");
        assert_eq!(ready("I never use it now", "I never use", 0), "I never use");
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
        let now = "it costs five pounds and twenty pence but he paid ten euros for it";
        assert_eq!(left(now, "it costs £5.20 but he paid 10 euros"), "for it");
    }
}
