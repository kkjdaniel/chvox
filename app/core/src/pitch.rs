use crate::engine::{CHUNK, MIC_RATE, RATE, loudest};
use crate::melody::{Melody, PER_CHUNK};
use sherpa_onnx::LinearResampler;

/// The most half tones up or down. Past this, the voice gets short words wrong.
pub const MOST: i8 = 5;
const PART: usize = RATE / 25;
const STEP: usize = PART / 2;
const REACH: usize = RATE / 80;

/// The same recording, this many half tones higher, or lower if below 0. It takes just as long.
pub fn shifted(sound: &[f32], half_tones: i8) -> Vec<f32> {
    let times = 2f64.powf(f64::from(half_tones) / 12.0);
    // The resampler is slow to set up for rates that have little in common.
    let rate = (RATE as f64 * times / 100.0).round() as i32 * 100;
    let resampler = LinearResampler::create(rate, RATE as i32).filter(|_| half_tones != 0);
    let Some(resampler) = resampler else {
        return sound.to_vec();
    };
    let slower = stretched(sound, f64::from(rate) / RATE as f64);
    let mut shifted = resampler.resample(&slower, true);
    shifted.resize(sound.len(), 0.0);
    shifted
}

fn stretched(sound: &[f32], times: f64) -> Vec<f32> {
    let length = (sound.len() as f64 * times) as usize;
    let mut out = vec![0.0; length + PART];
    let mut padded = sound.to_vec();
    padded.resize(sound.len() + PART * 2 + REACH, 0.0);
    let mut follows = 0;
    for to in (0..length).step_by(STEP) {
        let near = (to as f64 / times) as usize;
        let from = match to {
            0 => 0,
            _ => alike(&padded, near, &padded[follows..follows + PART], REACH),
        };
        for (i, v) in padded[from..from + PART].iter().enumerate() {
            let share = (std::f32::consts::PI * i as f32 / PART as f32).sin();
            out[to + i] += v * share * share;
        }
        follows = from + STEP;
    }
    out.truncate(length);
    out
}

/// The same recording with its melody this many half tones higher, or lower if below 0, in a voice that is as big as
/// before. That is what Storyteller does, while `shifted` makes the whole voice smaller or bigger.
pub fn sung(sound: &[f32], half_tones: i8) -> Vec<f32> {
    if half_tones == 0 {
        return sound.to_vec();
    }
    let times = 2f32.powf(f32::from(half_tones) / 12.0);
    let melody = melody(sound);
    let pitch = |at: usize| melody.get(at / MOMENT).copied().unwrap_or(0.0);
    let waves = waves(sound, pitch);
    let mut out = vec![0.0; sound.len()];
    let (mut to, mut nearest) = (0.0, 0);
    while (to as usize) < sound.len() {
        let away = |wave: &(usize, usize)| wave.0.abs_diff(to as usize);
        while nearest + 1 < waves.len() && away(&waves[nearest + 1]) <= away(&waves[nearest]) {
            nearest += 1;
        }
        let Some(&(middle, length)) = waves.get(nearest) else {
            break;
        };
        // More waves in the same time are louder, too.
        let (closer, gain) = match pitch(middle) > 0.0 {
            true => (times, times.sqrt().recip()),
            false => (1.0, 1.0),
        };
        for i in 0..length * 2 {
            let from = (middle + i)
                .checked_sub(length)
                .and_then(|at| sound.get(at));
            let into = (to as usize + i).checked_sub(length);
            if let (Some(v), Some(into)) = (from, into.and_then(|at| out.get_mut(at))) {
                let share = (std::f32::consts::FRAC_PI_2 * i as f32 / length as f32).sin();
                *into += v * share * share * gain;
            }
        }
        to += length as f32 / closer;
    }
    out
}

/// Samples from one moment of a melody to the next.
const MOMENT: usize = CHUNK * RATE / MIC_RATE / PER_CHUNK;
const UNVOICED: usize = RATE / 100;

fn melody(sound: &[f32]) -> Vec<f32> {
    let Some(resampler) = LinearResampler::create(RATE as i32, MIC_RATE as i32) else {
        return vec![];
    };
    let mut heard = resampler.resample(sound, true);
    let chunks = heard.len().div_ceil(CHUNK);
    heard.resize(chunks * CHUNK, 0.0);
    let mut melody = Melody::new(chunks * PER_CHUNK);
    melody.hear(&heard, chunks);
    melody.pitch(loudest(&heard))
}

/// The middle of every wave of a voice, and how long that wave is. Where there is no voice, as in an "s", they are just
/// pieces.
fn waves(sound: &[f32], pitch: impl Fn(usize) -> f32) -> Vec<(usize, usize)> {
    let length = |at: usize| match pitch(at) {
        0.0 => UNVOICED,
        pitch => (RATE as f32 / pitch) as usize,
    };
    let (mut at, mut voiced, mut waves) = (0, false, vec![]);
    while at < sound.len() {
        let (size, was) = (length(at), voiced);
        voiced = pitch(at) > 0.0;
        if voiced && !was {
            let wave = at..(at + size).min(sound.len());
            let peak = wave.max_by(|a, b| sound[*a].abs().total_cmp(&sound[*b].abs()));
            at = peak.unwrap_or(at);
        }
        waves.push((at, size));
        let around = at
            .checked_sub(size / 2)
            .and_then(|from| Some((from, sound.get(from..from + size)?)));
        at = match around.filter(|_| voiced) {
            Some((from, wave)) => alike(sound, from + size, wave, size / 5) + size / 2,
            None => at + size,
        };
    }
    waves
}

fn alike(sound: &[f32], near: usize, wanted: &[f32], reach: usize) -> usize {
    let mut best = (0.0, near);
    for from in near.saturating_sub(reach)..=near + reach {
        let Some(part) = sound.get(from..from + wanted.len()) else {
            break;
        };
        let (mut same, mut power) = (0.0, 1e-6);
        for (a, b) in part.iter().zip(wanted).step_by(4) {
            same += a * b;
            power += a * a;
        }
        let score = same / power.sqrt();
        if score > best.0 {
            best = (score, from);
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{loudest, loudness};
    use rustfft::{FftPlanner, num_complex::Complex};

    fn hum(pitch: f32) -> Vec<f32> {
        let voice = |i: usize| {
            let turn = std::f32::consts::TAU * pitch * i as f32 / RATE as f32;
            (turn.sin() + (turn * 2.0).sin() * 0.5 + (turn * 3.0).sin() * 0.3) * 0.2
        };
        let on = |i: usize| i % (RATE / 2) < RATE * 2 / 5;
        (0..RATE * 4)
            .map(|i| if on(i) { voice(i) } else { 0.0 })
            .collect()
    }

    fn ah(pitch: f32) -> Vec<f32> {
        let wave = RATE as f32 / pitch;
        let ring =
            |i: f32| (-i / 90.0).exp() * (i * std::f32::consts::TAU * 800.0 / RATE as f32).sin();
        (0..RATE * 2)
            .map(|i| {
                (0..4)
                    .map(|n| ring(i as f32 % wave + n as f32 * wave))
                    .sum::<f32>()
                    * 0.3
            })
            .collect()
    }

    fn brightness(sound: &[f32]) -> f32 {
        let part = &sound[RATE / 2..RATE * 3 / 2];
        let mut all: Vec<Complex<f32>> = part.iter().map(|v| Complex::new(*v, 0.0)).collect();
        FftPlanner::new()
            .plan_fft_forward(all.len())
            .process(&mut all);
        let powers = all[..RATE / 2].iter().map(Complex::norm_sqr);
        let (mut sum, mut power) = (0.0, 0.0);
        for (i, p) in powers.enumerate() {
            (sum, power) = (sum + i as f32 * p, power + p);
        }
        sum / power
    }

    #[test]
    fn a_voice_that_sings_higher_stays_as_big() {
        for usual in [100.0, 200.0] {
            let sound = ah(usual);
            for half_tones in [-MOST, -2, 3, MOST] {
                let times = 2f32.powf(f32::from(half_tones) / 12.0);
                let sung = sung(&sound, half_tones);
                let now = pitch(&sung) / usual / times;
                assert!((now - 1.0).abs() < 0.03, "{usual} {half_tones}: {now}");
                let same = brightness(&sung) / brightness(&sound);
                assert!((same - 1.0).abs() < 0.08, "{usual} {half_tones}: {same}");
                let other = brightness(&shifted(&sound, half_tones)) / brightness(&sound);
                assert!((other / times - 1.0).abs() < 0.08, "{other}");
            }
        }
    }

    fn pitch(sound: &[f32]) -> f32 {
        let part = &sound[RATE * 21 / 20..RATE * 27 / 20];
        let alike = |lag: usize| -> f32 {
            let pairs = part.iter().zip(&part[lag..]);
            pairs.map(|(a, b)| a * b).sum::<f32>() / (part.len() - lag) as f32
        };
        let lags = RATE / 500..RATE / 50;
        let most = lags.clone().map(alike).fold(0.0, f32::max);
        let mut close = lags.filter(|lag| alike(*lag) > most * 0.98);
        RATE as f32 / close.next().unwrap() as f32
    }

    #[test]
    fn a_voice_gets_higher_or_lower_and_takes_as_long() {
        for usual in [90.0, 210.0] {
            let sound = hum(usual);
            let ways = [shifted, sung]
                .into_iter()
                .flat_map(|way| [-MOST, -3, 2, MOST].map(|n| (way, n)));
            for (way, half_tones) in ways {
                let shifted = way(&sound, half_tones);
                assert_eq!(shifted.len(), sound.len());
                let wanted = usual * 2f32.powf(f32::from(half_tones) / 12.0);
                let now = pitch(&shifted);
                assert!((now / wanted - 1.0).abs() < 0.03, "{now} and not {wanted}");
                let as_loud = loudness(&shifted) / loudness(&sound);
                assert!((0.9..1.1).contains(&as_loud), "{as_loud}");
                for pause in 0..8 {
                    let middle = RATE * 9 / 20 + pause * RATE / 2;
                    let quiet = loudest(&shifted[middle - RATE / 100..middle + RATE / 100]);
                    assert!(quiet < 0.03, "{quiet} in a pause, {half_tones}");
                }
            }
        }
    }

    #[test]
    fn the_usual_pitch_changes_nothing_and_silence_stays_silent() {
        let sound = hum(120.0);
        for way in [shifted, sung] {
            assert_eq!(way(&sound, 0), sound);
            assert_eq!(way(&vec![0.0; RATE], 5), vec![0.0; RATE]);
            assert_eq!(way(&[], 5), Vec::<f32>::new());
        }
    }
}
