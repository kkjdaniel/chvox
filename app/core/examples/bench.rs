//! Benchmark: plays the clips in test/clips through the real program and measures what comes out.
//!
//! bench run LABEL      play every clip in real time, save the recordings, compare with the baseline
//! bench run LABEL light   the same with the light recogniser. The full one still does the measuring.
//! bench show LABEL     measure saved recordings again
//! bench session        start for real, but listening to the cable, and change devices on the way
//! bench devices        find the sound devices and open the outputs, silently
//! bench download DIR   fetch the models, showing progress
//!
//! The microphone and sound card are simulated, so nothing is heard and the card's own small delay
//! is not counted. The voice never says a line the same way twice, so recordings are compared by timing, words, pauses and loudness.
use chvox_core::audio::{Choice, Devices, Lists, Missing, Picked, Player, is_cable};
use chvox_core::engine::{CHUNK, Engine, MIC_RATE, RATE, between, loudest, loudness};
use chvox_core::keys::Pause;
use chvox_core::models::Recogniser;
use chvox_core::session::{Event, Live, Session, Setup, listen};
use chvox_core::voices::VOICES;
use chvox_core::{models, vox, words::plain};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::channel;
use std::thread::{sleep, spawn};
use std::time::{Duration, Instant};

/// Seconds of silence after which a clip is finished.
const QUIET: f64 = 2.0;
/// Longest to wait after a clip ends.
const LIMIT: f64 = 15.0;
/// Shortest pause worth listing.
const PAUSE: f64 = 0.15;

/// What is measured. Lower is better.
const MEASURES: [&str; 7] = [
    "first word delay, s",
    "typical word delay, s",
    "last word delay, s",
    "longest pause, s",
    "pauses over 0.25 s added up, s",
    "words wrong, missing or extra",
    "loudness off from speaker, dB",
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["run", "baseline", ..] => {
            panic!("use another label, then move its folder to test/baseline")
        }
        ["run", label] => run(label, &models::FULL),
        ["run", label, "light"] => run(label, &models::LIGHT),
        ["show", label] => show(&engine(&models::FULL), label),
        ["devices"] => devices(),
        ["session"] => session(),
        ["download", folder] => download(Path::new(folder)),
        _ => panic!("see the top of bench.rs"),
    }
}

fn test_folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test")
}

fn results(label: &str) -> PathBuf {
    match label {
        "baseline" => test_folder().join(label),
        _ => test_folder().join("results").join(label),
    }
}

fn clips() -> Vec<PathBuf> {
    let folder = std::fs::read_dir(test_folder().join("clips")).expect("test/clips exists");
    let mut found: Vec<PathBuf> = folder.map(|file| file.unwrap().path()).collect();
    found.retain(|path| path.extension().is_some_and(|e| e == "wav"));
    found.sort();
    found
}

fn engine(which: &Recogniser) -> Arc<Engine> {
    let engine = Engine::new(&models::folder(), which);
    Arc::new(engine.expect("start the app once first, to download the models"))
}

fn read(path: &Path, rate: usize) -> Vec<f32> {
    let mut wav = hound::WavReader::open(path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let spec = wav.spec();
    let found = (
        spec.sample_rate as usize,
        spec.channels,
        spec.bits_per_sample,
    );
    assert_eq!(
        found,
        (rate, 1, 16),
        "{path:?} has the wrong rate, channels or bits"
    );
    let samples = wav.samples::<i16>();
    samples.map(|s| f32::from(s.unwrap()) / 32768.0).collect()
}

fn write(path: &Path, sound: &[f32]) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE as u32,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(path, spec).expect("writable WAV");
    for v in sound {
        let sample = (v.clamp(-1.0, 1.0) * 32767.0) as i16;
        wav.write_sample(sample).unwrap();
    }
    wav.finalize().unwrap();
}

fn run(label: &str, which: &Recogniser) {
    let _only_copy = std::net::TcpListener::bind(("127.0.0.1", 47653))
        .expect("close Chvox first, or the timings will be wrong");
    let ears = engine(which);
    vox::start(&models::folder(), &VOICES[0], |_| ()).expect("the voice starts");
    std::fs::create_dir_all(results(label)).unwrap();
    for clip in clips() {
        let sound = play(&ears, read(&clip, MIC_RATE));
        write(&results(label).join(clip.file_name().unwrap()), &sound);
    }
    show(&engine(&models::FULL), label);
}

fn until(start: Instant, seconds: f64) {
    sleep((start + Duration::from_secs_f64(seconds)).saturating_duration_since(Instant::now()));
}

/// Plays one clip in real time. Returns what others would hear.
fn play(engine: &Arc<Engine>, clip: Vec<f32>) -> Vec<f32> {
    engine.reset();
    let players: [Arc<Player>; 2] = Default::default();
    let live = Arc::new(Live::default());
    let (events, news) = channel();
    let (chunks, mic) = channel();
    let (_lost, broken) = channel();
    let start = Instant::now();
    let (cable, stop) = (players[0].clone(), live.clone());
    let length = clip.len() as f64 / MIC_RATE as f64;
    let output = spawn(move || {
        let (mut heard, mut block) = (vec![], [0.0; RATE / 100]);
        let (mut now, mut last_sound) = (0.0, 0.0);
        while now < length + LIMIT && now < length.max(last_sound) + QUIET {
            cable.fill(&mut block, 1);
            heard.extend_from_slice(&block);
            now += 0.01;
            if loudest(&block) > 0.01 {
                last_sound = now;
            }
            until(start, now);
        }
        stop.stop();
        heard
    });
    spawn(move || {
        for i in 0.. {
            until(start, ((i + 1) * CHUNK) as f64 / MIC_RATE as f64);
            let mut chunk: Vec<f32> = clip.iter().skip(i * CHUNK).take(CHUNK).copied().collect();
            chunk.resize(CHUNK, 0.0);
            if chunks.send(chunk).is_err() {
                return;
            }
        }
    });
    let pause = Pause::default();
    listen(
        engine.clone(),
        &mic,
        players,
        &pause,
        &live,
        &events,
        &broken,
    );
    for event in news.try_iter() {
        if let Event::Said {
            text,
            trouble: Some(reason),
            ..
        } = event
        {
            panic!("this run does not count, because \"{text}\" failed: {reason}");
        }
    }
    output.join().unwrap()
}

/// Compares recordings with what was said, and with the baseline.
fn show(engine: &Engine, label: &str) {
    let labels = if label == "baseline" {
        vec![label]
    } else {
        vec![label, "baseline"]
    };
    let mut measured: Vec<Vec<[f64; 7]>> = vec![vec![]; labels.len()];
    for clip in clips() {
        let said = read(&clip, MIC_RATE);
        let name = clip.file_name().unwrap();
        // Only clips that every set has can be compared.
        if !labels.iter().all(|l| results(l).join(name).exists()) {
            println!("\n{name:?} is left out: not every set has a recording of it.");
            continue;
        }
        println!(
            "\n{}\n  speaker paused {}",
            name.display(),
            pauses(engine, &said)
        );
        for (label, all) in labels.iter().zip(&mut measured) {
            let played = read(&results(label).join(name), RATE);
            let small = shrink(&played);
            let words = engine.recognise(&small).0.join(" ");
            println!(
                "  {label} paused {}\n    \"{words}\"",
                pauses(engine, &small)
            );
            all.push(measure(engine, &said, &played));
        }
    }
    let count = measured[0].len();
    assert!(
        count > 0,
        "there is nothing to measure in {:?}",
        results(label)
    );

    print!("\n{:32}{label:>12}", format!("average of {count} clips"));
    println!(
        "{}",
        if labels.len() > 1 {
            "    baseline      change   better / worse"
        } else {
            ""
        }
    );
    for (i, name) in MEASURES.iter().enumerate() {
        let average = |all: &[[f64; 7]]| all.iter().map(|m| m[i]).sum::<f64>() / count as f64;
        print!("{name:32}{:>12.2}", average(&measured[0]));
        if let [now, before] = &measured[..] {
            print!(
                "{:>12.2}{:>+12.2}",
                average(before),
                average(now) - average(before)
            );
            let differ = |sign: f64| {
                let both = now.iter().zip(before);
                both.filter(|(a, b)| (a[i] - b[i]) * sign > 0.02).count()
            };
            {
                print!("   {} / {}", differ(-1.0), differ(1.0));
            }
        }
        println!();
    }
    println!(
        "\nDelays vary by up to about 0.03 s from run to run. Listen as well as reading this:"
    );
    println!("{}", results(label).display());
}

/// From the voice's rate down to the recogniser's.
fn shrink(sound: &[f32]) -> Vec<f32> {
    let step = RATE as f64 / MIC_RATE as f64;
    let count = sound.len() * MIC_RATE / RATE;
    (0..count)
        .map(|i| between(sound, i as f64 * step))
        .collect()
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    match values.len() {
        0 => f64::NAN,
        n => (values[(n - 1) / 2] + values[n / 2]) / 2.0,
    }
}

/// Silences between sounds, as (start, length) in seconds.
fn silences(sound: &[f32], rate: usize) -> Vec<(f64, f64)> {
    let blocks = sound.chunks(rate / 100).enumerate();
    let loud: Vec<usize> = blocks
        .filter(|(_, b)| loudest(b) > 0.01)
        .map(|(i, _)| i)
        .collect();
    let gap = |w: &[usize]| (w[0] as f64 / 100.0, (w[1] - w[0] - 1) as f64 / 100.0);
    loud.windows(2).map(gap).collect()
}

/// Where the pauses fall. One the speaker also made is natural; one inside a phrase is our gap.
fn pauses(engine: &Engine, sound: &[f32]) -> String {
    let (words, starts) = engine.recognise(sound);
    let mut found = vec![];
    for (at, length) in silences(sound, MIC_RATE) {
        if length > PAUSE {
            let before = starts.iter().filter(|s| f64::from(**s) <= at).count();
            let words = words[before.saturating_sub(2)..before].join(" ");
            found.push(format!("{length:.2} s after \"{words}\""));
        }
    }
    if found.is_empty() {
        "never".into()
    } else {
        found.join("; ")
    }
}

fn measure(engine: &Engine, sound: &[f32], played: &[f32]) -> [f64; 7] {
    let (said, said_at) = engine.recognise(sound);
    let (heard, heard_at) = engine.recognise(&shrink(played));
    let same = matches(&said, &heard);
    let delay = |&(a, b): &(usize, usize)| Some(f64::from(heard_at.get(b)? - said_at.get(a)?));
    let mut delays: Vec<f64> = same.iter().filter_map(delay).collect();
    let end = |delay: Option<&f64>| delay.copied().unwrap_or(f64::NAN);
    let (first, last) = (end(delays.first()), end(delays.last()));
    let gaps: Vec<f64> = silences(played, RATE)
        .iter()
        .map(|(_, length)| *length)
        .collect();
    // Word by word, how far the loudness is from the speaker's.
    let decibels = |sound: &[f32], rate: usize, at: f32| {
        let from = ((at * rate as f32) as usize).min(sound.len());
        let to = (from + rate * 35 / 100).min(sound.len());
        20.0 * f64::from(loudness(&sound[from..to]).max(1e-4)).log10()
    };
    let mut off: Vec<f64> = same
        .iter()
        .filter_map(|&(a, b)| {
            let ours = decibels(played, RATE, *heard_at.get(b)?);
            Some((ours - decibels(sound, MIC_RATE, *said_at.get(a)?)).abs())
        })
        .collect();
    [
        first,
        median(&mut delays),
        last,
        gaps.iter().copied().fold(0.0, f64::max),
        gaps.iter().filter(|gap| **gap > 0.25).sum(),
        (said.len().max(heard.len()) - same.len()) as f64,
        median(&mut off),
    ]
}

/// Pairs up the words two transcripts share, in order: their longest common subsequence.
fn matches(a: &[String], b: &[String]) -> Vec<(usize, usize)> {
    let same = |i: usize, j: usize| plain(&a[i]) == plain(&b[j]);
    let mut best = vec![vec![0; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            best[i][j] = match same(i, j) {
                true => best[i + 1][j + 1] + 1,
                false => best[i + 1][j].max(best[i][j + 1]),
            };
        }
    }
    let (mut i, mut j, mut pairs) = (0, 0, vec![]);
    while i < a.len() && j < b.len() {
        if same(i, j) {
            pairs.push((i, j));
            (i, j) = (i + 1, j + 1);
        } else if best[i + 1][j] >= best[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

fn download(folder: &Path) {
    let (done, start) = (Arc::new(AtomicU64::new(0)), Instant::now());
    let (shared, target) = (done.clone(), folder.to_path_buf());
    let work = spawn(move || models::FULL.download(&target, &shared));
    while !work.is_finished() {
        let megabytes = done.load(Relaxed) / 1_000_000;
        println!("{megabytes} of {} MB", models::FULL.total() / 1_000_000);
        sleep(Duration::from_secs(1));
    }
    let (result, seconds) = (work.join().unwrap(), start.elapsed().as_secs());
    println!(
        "{result:?} after {seconds} s, ready: {}",
        models::FULL.ready(folder)
    );
}

/// The cable stands in for the microphone, so nobody is recorded and nothing is said.
fn session() {
    let _only_copy = std::net::TcpListener::bind(("127.0.0.1", 47653)).expect("close Chvox first");
    let mics = Lists::find().mics;
    let mic = mics
        .into_iter()
        .find(|m| is_cable(&m.name))
        .expect("a virtual cable");
    let mut choice = Choice {
        mic: Some(mic),
        ..Default::default()
    };
    let (events, news) = channel();
    let setup = Setup {
        models: models::folder(),
        recogniser: &models::FULL,
        voice: &VOICES[0],
        hear: false,
        volume: 1.0,
        feedback: 1.0,
        sensitivity: 1.0,
        devices: choice.clone(),
    };
    let running = Session::start(setup, Arc::new(Pause::default()), events);
    let wait = |what: &str| {
        let start = Instant::now();
        loop {
            let left = Duration::from_secs(60).saturating_sub(start.elapsed());
            match news.recv_timeout(left).expect("news within 60 s") {
                Event::Ready => {
                    break println!("{what}: listening after {} ms", start.elapsed().as_millis());
                }
                Event::Notice(notice) => println!("  notice: {notice}"),
                Event::Loading(step) => println!("  {:3.0}% {}", step.done * 100.0, step.title),
                Event::Stopped(_) => panic!("{what}: it stopped"),
                _ => {}
            }
        }
    };
    wait("start");
    let missing = Picked {
        id: "wasapi:none".into(),
        name: "Old headphones".into(),
    };
    choice.headset = Some(missing);
    running.live.use_devices(choice.clone());
    wait("missing headphones");
    sleep(Duration::from_millis(300));
    news.try_iter().for_each(|e| {
        if let Event::Notice(notice) = e {
            println!("  notice: {notice}")
        }
    });
    choice.headset = None;
    running.live.use_devices(choice);
    wait("back to the default");
    sleep(Duration::from_millis(500));
    println!("columns arriving: {}", running.live.columns().0.len());
    drop(running);
    let ended = news.recv_timeout(Duration::from_secs(3));
    println!("stopped cleanly: {}", ended.is_err());
}

fn devices() {
    let found = match Devices::find(&Choice::default()) {
        Err(Missing::Cable(_)) => return println!("no virtual cable"),
        Err(Missing::Other(problem)) => return println!("{problem}"),
        Ok(found) => found,
    };
    println!(
        "microphone: {}\nheadset: {}",
        found.mic_name, found.headset_name
    );
    let (lost, _broken) = channel();
    let cable = found.play_to_cable(Arc::default(), lost.clone());
    println!("cable: {:?}", cable.as_ref().map(|_| "open"));
    let headset = found.play_to_headset(Arc::default(), lost);
    println!("headset: {:?}", headset.as_ref().map(|_| "open"));
}
