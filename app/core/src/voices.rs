//! To add one, put a clear recording of someone who agreed to it in voice/files, `clip::LENGTH` long, and list
//! it in voice/src/lib.rs and here, with a copy of it as its sample.
//!
//! The ones that people add themselves are in the folder `voices` beside the settings, each as a recording and
//! a small file with its name.
use crate::clip::LENGTH;
use crate::engine::RATE;
use crate::settings;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(PartialEq, Debug)]
pub struct Voice {
    /// Kept in the settings, so it must not change.
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    pub colour: u32,
    files: [&'static [u8]; 2],
}

/// The first is used until another is chosen.
pub static VOICES: &[Voice] = &[
    Voice {
        id: "p251",
        name: "Indian man",
        about: "Medium pitch",
        colour: 0xffc25c,
        files: chvox_voice::P251,
    },
    Voice {
        id: "p294",
        name: "American woman",
        about: "Medium pitch",
        colour: 0x6fd6d0,
        files: chvox_voice::P294,
    },
    Voice {
        id: "p226",
        name: "English man",
        about: "Medium pitch",
        colour: 0x8fc7ff,
        files: chvox_voice::P226,
    },
    Voice {
        id: "p262",
        name: "Scottish woman",
        about: "Medium pitch",
        colour: 0xc9b3ff,
        files: chvox_voice::P262,
    },
    Voice {
        id: "p245",
        name: "Irish man",
        about: "Deep",
        colour: 0x7fd9a4,
        files: chvox_voice::P245,
    },
    Voice {
        id: "p335",
        name: "New Zealand woman",
        about: "Higher pitch",
        colour: 0xff9ec4,
        files: chvox_voice::P335,
    },
];

/// How the ids begin of voices that people added themselves.
const OWN: &str = "own-";
const COLOURS: [u32; 6] = [0xff9b7a, 0xc6e36b, 0x9fb4ff, 0xf0a6e4, 0x86dcc0, 0xe6bf8b];
const HEADER: usize = 44;

/// They are never given back to the system, as the rest of the app holds on to voices for good. Each is half
/// a megabyte.
static ADDED: LazyLock<Mutex<Vec<&'static Voice>>> = LazyLock::new(|| Mutex::new(load(&folder())));

fn folder() -> PathBuf {
    settings::folder().join("voices")
}

/// The voices that were added, oldest first.
pub fn added() -> Vec<&'static Voice> {
    ADDED.lock().unwrap().clone()
}

/// The voice with this id, or the first one.
pub fn find(id: &str) -> &'static Voice {
    let all = VOICES.iter().chain(added());
    all.into_iter().find(|v| v.id == id).unwrap_or(&VOICES[0])
}

/// Keeps a voice that sounds like this recording, which has to come from `clip::read`.
pub fn add(name: &str, sound: &[f32]) -> Result<&'static Voice, String> {
    let mut added = ADDED.lock().unwrap();
    let voice = save(&folder(), name, sound, &added)
        .map_err(|e| format!("The voice could not be saved: {e}"))?;
    added.push(voice);
    Ok(voice)
}

/// Deletes a voice that was added, along with its recording.
pub fn remove(voice: &Voice) -> Result<(), String> {
    let mut added = ADDED.lock().unwrap();
    delete(&folder(), voice).map_err(|e| format!("{} could not be removed: {e}", voice.name))?;
    added.retain(|other| other.id != voice.id);
    Ok(())
}

impl Voice {
    pub fn copies(&self) -> Vec<f32> {
        read(self.files[0])
    }

    pub fn sample(&self) -> Vec<f32> {
        read(self.files[1])
    }

    /// Whether someone added it, so that it can be removed too.
    pub fn is_added(&self) -> bool {
        self.id.starts_with(OWN)
    }

    fn own(id: String, name: String, colour: u32, wav: Vec<u8>) -> &'static Self {
        let wav: &[u8] = wav.leak();
        Box::leak(Box::new(Self {
            id: id.leak(),
            name: name.leak(),
            about: "",
            colour,
            files: [wav, wav],
        }))
    }
}

fn load(folder: &Path) -> Vec<&'static Voice> {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut voices: Vec<_> = files.filter_map(|file| load_one(&file.path())).collect();
    voices.sort_by_key(|voice| voice.id);
    voices
}

fn load_one(path: &Path) -> Option<&'static Voice> {
    let id = path.file_stem()?.to_str()?;
    if path.extension()? != "json" || !id.starts_with(OWN) {
        return None;
    }
    let about: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let name = about["name"].as_str()?.to_string();
    let colour = about["colour"].as_u64().and_then(|c| c.try_into().ok());
    let wav = fs::read(path.with_extension("wav")).ok()?;
    let fits = wav.len() == HEADER + LENGTH * 2 && wav[..HEADER] == header(LENGTH);
    fits.then(|| Voice::own(id.into(), name, colour.unwrap_or(COLOURS[0]), wav))
}

fn save(
    folder: &Path,
    name: &str,
    sound: &[f32],
    others: &[&Voice],
) -> std::io::Result<&'static Voice> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let mut time = now.unwrap_or_default().as_millis();
    let taken = |time: u128| others.iter().any(|v| v.id == format!("{OWN}{time}"));
    while taken(time) {
        time += 1;
    }
    let id = format!("{OWN}{time}");
    let unused = |colour: &&u32| others.iter().all(|v| v.colour != **colour);
    let next = COLOURS[others.len() % COLOURS.len()];
    let colour = COLOURS.iter().find(unused).copied().unwrap_or(next);

    let mut wav = header(sound.len()).to_vec();
    for v in sound {
        wav.extend(((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    fs::create_dir_all(folder)?;
    // The name comes last, as a recording without one is left alone.
    fs::write(folder.join(format!("{id}.wav")), &wav)?;
    let about = json!({"name": name, "colour": colour});
    fs::write(folder.join(format!("{id}.json")), about.to_string())?;
    Ok(Voice::own(id, name.into(), colour, wav))
}

fn delete(folder: &Path, voice: &Voice) -> std::io::Result<()> {
    for kind in ["wav", "json"] {
        match fs::remove_file(folder.join(format!("{}.{kind}", voice.id))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// The start of a WAV file with this many samples, in the format of all the recordings.
fn header(samples: usize) -> [u8; HEADER] {
    let (rate, size) = (RATE as u32, samples as u32 * 2);
    let mut header = [0; HEADER];
    let parts: [&[u8]; 9] = [
        b"RIFF",
        &(size + 36).to_le_bytes(),
        b"WAVEfmt \x10\0\0\0",
        b"\x01\0\x01\0", // PCM, mono
        &rate.to_le_bytes(),
        &(rate * 2).to_le_bytes(),
        b"\x02\0\x10\0", // bytes and bits of a sample
        b"data",
        &size.to_le_bytes(),
    ];
    let all = parts.into_iter().flatten();
    header
        .iter_mut()
        .zip(all)
        .for_each(|(to, from)| *to = *from);
    header
}

fn read(wav: &[u8]) -> Vec<f32> {
    let samples = wav[HEADER..].as_chunks::<2>().0.iter();
    samples
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_voice_has_recordings_in_the_right_format() {
        for voice in VOICES {
            for wav in voice.files {
                let number = |at: usize| u32::from_le_bytes(wav[at..at + 4].try_into().unwrap());
                assert_eq!((&wav[..4], &wav[36..40]), (&b"RIFF"[..], &b"data"[..]));
                assert_eq!(number(20), 1 | 1 << 16, "PCM, mono");
                assert_eq!(number(24) as usize, RATE);
                assert_eq!(number(32) >> 16, 16, "bits");
            }
            assert_eq!(voice.copies().len(), LENGTH, "{}", voice.id);
        }
    }

    #[test]
    fn an_unknown_voice_becomes_the_first() {
        assert_eq!(find("wJ5MX7uuKXZwFqGdWM4N").id, VOICES[0].id);
    }

    #[test]
    fn an_added_voice_is_there_the_next_time_until_it_is_removed() {
        let folder = std::env::temp_dir().join(format!("chvox-voices-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        assert!(load(&folder).is_empty());
        let sound: Vec<f32> = (0..LENGTH).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let first = save(&folder, "Grandad \"Joe\" 🎩", &sound, &[]).unwrap();
        let second = save(&folder, "Zoë", &sound, &[first]).unwrap();
        assert!(first.is_added() && !VOICES[0].is_added());
        assert!(first.id != second.id && first.colour != second.colour);
        assert_eq!(load(&folder), [first, second]);
        let heard = load(&folder)[0].copies();
        assert!(heard.iter().zip(&sound).all(|(a, b)| (a - b).abs() < 0.001));

        fs::write(folder.join(format!("{}.wav", second.id)), "cut off").unwrap();
        assert_eq!(load(&folder), [first], "damaged");
        delete(&folder, first).unwrap();
        delete(&folder, first).unwrap();
        assert!(load(&folder).is_empty());
        fs::remove_dir_all(&folder).unwrap();
    }
}
