use crate::models::{DETECTOR, Recogniser};
use sherpa_onnx::{
    OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig, SileroVadModelConfig,
    VadModelConfig, VoiceActivityDetector,
};
use std::path::Path;

/// Samples per second of the voice, and of everything that is played.
pub const RATE: usize = 24000;
/// Samples per second the recogniser and detector work with.
pub const MIC_RATE: usize = 16000;
/// Samples the speech detector wants at a time.
pub const CHUNK: usize = 512;
pub const NORMAL: f32 = 0.2;
pub const LOUDNESS: std::ops::RangeInclusive<f32> = 0.025..=0.3;
const QUIET: f32 = 0.02;

pub struct Engine {
    recogniser: OfflineRecognizer,
    detector: VoiceActivityDetector,
    /// As the recogniser has them.
    pub every: f64,
    pub wait: f64,
}

impl Engine {
    pub fn new(models: &Path, which: &Recogniser) -> Result<Self, String> {
        let file = |name: &str| Some(models.join(name).to_string_lossy().into_owned());
        let threads = std::thread::available_parallelism()
            .map_or(4, |n| n.get() / 2)
            .clamp(2, 6);

        let [tokens, joiner, decoder, encoder] = which.names();
        let mut config = OfflineRecognizerConfig::default();
        config.model_config.transducer = OfflineTransducerModelConfig {
            encoder: file(encoder),
            decoder: file(decoder),
            joiner: file(joiner),
        };
        config.model_config.tokens = file(tokens);
        config.model_config.model_type = Some("nemo_transducer".into());
        config.model_config.num_threads = threads as i32;
        let recogniser = OfflineRecognizer::create(&config)
            .ok_or("The speech recogniser could not be loaded.")?;

        let config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: file(DETECTOR),
                threshold: 0.5,
                min_silence_duration: 0.2,
                min_speech_duration: 0.1,
                window_size: CHUNK as i32,
                max_speech_duration: 12.0,
            },
            sample_rate: MIC_RATE as i32,
            num_threads: 1,
            ..Default::default()
        };
        let detector = VoiceActivityDetector::create(&config, 30.0)
            .ok_or("The speech detector could not be loaded.")?;

        let engine = Self {
            recogniser,
            detector,
            every: which.every,
            wait: which.wait,
        };
        engine.recognise(&vec![0.0; MIC_RATE]);
        Ok(engine)
    }

    pub fn talking(&self, chunk: &[f32]) -> bool {
        self.detector.accept_waveform(chunk);
        while !self.detector.is_empty() {
            self.detector.pop();
        }
        self.detector.detected()
    }

    pub fn reset(&self) {
        self.detector.reset();
    }

    /// Returns the words heard, and when each one starts in seconds.
    pub fn recognise(&self, audio: &[f32]) -> (Vec<String>, Vec<f32>) {
        let stream = self.recogniser.create_stream();
        stream.accept_waveform(MIC_RATE as i32, audio);
        self.recogniser.decode(&stream);
        let Some(result) = stream.get_result() else {
            return (vec![], vec![]);
        };
        let text = with_prices_apart(&result.text);
        let words: Vec<String> = text.split_whitespace().map(str::to_string).collect();
        let times = result.timestamps.unwrap_or_default();
        let starts: Vec<f32> = (result.tokens.iter().zip(times).enumerate())
            .filter(|(i, (token, _))| {
                let blank = |c| c == ' ' || c == '\u{2581}';
                *i == 0
                    || token.is_empty()
                    || token.starts_with(blank)
                    || token.starts_with(MONEY) && !result.tokens[i - 1].ends_with(blank)
            })
            .map(|(_, (_, time))| time)
            .collect();
        let starts = if starts.len() == words.len() {
            starts
        } else {
            vec![]
        };
        (words, starts)
    }

    pub fn own_sound(&self, audio: &[f32]) -> Vec<f32> {
        let peak = loudest(audio);
        if peak < QUIET {
            return vec![];
        }
        let now = loudness(audio);
        let gain = (now.clamp(*LOUDNESS.start(), *LOUDNESS.end()) / now).min(0.95 / peak);
        let step = MIC_RATE as f64 / RATE as f64;
        let mut x: Vec<f32> = (0..audio.len() * RATE / MIC_RATE)
            .map(|i| between(audio, i as f64 * step) * gain)
            .collect();
        soften(&mut x);
        x
    }
}

pub fn loudness(x: &[f32]) -> f32 {
    let gate = loudest(x) / 10.0;
    let (mut sum, mut count) = (0.0, 0);
    for v in x {
        if v.abs() > gate {
            sum += f64::from(v * v);
            count += 1;
        }
    }
    (sum / f64::from(count.max(1))).sqrt() as f32
}

pub fn level(x: &[f32], wanted: f32) -> Vec<f32> {
    let loud = |v: &f32| v.abs() > QUIET;
    let (Some(first), Some(last)) = (x.iter().position(loud), x.iter().rposition(loud)) else {
        return vec![];
    };
    let edge = RATE / 50;
    let x = &x[first.saturating_sub(edge)..(last + edge).min(x.len())];
    let gain = (wanted / loudness(x)).min(0.95 / loudest(x));
    let mut x: Vec<f32> = x.iter().map(|v| v * gain).collect();
    soften(&mut x);
    x
}

pub fn soften(x: &mut [f32]) {
    let (n, fade) = (x.len(), RATE as f32 / 50.0);
    for (i, v) in x.iter_mut().enumerate() {
        *v *= (i.min(n - 1 - i) as f32 / fade).min(1.0);
    }
}

pub fn loudest(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |most, v| most.max(v.abs()))
}

pub fn between(x: &[f32], at: f64) -> f32 {
    let i = at as usize;
    let Some(&a) = x.get(i) else {
        return x.last().copied().unwrap_or(0.0);
    };
    let b = x.get(i + 1).copied().unwrap_or(a);
    a + (b - a) * at.fract() as f32
}

const MONEY: [char; 3] = ['$', '£', '€'];

/// The full recogniser writes "costs$5". As one word, the price would be lost once "costs" has been said.
fn with_prices_apart(text: &str) -> String {
    MONEY.iter().fold(text.to_string(), |text, sign| {
        text.replace(*sign, &format!(" {sign}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_price_is_a_word_of_its_own() {
        let words = |text: &str| -> Vec<String> {
            let text = with_prices_apart(text);
            text.split_whitespace().map(str::to_string).collect()
        };
        assert_eq!(
            words("It costs$20.50, so"),
            ["It", "costs", "$20.50,", "so"]
        );
        assert_eq!(words("£5 or €6"), ["£5", "or", "€6"]);
    }

    #[test]
    fn levelled_speech_is_trimmed_and_even() {
        let mut x = vec![0.0; 12000];
        x.extend((0..24000).map(|i| (i as f32 * 0.05).sin() * 0.05));
        x.extend(vec![0.0; 12000]);
        let y = level(&x, NORMAL);
        assert!(y.len() < 26000 && y.len() > 23000, "{}", y.len());
        assert_eq!(y[0], 0.0);
        assert!(loudest(&y) > 0.15 && loudest(&y) <= 0.95);
        assert!((loudness(&y) - NORMAL).abs() < 0.01, "{}", loudness(&y));
        assert!((loudness(&level(&x, 0.05)) - 0.05).abs() < 0.005);
        assert!(level(&[0.0; 100], NORMAL).is_empty());
    }

    #[test]
    fn in_between_values() {
        assert_eq!(between(&[0.0, 1.0], 0.25), 0.25);
        assert_eq!(between(&[0.0, 1.0], 5.0), 1.0);
    }
}
