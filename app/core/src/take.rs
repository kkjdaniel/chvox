use crate::clip::LENGTH;
use crate::engine::{RATE, loudest};
use crate::recording::{Block, Evened};
use crate::session::Live;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, channel};

/// Seconds of sound that a voice uses. More than that gives it a choice.
pub const ENOUGH: f32 = LENGTH as f32 / RATE as f32;
/// The speech detector takes a moment to notice you, so this much from before that is kept too.
const LEAD: usize = RATE / 2;

/// A recording of you, to make a voice from. It begins once you talk, and is only kept in memory. Dropping it ends it, and
/// until then nobody hears anything you say.
pub struct Take {
    live: Arc<Live>,
    blocks: Receiver<Block>,
    evened: Evened,
    sound: Vec<f32>,
    begun: Option<usize>,
}

impl Take {
    pub fn start(live: Arc<Live>) -> Self {
        let (to, blocks) = channel();
        live.begun.store(false, Relaxed);
        live.taking.store(true, Relaxed);
        live.taken.open(0, to);
        Self {
            live,
            blocks,
            evened: Evened::to(RATE),
            sound: vec![],
            begun: None,
        }
    }

    pub fn is_from(&self, live: &Arc<Live>) -> bool {
        Arc::ptr_eq(&self.live, live)
    }

    /// Takes in what was said since the last time, and tells how loud that was.
    pub fn catch_up(&mut self) -> f32 {
        let before = self.sound.len();
        for block in self.blocks.try_iter() {
            self.sound.extend(self.evened.even(block.rate, block.sound));
        }
        let level = loudest(&self.sound[before..]);
        if self.begun.is_none() {
            let old = self.sound.len().saturating_sub(LEAD);
            self.sound.drain(..old);
            let begun = self.live.begun.load(Relaxed);
            self.begun = begun.then_some(self.sound.len());
        }
        level
    }

    pub fn begun(&self) -> bool {
        self.begun.is_some()
    }

    /// Seconds since you began to talk.
    pub fn seconds(&self) -> f32 {
        let begun = self.begun.unwrap_or(self.sound.len());
        (self.sound.len() - begun) as f32 / RATE as f32
    }

    pub fn finish(mut self) -> Vec<f32> {
        self.catch_up();
        std::mem::take(&mut self.sound)
    }
}

impl Drop for Take {
    fn drop(&mut self) {
        self.live.taken.close();
        self.live.taking.store(false, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: usize, seconds: f32) -> Vec<f32> {
        let at = |i: usize| (std::f32::consts::TAU * 440.0 * i as f32 / rate as f32).sin() * 0.5;
        (0..(rate as f32 * seconds) as usize).map(at).collect()
    }

    /// A recording under way, by someone who has just begun to talk.
    fn begun(live: &Arc<Live>) -> Take {
        let mut take = Take::start(live.clone());
        live.taken.pass(RATE, std::iter::repeat_n(0.0, LEAD));
        live.begun.store(true, Relaxed);
        take.catch_up();
        assert_eq!((take.begun(), take.seconds()), (true, 0.0));
        take
    }

    fn say(live: &Live, rate: usize, seconds: f32) {
        for part in tone(rate, seconds).chunks(rate / 100) {
            live.taken.pass(rate, part.iter().copied());
        }
    }

    fn is_tone(sound: &[f32]) -> bool {
        let rises = sound.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0);
        let pitch = rises.count() as f32 * RATE as f32 / sound.len() as f32;
        (pitch - 440.0).abs() < 10.0 && (loudest(sound) - 0.5).abs() < 0.02
    }

    #[test]
    fn what_you_say_is_kept_at_any_rate() {
        for rate in [16_000, 24_000, 44_100, 48_000] {
            let live = Arc::new(Live::default());
            let mut take = begun(&live);
            assert_eq!(take.catch_up(), 0.0);
            say(&live, rate, 2.0);
            assert!(take.catch_up() > 0.45, "{rate}");
            assert!((take.seconds() - 2.0).abs() < 0.02, "{rate}");
            let sound = take.finish();
            assert!(
                is_tone(&sound[LEAD + RATE / 10..LEAD + RATE * 19 / 10]),
                "{rate}"
            );
        }
    }

    #[test]
    fn another_microphone_halfway_changes_nothing() {
        let live = Arc::new(Live::default());
        let mut take = begun(&live);
        say(&live, 48_000, 1.0);
        say(&live, 16_000, 1.0);
        take.catch_up();
        say(&live, 44_100, 1.0);
        let sound = take.finish().split_off(LEAD);
        assert!(
            sound.len().abs_diff(RATE * 3) < RATE / 25,
            "{}",
            sound.len()
        );
        for second in 0..3 {
            let from = RATE * second + RATE / 10;
            assert!(is_tone(&sound[from..from + RATE * 8 / 10]), "{second}");
        }
    }

    #[test]
    fn it_begins_once_you_talk_and_keeps_the_first_word() {
        let live = Arc::new(Live::default());
        drop(begun(&live));
        live.talking.store(true, Relaxed);
        let mut take = Take::start(live.clone());
        for _ in 0..40 {
            live.taken.pass(48_000, std::iter::repeat_n(0.0, 4800));
            take.catch_up();
        }
        let waits = (take.begun(), take.seconds()) == (false, 0.0);
        assert!(waits, "what you said before does not count");
        say(&live, 48_000, 0.2);
        assert!(take.catch_up() > 0.45, "you see that it hears you");
        live.begun.store(true, Relaxed);
        say(&live, 48_000, 0.1);
        take.catch_up();
        assert!(take.begun() && take.seconds() == 0.0);
        live.taken.pass(48_000, std::iter::repeat_n(0.0, 48_000));
        take.catch_up();
        assert!((take.seconds() - 1.0).abs() < 0.02, "a pause counts");
        let sound = take.finish();
        assert!(sound.len().abs_diff(LEAD + RATE) < RATE / 50);
        assert_eq!(loudest(&sound[..RATE / 10]), 0.0);
        assert!(is_tone(&sound[LEAD - RATE * 28 / 100..LEAD - RATE / 100]));
    }

    #[test]
    fn nobody_hears_you_until_it_ends() {
        let live = Arc::new(Live::default());
        let take = Take::start(live.clone());
        assert!(live.taking.load(Relaxed) && take.is_from(&live));
        assert!(!take.is_from(&Arc::default()));
        drop(take);
        assert!(!live.taking.load(Relaxed));
        say(&live, 48_000, 0.1);
        let mut take = Take::start(live);
        assert_eq!((take.catch_up(), take.seconds()), (0.0, 0.0));
    }
}
