use crate::audio::{Choice, Picked};
use crate::models::{self, Model, Recogniser, Way};
use crate::pitch;
use crate::system;
use crate::voices::{self, Tuned, Voice};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Some words to show what the list is for, until it is changed.
pub const EXAMPLES: &str = "Kobold\nTabaxi\nTiefling\nEldritch Blast";

pub fn folder() -> PathBuf {
    system::data()
        .unwrap_or_else(std::env::temp_dir)
        .join("Chvox")
}

/// Somewhere to keep files for the voice engine, which cannot open a path with anything but plain
/// English letters in it on Windows. A user's name may have others, so all users share a folder then.
pub fn plain_folder() -> PathBuf {
    let shared = std::env::var_os("ProgramData").map(|all| PathBuf::from(all).join("Chvox"));
    [Some(folder()), shared]
        .into_iter()
        .flatten()
        .find(|path| is_plain(path))
        .unwrap_or_else(folder)
}

pub fn is_plain(path: &Path) -> bool {
    !cfg!(windows) || path.to_str().is_some_and(str::is_ascii)
}

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    pub hear: bool,
    /// Volumes of the voice others hear and of the feedback, from 0 to 2. At 1 the voice is as loud
    /// as you are.
    pub volume: f32,
    pub feedback: f32,
    /// How quiet a sound still counts as you talking, from 0 to 1. At 1 any does.
    pub sensitivity: f32,
    /// The same for our own model. It has no words to mishear, so it can take in much fainter sounds.
    pub storyteller_sensitivity: f32,
    pub devices: Choice,
    /// Where recordings go, if not the usual folder.
    pub recordings: Option<PathBuf>,
    /// Whether your original voice is recorded too.
    pub original: bool,
    pub model: Model,
    /// The one that the standard model speaks with.
    pub voice: &'static Voice,
    /// The one that our own model speaks with.
    pub storyteller: &'static Voice,
    /// By the id of each voice that does not speak at its usual one.
    pub pitches: BTreeMap<String, i8>,
    /// Names and other words to listen out for, each on its own line.
    pub words: String,
    pub recogniser: &'static Recogniser,
    /// What is used once it has been downloaded.
    pub next: Option<Way>,
}

impl Settings {
    pub fn load() -> Self {
        let text = fs::read_to_string(folder().join("settings.json")).unwrap_or_default();
        Self::from_json(&serde_json::from_str(&text).unwrap_or_default())
    }

    pub fn way(&self) -> Way {
        Way {
            model: self.model,
            recogniser: self.recogniser,
        }
    }

    pub fn use_way(&mut self, way: Way) {
        (self.model, self.recogniser) = (way.model, way.recogniser);
    }

    /// The voice that others hear.
    pub fn heard(&self) -> &'static Voice {
        match self.model {
            Model::Storyteller => self.storyteller,
            Model::Standard => self.voice,
        }
    }

    /// The sensitivity of the model in use.
    pub fn used_sensitivity(&self) -> f32 {
        match self.model {
            Model::Standard => self.sensitivity,
            Model::Storyteller => self.storyteller_sensitivity,
        }
    }

    pub fn set_sensitivity(&mut self, sensitivity: f32) {
        match self.model {
            Model::Standard => self.sensitivity = sensitivity,
            Model::Storyteller => self.storyteller_sensitivity = sensitivity,
        }
    }

    /// How many half tones higher than usual this voice speaks, or lower if below 0.
    pub fn pitch(&self, voice: &Voice) -> i8 {
        self.pitches.get(voice.id).copied().unwrap_or(0)
    }

    pub fn set_pitch(&mut self, voice: &Voice, pitch: i8) {
        match pitch.clamp(-pitch::MOST, pitch::MOST) {
            0 => self.pitches.remove(voice.id),
            pitch => self.pitches.insert(voice.id.into(), pitch),
        };
    }

    pub fn tuned(&self, voice: &'static Voice) -> Tuned {
        let pitch = self.pitch(voice);
        Tuned { voice, pitch }
    }

    pub fn recordings_folder(&self) -> PathBuf {
        let usual = || {
            let music = dirs::audio_dir().or_else(dirs::home_dir);
            music.unwrap_or_else(std::env::temp_dir).join("Chvox")
        };
        self.recordings.clone().unwrap_or_else(usual)
    }

    /// The folder of recordings as people know it, which leaves out where their own files begin.
    pub fn recordings_name(&self) -> String {
        let folder = self.recordings_folder();
        let home = dirs::home_dir().unwrap_or_default();
        let inside = folder.strip_prefix(home).ok();
        let shown = inside.filter(|path| !path.as_os_str().is_empty());
        shown.unwrap_or(&folder).display().to_string()
    }

    pub fn save(&self) {
        let _ = fs::create_dir_all(folder());
        let _ = fs::write(folder().join("settings.json"), self.to_json().to_string());
    }

    fn from_json(saved: &Value) -> Self {
        let device = |which: &str| {
            let text = |field: &str| saved[which][field].as_str().map(str::to_string);
            Some(Picked {
                id: text("id")?,
                name: text("name")?,
            })
        };
        let number = |which: &str, usual: f32, most: f64| {
            saved[which]
                .as_f64()
                .map_or(usual, |v| v.clamp(0.0, most) as f32)
        };
        let pitches = saved["pitches"].as_object().into_iter().flatten();
        let pitches = pitches.filter_map(|(id, pitch)| {
            let pitch = i8::try_from(pitch.as_i64()?).ok()?;
            let known = pitch != 0 && pitch.abs() <= pitch::MOST;
            known.then(|| (id.clone(), pitch))
        });
        Self {
            hear: saved["hear"].as_bool().unwrap_or(true),
            volume: number("volume", 1.0, 2.0),
            feedback: number("feedback", 1.0, 2.0),
            sensitivity: number("sensitivity", 0.8, 1.0),
            storyteller_sensitivity: number("storyteller_sensitivity", 1.0, 1.0),
            devices: Choice {
                mic: device("mic"),
                cable: device("cable"),
                headset: device("headset"),
            },
            recordings: saved["recordings"].as_str().map(PathBuf::from),
            original: saved["original"].as_bool().unwrap_or(false),
            model: Model::find(saved["model"].as_str()),
            voice: voices::find(saved["voice"].as_str().unwrap_or_default()),
            storyteller: {
                let place = saved["storyteller"].as_str().and_then(voices::storyteller);
                &voices::STORYTELLERS[place.unwrap_or(0)]
            },
            pitches: pitches.collect(),
            words: saved["words"].as_str().unwrap_or(EXAMPLES).into(),
            recogniser: models::find(saved["recogniser"].as_str(), &models::folder()),
            next: models::known(saved["next"].as_str()).map(|recogniser| Way {
                model: Model::find(saved["next_model"].as_str()),
                recogniser,
            }),
        }
    }

    fn to_json(&self) -> Value {
        let device = |pick: &Option<Picked>| match pick {
            Some(pick) => json!({"id": pick.id, "name": pick.name}),
            None => Value::Null,
        };
        json!({
            "hear": self.hear,
            "volume": self.volume,
            "feedback": self.feedback,
            "sensitivity": self.sensitivity,
            "storyteller_sensitivity": self.storyteller_sensitivity,
            "mic": device(&self.devices.mic),
            "cable": device(&self.devices.cable),
            "headset": device(&self.devices.headset),
            "recordings": self.recordings.as_ref().map(|folder| folder.to_string_lossy()),
            "original": self.original,
            "model": self.model.id(),
            "voice": self.voice.id,
            "storyteller": self.storyteller.id,
            "pitches": self.pitches,
            "words": self.words,
            "recogniser": self.recogniser.id,
            "next": self.next.map(|next| next.recogniser.id),
            "next_model": self.next.map(|next| next.model.id()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn only_english_letters_are_plain() {
        assert!(is_plain(Path::new(r"C:\Users\Jo Smith\AppData\Local")));
        assert!(!is_plain(Path::new(r"C:\Users\José\AppData\Local")));
        assert!(!is_plain(Path::new(r"C:\Users\Łukasz\AppData\Local")));
    }

    #[test]
    fn settings_survive_being_saved() {
        let mut settings = Settings::from_json(&Value::Null);
        assert!(settings.hear && settings.voice.id == voices::VOICES[0].id);
        assert_eq!((settings.sensitivity, settings.next), (0.8, None));
        assert!(!settings.original && settings.recordings_folder().ends_with("Chvox"));
        let home = dirs::home_dir().unwrap();
        settings.recordings = Some(home.join("Game night"));
        assert_eq!(settings.recordings_name(), "Game night");
        settings.recordings = Some(home.clone());
        assert_eq!(settings.recordings_name(), home.display().to_string());
        settings.hear = false;
        assert_eq!(settings.model, Model::Standard);
        assert_eq!(settings.heard().id, settings.voice.id);
        settings.model = Model::Storyteller;
        assert_eq!(settings.heard().id, voices::STORYTELLERS[0].id);
        settings.storyteller = &voices::STORYTELLERS[2];
        assert_eq!(settings.heard().id, voices::STORYTELLERS[2].id);
        assert_eq!(settings.used_sensitivity(), 1.0);
        settings.set_sensitivity(0.75);
        assert_eq!(
            (settings.sensitivity, settings.used_sensitivity()),
            (0.8, 0.75)
        );
        (settings.volume, settings.sensitivity) = (0.5, 0.25);
        assert_eq!(settings.words, EXAMPLES);
        settings.words = String::new();
        let [first, second] = [0, 1].map(|i| &voices::VOICES[i]);
        for (voice, wanted, given) in [(first, -3, -3), (second, 100, pitch::MOST)] {
            settings.set_pitch(voice, wanted);
            assert_eq!(settings.tuned(voice).pitch, given);
        }
        settings.set_pitch(second, 0);
        assert_eq!((settings.pitch(first), settings.pitches.len()), (-3, 1));
        for recogniser in models::RECOGNISERS {
            let way = |model| Way { model, recogniser };
            settings.use_way(way(Model::Standard));
            settings.next = Some(way(Model::Storyteller));
            assert_eq!(Settings::from_json(&settings.to_json()), settings);
        }
        let name = "Desk microphone".to_string();
        (settings.recordings, settings.original) = (Some("/Volumes/Zoë 🎲/D&D".into()), true);
        settings.devices.mic = Some(Picked {
            id: "wasapi:{1}".into(),
            name,
        });
        assert_eq!(Settings::from_json(&settings.to_json()), settings);
        let odd = json!({"pitches": {"a": 99, "b": "2", "c": 0, "d": -2}, "words": 5});
        let odd = Settings::from_json(&odd);
        assert_eq!(odd.pitches, BTreeMap::from([("d".to_string(), -2)]));
        assert_eq!(odd.words, EXAMPLES);
    }
}
