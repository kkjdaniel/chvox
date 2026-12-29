//! Turns a recording someone chose into the piece of speech that the engine copies a voice from.
use crate::engine::{NORMAL, RATE, loudest, loudness, soften};
use sherpa_onnx::LinearResampler;
use std::fs::File;
use std::path::Path;
use symphonia::core::errors::Error;
use symphonia::core::formats::TrackType;
use symphonia::core::formats::probe::Hint;
use symphonia::core::io::MediaSourceStream;
use symphonia::default::{get_codecs, get_probe};

/// Samples in the recording of every voice. The engine rebuilds itself for a new length, and loses hundreds of
/// megabytes doing so.
pub const LENGTH: usize = 266_147;
const FRAME: usize = RATE / 50;
/// Frames that have to be speech, pauses left out. Five seconds of talking have at least this many.
const LEAST: usize = 150;
/// Of a longer file, only the first minutes are looked at.
const MINUTES: usize = 10;
const GAP: usize = RATE * 3 / 10;
/// Frames without speech that make a pause. The silence inside a word, as before a "t", is shorter.
const PAUSE: usize = 8;

const UNREADABLE: &str = "Chvox cannot read that file. Try a WAV, MP3, M4A or FLAC.";
const SHORT: &str = "There is too little speech in that file. Choose one with at least 5 seconds.";

/// The best piece of speech in a sound or video file, exactly `LENGTH` long.
pub fn read(path: &Path) -> Result<Vec<f32>, String> {
    let path = path.to_path_buf();
    // A damaged file might make the decoder panic, which should not take the app with it.
    let work = std::thread::spawn(move || {
        let (sound, rate) = decode(&path)?;
        cut(&at_our_rate(sound, rate)?)
    });
    work.join().unwrap_or_else(|_| Err(UNREADABLE.into()))
}

fn decode(path: &Path) -> Result<(Vec<f32>, usize), String> {
    let file = File::open(path).map_err(|e| format!("That file could not be opened: {e}"))?;
    let mut hint = Hint::new();
    if let Some(kind) = path.extension().and_then(|kind| kind.to_str()) {
        hint.with_extension(kind);
    }
    let unreadable = |_| UNREADABLE.to_string();
    let source = MediaSourceStream::new(Box::new(file), Default::default());
    let mut file = get_probe()
        .probe(&hint, source, Default::default(), Default::default())
        .map_err(unreadable)?;
    let track = file.default_track(TrackType::Audio).ok_or(UNREADABLE)?;
    let id = track.id;
    let about = track.codec_params.as_ref().and_then(|about| about.audio());
    let mut decoder = get_codecs()
        .make_audio_decoder(about.ok_or(UNREADABLE)?, &Default::default())
        .map_err(unreadable)?;

    let (mut sound, mut rate, mut part) = (vec![], 0, Vec::<f32>::new());
    while let Ok(Some(packet)) = file.next_packet() {
        if packet.track_id != id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let channels = decoded.spec().channels().count().max(1);
                rate = decoded.spec().rate() as usize;
                decoded.copy_to_vec_interleaved(&mut part);
                let mixed = part.chunks_exact(channels).map(|all| {
                    let sample = all.iter().sum::<f32>() / channels as f32;
                    if sample.is_finite() { sample } else { 0.0 }
                });
                sound.extend(mixed);
            }
            Err(Error::DecodeError(_)) => {}
            Err(_) => break,
        }
        if sound.len() > MINUTES * 60 * rate {
            break;
        }
    }
    match sound.is_empty() {
        true => Err(UNREADABLE.into()),
        false => Ok((sound, rate)),
    }
}

fn at_our_rate(sound: Vec<f32>, rate: usize) -> Result<Vec<f32>, String> {
    if rate == RATE {
        return Ok(sound);
    }
    let resampler = LinearResampler::create(rate as i32, RATE as i32).ok_or(UNREADABLE)?;
    Ok(resampler.resample(&sound, true))
}

/// Picks the piece with the most speech in it. A shorter recording is repeated until it is long enough.
fn cut(sound: &[f32]) -> Result<Vec<f32>, String> {
    let speech = speech(sound).ok_or(SHORT)?;
    let span = (LENGTH / FRAME).min(speech.len());
    let from = busiest(&speech, span);
    let piece = &speech[from..from + span];
    if piece.iter().filter(|talking| **talking).count() < LEAST {
        return Err(SHORT.into());
    }

    let mut x = if sound.len() >= LENGTH {
        let from = (from * FRAME).min(sound.len() - LENGTH);
        let mut x = sound[from..from + LENGTH].to_vec();
        soften(&mut x);
        x
    } else {
        let first = piece.iter().position(|talking| *talking).unwrap_or(0);
        let last = piece.iter().rposition(|talking| *talking).unwrap_or(0);
        let mut once = sound[first * FRAME..((last + 1) * FRAME).min(sound.len())].to_vec();
        soften(&mut once);
        once.extend([0.0; GAP]);
        let mut x: Vec<f32> = once.iter().copied().cycle().take(LENGTH).collect();
        soften(&mut x);
        x
    };
    let gain = (NORMAL / loudness(&x)).min(0.95 / loudest(&x));
    x.iter_mut().for_each(|v| *v *= gain);
    Ok(x)
}

/// The same recording, moved round so that it ends in its longest pause. The engine goes on from it as if it had
/// just said it, and one that stops in the middle of a word spoils the first word of a phrase.
pub fn ending_in_pause(mut sound: Vec<f32>) -> Vec<f32> {
    let speech = speech(&sound).unwrap_or_default();
    let pauses = speech.chunk_by(|a, b| a == b).scan(0, |end, frames| {
        let from = *end;
        *end += frames.len();
        Some((frames.len(), from, frames[0]))
    });
    let longest = pauses
        .filter(|(length, _, talking)| !talking && *length >= PAUSE)
        .max_by_key(|(length, ..)| *length);
    if let Some((_, from, _)) = longest {
        let end = ((from + PAUSE) * FRAME).min(sound.len());
        sound.rotate_left(end);
    }
    sound
}

/// Which frames have speech in them, unless there is next to no sound at all.
fn speech(sound: &[f32]) -> Option<Vec<bool>> {
    let frames: Vec<f32> = sound.chunks(FRAME).map(loudest).collect();
    let mut sorted = frames.clone();
    sorted.sort_by(|a, b| b.total_cmp(a));
    // Not the very loudest, which may be a knock on the microphone.
    let loud = sorted.get(RATE / FRAME).copied().unwrap_or(0.0);
    (loud >= 0.003).then(|| frames.iter().map(|v| *v > loud / 12.0).collect())
}

/// Where the `span` frames with the most speech begin, in a pause if there is one that is nearly as good.
fn busiest(speech: &[bool], span: usize) -> usize {
    let mut count = speech[..span].iter().filter(|talking| **talking).count();
    let mut counts = vec![count];
    for (gone, new) in speech.iter().zip(&speech[span..]) {
        count = count + usize::from(*new) - usize::from(*gone);
        counts.push(count);
    }
    let most = counts.iter().copied().max().unwrap_or(0);
    let good = |from: &usize| counts[*from] * 20 >= most * 19 && !speech[*from];
    let best = || counts.iter().position(|count| *count == most);
    (0..counts.len()).find(good).or_else(best).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Half a second of sound, then a fifth of silence, over and over.
    fn talk(seconds: usize, volume: f32) -> Vec<f32> {
        let word = |i: usize| (i % (RATE * 7 / 10)) < RATE / 2;
        (0..seconds * RATE)
            .map(|i| f32::from(u8::from(word(i))) * (i as f32 * 0.05).sin() * volume)
            .collect()
    }

    #[test]
    fn every_piece_is_as_long_and_loud_as_the_others() {
        for (seconds, volume) in [(6, 0.02), (11, 0.9), (12, 0.1), (60, 0.3)] {
            let x = cut(&talk(seconds, volume)).unwrap();
            assert_eq!(x.len(), LENGTH, "{seconds} s");
            assert!((loudness(&x) - NORMAL).abs() < 0.02, "{}", loudness(&x));
            assert!(loudest(&x) <= 0.951);
        }
    }

    #[test]
    fn the_part_with_speech_is_found() {
        let mut sound = vec![0.0; RATE * 30];
        sound[RATE] = 1.0;
        sound.extend(talk(12, 0.2));
        sound.extend(vec![0.0; RATE * 30]);
        let x = cut(&sound).unwrap();
        let quiet = x.chunks(RATE).filter(|second| loudest(second) < 0.1);
        assert_eq!(quiet.count(), 0);
    }

    #[test]
    fn a_short_recording_is_said_again() {
        let x = cut(&talk(6, 0.2)).unwrap();
        assert!(loudest(&x[RATE * 8..RATE * 9]) > 0.1);
    }

    #[test]
    fn a_recording_is_moved_round_to_end_in_its_longest_pause() {
        let mut sound = talk(11, 0.2);
        assert!(loudest(&sound[sound.len() - PAUSE * FRAME..]) > 0.1);
        sound[RATE * 4..RATE * 5].fill(0.0);
        let moved = ending_in_pause(sound.clone());
        assert_eq!(moved.len(), sound.len());
        let (rest, pause) = moved.split_at(moved.len() - PAUSE * FRAME);
        assert_eq!(loudest(pause), 0.0);
        assert!(
            loudest(&rest[rest.len() - FRAME..]) > 0.1,
            "no more silence than that"
        );
        assert_eq!(moved[0], 0.0, "the rest of the pause is at the beginning");
        let sorted = |mut x: Vec<f32>| {
            x.sort_by(f32::total_cmp);
            x
        };
        assert_eq!(sorted(moved), sorted(sound), "nothing is lost");
    }

    #[test]
    fn a_recording_without_a_pause_stays_as_it_is() {
        let hum: Vec<f32> = (0..RATE * 11).map(|i| (i as f32 * 0.05).sin()).collect();
        assert_eq!(ending_in_pause(hum.clone()), hum);
        assert_eq!(ending_in_pause(vec![0.0; RATE]), vec![0.0; RATE]);
        assert_eq!(ending_in_pause(vec![]), Vec::<f32>::new());
    }

    #[test]
    fn silence_and_a_few_words_are_turned_down() {
        assert_eq!(cut(&[]), Err(SHORT.into()));
        assert_eq!(cut(&vec![0.0; RATE * 20]), Err(SHORT.into()));
        assert_eq!(cut(&talk(2, 0.5)), Err(SHORT.into()));
    }

    #[test]
    fn a_file_without_sound_is_turned_down() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        assert_eq!(read(&here), Err(UNREADABLE.into()));
        assert!(read(Path::new("nowhere.wav")).is_err());
    }
}
