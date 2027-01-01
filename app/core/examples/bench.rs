//! bench run LABEL      play every clip in real time, save the recordings, compare with the baseline
//! bench run LABEL light   the same with the light recogniser. The full one still does the measuring.
//! bench show LABEL     measure saved recordings again
//! bench words [light]  how long after you start a word the voice gets it, without waiting for the voice
//! bench logbook [DIR]  what you said, what the voice got and what it said, for each entry of the logbook that a
//!                      development build kept: the newest one, or the one in DIR
//! bench session        start for real, but listening to the cable, and change devices on the way
//! bench devices        find the sound devices and open the outputs, silently
//! bench download DIR   fetch the models, showing progress
use chvox_core::audio::{Choice, Devices, Lists, Missing, Picked, Player, is_cable};
use chvox_core::engine::{CHUNK, Engine, MIC_RATE, RATE, between, loudest, loudness};
use chvox_core::keys::Pause;
use chvox_core::models::Recogniser;
use chvox_core::session::{Event, Live, Session, Setup, listen};
use chvox_core::streamer::Streamer;
use chvox_core::voices::VOICES;
use chvox_core::{models, vox, words::plain};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::channel;
use std::thread::{sleep, spawn};
use std::time::{Duration, Instant};

const QUIET: f64 = 2.0;
const LIMIT: f64 = 15.0;
const PAUSE: f64 = 0.15;
const WORDS_EITHER_SIDE: usize = 1;

const MEASURES: [&str; 8] = [
    "first word delay, s",
    "typical word delay, s",
    "last word delay, s",
    "longest pause, s",
    "pauses over 0.25 s added up, s",
    "pauses the speaker did not make, s",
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
        ["words"] => words(&models::FULL),
        ["words", "light"] => words(&models::LIGHT),
        ["logbook"] => logbook(None),
        ["logbook", folder] => logbook(Some(Path::new(folder))),
        ["devices"] => devices(),
        ["session"] => session(),
        ["download", folder] => download(Path::new(folder)),
        _ => panic!("see the top of bench.rs"),
    }
    chvox_core::system::leave();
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
        let (sound, given) = play(&ears, read(&clip, MIC_RATE));
        write(&results(label).join(clip.file_name().unwrap()), &sound);
        std::fs::write(
            results(label).join(clip.with_extension("txt").file_name().unwrap()),
            given,
        )
        .unwrap();
    }
    show(&engine(&models::FULL), label);
}

fn until(start: Instant, seconds: f64) {
    sleep((start + Duration::from_secs_f64(seconds)).saturating_duration_since(Instant::now()));
}

fn play(engine: &Arc<Engine>, clip: Vec<f32>) -> (Vec<f32>, String) {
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
    let mut given = vec![];
    for event in news.try_iter() {
        if let Event::Said { text, trouble, .. } = event {
            if let Some(reason) = trouble {
                panic!("this run does not count, because \"{text}\" failed: {reason}");
            }
            given.push(text);
        }
    }
    (output.join().unwrap(), given.join(" "))
}

fn show(engine: &Engine, label: &str) {
    let labels = if label == "baseline" {
        vec![label]
    } else {
        vec![label, "baseline"]
    };
    let mut measured: Vec<Vec<[f64; 8]>> = vec![vec![]; labels.len()];
    for clip in clips() {
        let said = read(&clip, MIC_RATE);
        let name = clip.file_name().unwrap();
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
            if let Ok(given) =
                std::fs::read_to_string(results(label).join(name).with_extension("txt"))
            {
                println!("    given \"{given}\"");
            }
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
        let average = |all: &[[f64; 8]]| all.iter().map(|m| m[i]).sum::<f64>() / count as f64;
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

fn words(which: &'static Recogniser) {
    let (ears, judge) = (engine(which), engine(&models::FULL));
    let (mut every, mut wrong, mut lost) = (vec![], 0, 0);
    let (mut stops, mut splits) = (0, 0);
    for clip in clips() {
        let mut sound = read(&clip, MIC_RATE);
        sound.resize(sound.len() + MIC_RATE, 0.0);
        ears.reset();
        let mut streamer = Streamer::new(ears.clone());
        let (mut given, mut given_at) = (vec![], vec![]);
        let mut stopped = false;
        for (i, chunk) in sound.as_chunks::<CHUNK>().0.iter().enumerate() {
            let piece = streamer.feed(chunk, false).unwrap_or_default();
            if !piece.text.is_empty() {
                splits += usize::from(stopped);
                stopped = piece.ended && streamer.talking;
                stops += usize::from(stopped);
            }
            for word in piece.text.split_whitespace() {
                if plain(word).is_empty() {
                    continue;
                }
                given.push(word.to_string());
                given_at.push((i + 1) as f64 * CHUNK as f64 / MIC_RATE as f64);
            }
            stopped &= streamer.talking;
        }
        let (said, said_at) = judge.recognise(&sound);
        let same = matches(&said, &given);
        let mut delays: Vec<f64> = same
            .iter()
            .filter_map(|&(a, b)| Some(given_at[b] - f64::from(*said_at.get(a)?)))
            .collect();
        let missed = said.len().max(given.len()) - same.len();
        wrong += missed;
        let whole = ears.recognise(&sound).0;
        lost += whole.len().max(given.len()) - matches(&whole, &given).len();
        every.extend(delays.iter().copied());
        let longest = delays.iter().copied().fold(0.0, f64::max);
        println!(
            "\n{}: typical {:.2} s, longest {longest:.2} s, {missed} wrong\n  \"{}\"",
            clip.file_name().unwrap().display(),
            median(&mut delays),
            given.join(" ")
        );
    }
    let mean = every.iter().sum::<f64>() / every.len().max(1) as f64;
    let typical = median(&mut every);
    let slow = every[every.len() * 9 / 10];
    println!(
        "\nall words: average {mean:.2} s, typical {typical:.2} s, nine in ten within {slow:.2} s, {wrong} wrong, {lost} unlike hearing it all at once"
    );
    println!("stopped early {stops} times, and {splits} of them you went on");
}

fn logbook(folder: Option<&Path>) {
    const INDEX: &str = "logbook.txt";
    let newest = || {
        let root = chvox_core::logbook::root();
        let kept = std::fs::read_dir(&root).unwrap_or_else(|e| panic!("{root:?}: {e}"));
        let mut all: Vec<PathBuf> = kept.flatten().map(|folder| folder.path()).collect();
        all.retain(|folder| folder.join(INDEX).is_file());
        all.sort();
        all.pop().expect("a development build has kept a logbook")
    };
    let folder = folder.map_or_else(newest, Path::to_path_buf);
    let index = std::fs::read_to_string(folder.join(INDEX)).expect("the list of entries");
    let judge = engine(&models::FULL);
    println!("{}", folder.display());
    for line in index.lines() {
        let Some((entry, given)) = line.split_once(" s  ") else {
            continue;
        };
        let number = entry.split_whitespace().next().unwrap_or_default();
        let you = read(&folder.join(format!("{number} you.wav")), MIC_RATE);
        let voice = shrink(&read(&folder.join(format!("{number} voice.wav")), RATE));
        let (said, said_at) = judge.recognise(&you);
        let (heard, heard_at) = judge.recognise(&voice);
        let given: Vec<String> = given.split_whitespace().map(str::to_string).collect();
        println!("\n{entry} s");
        println!("  you said        \"{}\"", said.join(" "));
        println!("  the voice got   \"{}\"", given.join(" "));
        println!("  the voice said  \"{}\"", heard.join(" "));
        let (unheard, made_up) = only_in_one(&said, &given);
        let (left_out, added) = only_in_one(&given, &heard);
        let differences = [
            ("the voice never got", unheard),
            ("the voice got, but you did not say", made_up),
            ("the voice left out", left_out),
            ("the voice added", added),
        ];
        for (what, words) in differences {
            if !words.is_empty() {
                println!("  ! {what}: {}", words.join(" "));
            }
        }
        let notes =
            std::fs::read_to_string(folder.join(format!("{number}.txt"))).unwrap_or_default();
        for said_again in notes
            .lines()
            .filter(|line| line.contains("  voice  made nothing"))
        {
            println!("  ! at {}", said_again.trim());
        }
        let delay = |&(a, b): &(usize, usize)| f64::from(heard_at[b] - said_at[a]);
        let mut delays: Vec<f64> = matches(&said, &heard).iter().map(delay).collect();
        if let (Some(first), Some(last)) = (delays.first().copied(), delays.last().copied()) {
            let typical = median(&mut delays);
            println!(
                "  behind you: first word {first:.2} s, typical {typical:.2} s, last {last:.2} s"
            );
        }
    }
}

fn only_in_one(a: &[String], b: &[String]) -> (Vec<String>, Vec<String>) {
    let same = matches(a, b);
    let rest = |all: &[String], matched: Vec<usize>| -> Vec<String> {
        let words = all.iter().enumerate();
        let unmatched = words.filter(|(i, word)| !matched.contains(i) && !plain(word).is_empty());
        unmatched.map(|(_, word)| word.clone()).collect()
    };
    (
        rest(a, same.iter().map(|pair| pair.0).collect()),
        rest(b, same.iter().map(|pair| pair.1).collect()),
    )
}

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

fn silences(sound: &[f32], rate: usize) -> Vec<(f64, f64)> {
    let blocks = sound.chunks(rate / 100).enumerate();
    let loud: Vec<usize> = blocks
        .filter(|(_, b)| loudest(b) > 0.01)
        .map(|(i, _)| i)
        .collect();
    let gap = |w: &[usize]| (w[0] as f64 / 100.0, (w[1] - w[0] - 1) as f64 / 100.0);
    loud.windows(2).map(gap).collect()
}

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

fn measure(engine: &Engine, sound: &[f32], played: &[f32]) -> [f64; 8] {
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
        pause_secs_the_speaker_did_not_make(
            &same,
            &said_at,
            &heard_at,
            &silences(sound, MIC_RATE),
            &silences(played, RATE),
        ),
        (said.len().max(heard.len()) - same.len()) as f64,
        median(&mut off),
    ]
}

fn pause_secs_the_speaker_did_not_make(
    same: &[(usize, usize)],
    said_at: &[f32],
    heard_at: &[f32],
    said: &[(f64, f64)],
    played: &[(f64, f64)],
) -> f64 {
    let before = |starts: &[f32], at: f64| starts.iter().filter(|s| f64::from(**s) <= at).count();
    let mut all = 0.0;
    for &(at, length) in played.iter().filter(|(_, length)| *length > PAUSE) {
        let heard = before(heard_at, at);
        let Some(&(last_said, _)) = same.iter().rev().find(|(_, b)| *b < heard) else {
            continue;
        };
        let words_said = last_said + 1;
        let near =
            |&&(at, _): &&(f64, f64)| before(said_at, at).abs_diff(words_said) <= WORDS_EITHER_SIDE;
        let theirs = said.iter().filter(near).map(|(_, length)| *length);
        all += (length - theirs.fold(0.0, f64::max)).max(0.0);
    }
    all
}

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
    for model in models::Model::ALL {
        let way = models::Way {
            model,
            recogniser: &models::FULL,
        };
        let (done, start) = (Arc::new(AtomicU64::new(0)), Instant::now());
        let (shared, target) = (done.clone(), folder.to_path_buf());
        let total = way.files().total() / 1_000_000;
        let work = spawn(move || way.files().download(&target, &shared));
        while !work.is_finished() {
            println!("{} of {total} MB", done.load(Relaxed) / 1_000_000);
            sleep(Duration::from_secs(1));
        }
        let (result, seconds) = (work.join().unwrap(), start.elapsed().as_secs());
        let ready = way.files().ready(folder);
        println!("{result:?} after {seconds} s, ready: {ready}");
    }
}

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
        way: models::Way {
            model: models::Model::Standard,
            recogniser: &models::FULL,
        },
        voice: (&VOICES[0]).into(),
        storyteller: (0, 0),
        hear: false,
        volume: 1.0,
        feedback: 1.0,
        sensitivity: 1.0,
        words: String::new(),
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
