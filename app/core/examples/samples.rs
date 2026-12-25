//! Says a line with every voice, saves it for the voices window, and checks the words. Nothing is played.
//!
//! samples FOLDER          writes FOLDER/<id>-sample.wav for each voice; copy the good ones to voice/files
//! samples FOLDER slow     only the first voice, with time to finish without a graphics card, as on GitHub
use chvox_core::engine::{Engine, MIC_RATE, RATE, between};
use chvox_core::{models, voices::VOICES, vox};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

const LINE: &str = "Hello there! This is how you will sound to your friends. Say anything you like, and I will say it too.";

fn main() {
    let folder = std::env::args().nth(1).expect("a folder to write to");
    std::fs::create_dir_all(&folder).unwrap();
    let slow = std::env::args().nth(2).is_some_and(|a| a == "slow");
    let (voices, look, limit) = match slow {
        true => (&VOICES[..1], Duration::from_secs(20), 900),
        false => (&VOICES[..], Duration::from_millis(700), 30),
    };
    let ears = Engine::new(&models::folder(), &models::FULL).expect("the models are there");
    vox::start(&models::folder(), &VOICES[0], |_| ()).expect("the voice starts");
    let vox = vox::get().unwrap();
    let made = Arc::new(Mutex::new((vec![], None::<Instant>)));
    let shared = made.clone();
    vox.play_to(move |sound| {
        let mut made = shared.lock().unwrap();
        made.0.extend_from_slice(sound);
        made.1.get_or_insert_with(Instant::now);
    });
    for voice in voices {
        *made.lock().unwrap() = (vec![], None);
        let begun = Instant::now();
        vox.use_voice(voice);
        // Said straight after changing, so the wait includes getting the new voice ready.
        vox.say(LINE, 0.1).unwrap();
        vox.end().unwrap();
        let mut length = 0;
        loop {
            sleep(look);
            let now = made.lock().unwrap().0.len();
            if (now > 0 && now == length) || begun.elapsed().as_secs() > limit {
                break;
            }
            length = now;
        }
        let (sound, first) = std::mem::take(&mut *made.lock().unwrap());
        let wait = first.map_or(f64::NAN, |t| (t - begun).as_secs_f64());
        let step = RATE as f64 / MIC_RATE as f64;
        let small: Vec<f32> = (0..sound.len() * MIC_RATE / RATE)
            .map(|i| between(&sound, i as f64 * step))
            .collect();
        let words = ears.recognise(&small).0;
        println!(
            "{} {}: first sound after {wait:.2} s, {:.1} s long\n  \"{}\"",
            voice.id,
            voice.name,
            sound.len() as f64 / RATE as f64,
            words.join(" ")
        );
        assert!(!slow || words.len() > 10, "it did not say the line");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: RATE as u32,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let path = Path::new(&folder).join(format!("{}-sample.wav", voice.id));
        let mut wav = hound::WavWriter::create(path, spec).unwrap();
        // Without the silence at either end.
        let loud = |v: &f32| v.abs() > 0.01;
        let from = sound.iter().position(loud).unwrap_or(0);
        let to = sound.iter().rposition(loud).unwrap_or(0);
        let from = from.saturating_sub(RATE / 20);
        for v in &sound[from..(to + RATE / 10).min(sound.len())] {
            wav.write_sample((v.clamp(-1.0, 1.0) * 32767.0) as i16)
                .unwrap();
        }
        wav.finalize().unwrap();
    }
}
