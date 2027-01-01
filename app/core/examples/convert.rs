//! convert OUT VOICE PITCH FILE...   what Storyteller makes of recordings when it hears them bit by bit, as it does live,
//!                                   and what is heard in that. They have to be WAV files with one channel, 16 kHz and 16
//!                                   bits. VOICE is the place of one of its voices, from 0, and PITCH how many half tones
//!                                   higher than usual it speaks.
use chvox_core::engine::{CHUNK, Engine, MIC_RATE, RATE, between};
use chvox_core::{models, storyteller::Live};
use std::path::{Path, PathBuf};
use std::time::Instant;

const TOGETHER: usize = 2;

fn main() {
    let mut files = std::env::args().skip(1).map(PathBuf::from);
    let out = files.next().expect("a folder to write to");
    let mut number = || files.next().and_then(|n| n.to_str()?.parse::<i8>().ok());
    let (voice, pitch) = (number().expect("a voice"), number().expect("a pitch"));
    std::fs::create_dir_all(&out).unwrap();
    let begun = Instant::now();
    let tell = |step: chvox_core::session::Step| println!("{}", step.title);
    let mut live = Live::load(&models::folder(), voice as usize, tell).expect("Storyteller loads");
    live.pitch = pitch;
    println!("loaded in {:.1} s", begun.elapsed().as_secs_f64());
    let hears = [&models::FULL, &models::LIGHT].into_iter();
    let mut hears = hears.filter(|r| r.files().ready(&models::folder()));
    let hears = hears.next().map(|r| Engine::new(&models::folder(), r));
    let mut took = vec![];
    for file in files {
        let mut wav = hound::WavReader::open(&file).expect("a WAV file");
        assert_eq!(wav.spec().sample_rate as usize, MIC_RATE);
        let samples = wav
            .samples::<i16>()
            .map(|v| f32::from(v.unwrap()) / 32768.0);
        let sound: Vec<f32> = samples.chain([0.0; MIC_RATE / 2]).collect();
        live.reset();
        let mut made = vec![];
        for chunks in sound.as_chunks::<{ CHUNK * TOGETHER }>().0 {
            chunks.chunks(CHUNK).for_each(|chunk| live.hear(0.0, chunk));
            let begun = Instant::now();
            let piece = live.next(TOGETHER).expect("it converts");
            if piece.iter().any(|v| *v != 0.0) {
                took.push(begun.elapsed().as_secs_f64() * 1000.0);
            }
            made.extend(piece);
        }
        let name = Path::new(file.file_name().unwrap());
        save(&out.join(name), &made);
        let step = RATE as f64 / MIC_RATE as f64;
        let small = (0..made.len() * MIC_RATE / RATE).map(|i| between(&made, i as f64 * step));
        let small: Vec<f32> = small.collect();
        let said = |engine: &Engine| engine.recognise(&small).0.join(" ");
        if let Some(Ok(engine)) = &hears {
            println!("{}: \"{}\"", name.display(), said(engine));
        }
    }
    took.sort_by(f64::total_cmp);
    if let Some(worst) = took.last() {
        println!(
            "{:.0} ms for a piece, at worst {worst:.0}",
            took[took.len() / 2]
        );
    }
}

fn save(path: &Path, sound: &[f32]) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE as u32,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(path, spec).unwrap();
    for v in sound {
        wav.write_sample((v.clamp(-1.0, 1.0) * 32767.0) as i16)
            .unwrap();
    }
    wav.finalize().unwrap();
}
