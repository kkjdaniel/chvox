//! How high a voice speaks, moment by moment. Starling has to be told, or it would make up a melody of its own.
//!
//! This is the autocorrelation method of Paul Boersma (1993), as in the phonetics program Praat, which Starling learnt
//! with. A voiced sound repeats itself: how soon tells its pitch. Often several answers fit nearly as well, such as an
//! octave lower. So all of them are kept, and the melody is the path through them that jumps the least.
use crate::engine::{CHUNK, MIC_RATE, loudest};
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use std::collections::VecDeque;
use std::sync::Arc;

/// Moments in one chunk of the microphone.
pub const PER_CHUNK: usize = 3;

const LOWEST: f32 = 65.0;
const HIGHEST: f32 = 400.0;
/// Half of the sound that is compared with itself, about three times the longest period.
const HALF: usize = 368;
const LONGEST: usize = MIC_RATE / LOWEST as usize;
const SIZE: usize = 2048;

const SILENT: f32 = 0.03;
const VOICED: f32 = 0.45;
/// These make a higher pitch, fewer jumps, and fewer switches between a pitch and none more likely.
const OCTAVE: f32 = 0.01;
const JUMP: f32 = 0.35 * STEP;
const SWITCH: f32 = 0.14 * STEP;
/// The last two are meant for a hundred moments a second.
const STEP: f32 = 0.01 * (MIC_RATE * PER_CHUNK) as f32 / CHUNK as f32;

/// What one moment could be.
#[derive(Clone, Default)]
struct Moment {
    peak: f32,
    /// Pitches in octaves (log2 of hertz), and how well each fits.
    fits: Vec<(f32, f32)>,
}

pub struct Melody {
    moments: VecDeque<Moment>,
    forward: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    /// How much like itself the window is, which the sound under it is not to blame for.
    fading: Vec<f32>,
}

impl Melody {
    /// Of so many moments, all silent so far.
    pub fn new(moments: usize) -> Self {
        let angle = |i: usize| (i + 1) as f32 / (2 * HALF + 1) as f32 * std::f32::consts::TAU;
        let mut melody = Self {
            moments: vec![Moment::default(); moments].into(),
            forward: FftPlanner::new().plan_fft_forward(SIZE),
            window: (0..2 * HALF).map(|i| 0.5 - 0.5 * angle(i).cos()).collect(),
            fading: vec![1.0; HALF],
        };
        melody.fading = melody.alike(&melody.window);
        melody
    }

    pub fn reset(&mut self) {
        self.moments.iter_mut().for_each(|m| *m = Moment::default());
    }

    /// `heard` is the sound of all the moments, of which the last `chunks` are new.
    pub fn hear(&mut self, heard: &[f32], chunks: usize) {
        let (count, new) = (self.moments.len(), chunks * PER_CHUNK);
        for _ in 0..new.min(count) {
            self.moments.pop_front();
            self.moments.push_back(Moment::default());
        }
        // The last ones could not be told before, as what follows them was missing.
        for i in count.saturating_sub(new + PER_CHUNK)..count {
            let middle = (i * CHUNK + PER_CHUNK / 2) / PER_CHUNK;
            if let Some(from) = middle.checked_sub(HALF)
                && middle + HALF <= heard.len()
            {
                self.moments[i] = self.look(&heard[from..middle + HALF]);
            }
        }
    }

    fn look(&self, sound: &[f32]) -> Moment {
        let near = &sound[HALF - LONGEST..HALF + LONGEST];
        let mean = near.iter().sum::<f32>() / near.len() as f32;
        let shaped = sound.iter().zip(&self.window);
        let shaped: Vec<f32> = shaped.map(|(v, w)| (v - mean) * w).collect();
        let half = LONGEST / 2 + 1;
        let peak = loudest(&shaped[HALF - half..HALF + half]);
        if peak == 0.0 {
            return Moment::default();
        }
        let mut alike = self.alike(&shaped);
        alike
            .iter_mut()
            .zip(&self.fading)
            .for_each(|(a, f)| *a /= f);
        let mut fits = vec![];
        for i in 2..=LONGEST {
            let (before, here, after) = (alike[i - 1], alike[i], alike[i + 1]);
            if here <= VOICED / 2.0 || here <= before || here < after {
                continue;
            }
            // The top of the curve through these three.
            let (slope, bend) = ((after - before) / 2.0, 2.0 * here - before - after);
            let pitch = MIC_RATE as f32 / (i as f32 + slope / bend);
            let fit = here + slope * slope / (2.0 * bend);
            if (LOWEST * 0.99..HIGHEST).contains(&pitch) {
                fits.push((pitch.log2(), if fit > 1.0 { 1.0 / fit } else { fit }));
            }
        }
        Moment { peak, fits }
    }

    /// How much a sound is like itself a little later, from 1 (the same) down, for each number of samples later.
    fn alike(&self, sound: &[f32]) -> Vec<f32> {
        let mut turning = vec![Complex::default(); SIZE];
        turning.iter_mut().zip(sound).for_each(|(t, v)| t.re = *v);
        self.forward.process(&mut turning);
        for t in &mut turning {
            *t = Complex::new(t.norm_sqr(), 0.0);
        }
        // Going back is the same as going forward here, as nothing but even waves is left.
        self.forward.process(&mut turning);
        let all = turning[0].re;
        turning[..HALF].iter().map(|t| t.re / all).collect()
    }

    /// The pitch at each moment in hertz, and 0 where there is none, as in an "s". `loudest` is the loudest sound in
    /// all of them.
    pub fn pitch(&self, loudest: f32) -> Vec<f32> {
        const NONE: f32 = 0.0;
        let floor = HIGHEST.log2();
        // For each moment, what it could be, how good the best path to there is, and where that came from.
        let mut paths: Vec<Vec<(f32, f32, usize)>> = Vec::with_capacity(self.moments.len());
        for moment in &self.moments {
            let quiet = moment.peak / loudest.max(f32::MIN_POSITIVE) / (SILENT / (1.0 + VOICED));
            let unvoiced = VOICED + (2.0 - quiet).max(0.0);
            let fits = moment.fits.iter();
            let fits = fits.map(|(pitch, fit)| (*pitch, fit - OCTAVE * (floor - pitch)));
            let choices = std::iter::once((NONE, unvoiced)).chain(fits);
            let step = choices.map(|(pitch, worth)| {
                let cost = |before: f32| match (before == NONE, pitch == NONE) {
                    (true, true) => 0.0,
                    (false, false) => JUMP * (before - pitch).abs(),
                    _ => SWITCH,
                };
                let before = paths.last().into_iter().flatten().enumerate();
                let before = before.map(|(from, (pitch, worth, _))| (worth - cost(*pitch), from));
                let best = before
                    .max_by(|a, b| a.0.total_cmp(&b.0))
                    .unwrap_or_default();
                (pitch, worth + best.0, best.1)
            });
            let step = step.collect();
            paths.push(step);
        }
        let end = paths.last().into_iter().flatten().enumerate();
        let mut at = end
            .max_by(|a, b| a.1.1.total_cmp(&b.1.1))
            .map_or(0, |(i, _)| i);
        let mut melody = vec![0.0; paths.len()];
        for (pitch, step) in melody.iter_mut().zip(&paths).rev() {
            let (octaves, _, from) = step[at];
            if octaves != NONE {
                *pitch = octaves.exp2();
            }
            at = from;
        }
        melody
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOMENTS: usize = 96;

    /// A buzz like that of a voice, with this pitch at each time in seconds.
    fn voice(pitch: impl Fn(f32) -> f32) -> Vec<f32> {
        let mut turn = 0.0;
        let sample = |i: usize| {
            turn += pitch(i as f32 / MIC_RATE as f32) / MIC_RATE as f32;
            let wave = |n: i32| (turn * n as f32 * std::f32::consts::TAU).sin() / n as f32;
            0.1 * (1..12).map(wave).sum::<f32>()
        };
        (0..MOMENTS / PER_CHUNK * CHUNK).map(sample).collect()
    }

    fn followed(sound: &[f32]) -> Vec<f32> {
        let mut melody = Melody::new(MOMENTS);
        melody.hear(sound, MOMENTS / PER_CHUNK);
        melody.pitch(loudest(sound))
    }

    #[test]
    fn follows_a_voice_that_rises() {
        let pitch = |time: f32| 100.0 + 120.0 * time;
        let found = followed(&voice(pitch));
        for (i, found) in found.iter().enumerate().take(MOMENTS - 3).skip(3) {
            let wanted = pitch(i as f32 * CHUNK as f32 / PER_CHUNK as f32 / MIC_RATE as f32);
            assert!((found / wanted - 1.0).abs() < 0.01, "{i}: {found} {wanted}");
        }
    }

    #[test]
    fn noise_and_silence_have_no_pitch() {
        let mut state = 1u32;
        let noise = |_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) as f32 / 65536.0 * 0.2 - 0.1
        };
        let noise: Vec<f32> = (0..MOMENTS / PER_CHUNK * CHUNK).map(noise).collect();
        let voiced = followed(&noise).iter().filter(|p| **p > 0.0).count();
        assert!(voiced < MOMENTS / 10, "{voiced}");
        assert_eq!(followed(&vec![0.0; noise.len()]), [0.0; MOMENTS]);
    }

    #[test]
    fn hearing_it_bit_by_bit_changes_nothing() {
        let sound = voice(|time| 180.0 + 40.0 * (time * 9.0).sin());
        let (mut melody, size) = (Melody::new(MOMENTS), sound.len());
        let mut heard = vec![0.0; size];
        for (i, chunks) in [2, 3, 8, 1].into_iter().cycle().enumerate() {
            let at = [0, 2, 5, 13][i % 4] + i / 4 * 14;
            let Some(new) = sound.get(at * CHUNK..(at + chunks) * CHUNK) else {
                melody.hear(&heard, 0);
                let shift = size - at * CHUNK;
                let (all, bits) = (followed(&sound), melody.pitch(loudest(&sound)));
                let shift = shift / CHUNK * PER_CHUNK;
                for i in 6..MOMENTS - shift - 6 {
                    let (all, bits) = (all[i], bits[i + shift]);
                    assert!((all - bits).abs() < 0.5, "{i}: {all} {bits}");
                }
                return;
            };
            heard.rotate_left(new.len());
            heard[size - new.len()..].copy_from_slice(new);
            melody.hear(&heard, chunks);
        }
    }
}
