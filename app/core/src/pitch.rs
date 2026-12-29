//! Makes a recording sound as if someone bigger or smaller had made it. The voice copies that, so changing its pitch
//! never holds up what it says.
use crate::engine::RATE;
use sherpa_onnx::LinearResampler;

/// The most half tones up or down. Past this, the voice gets short words wrong.
pub const MOST: i8 = 5;
const PART: usize = RATE / 25;
const STEP: usize = PART / 2;
/// How far a part may be moved to fit the one before. A deep voice repeats itself within this.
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

/// Says the same at the same pitch, but takes this many times as long.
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
            _ => alike(&padded, near, &padded[follows..follows + PART]),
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

/// Where close to `near` it sounds most like `wanted`.
fn alike(sound: &[f32], near: usize, wanted: &[f32]) -> usize {
    let mut best = (0.0, near);
    for from in near.saturating_sub(REACH)..=near + REACH {
        let Some(part) = sound.get(from..from + PART) else {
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

    /// Something like a voice: a hum with overtones, which stops for a moment twice a second.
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

    /// The pitch between two pauses.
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
            for half_tones in [-MOST, -3, 2, MOST] {
                let shifted = shifted(&sound, half_tones);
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
        assert_eq!(shifted(&sound, 0), sound);
        assert_eq!(shifted(&vec![0.0; RATE], 5), vec![0.0; RATE]);
        assert_eq!(shifted(&[], 5), Vec::<f32>::new());
    }
}
