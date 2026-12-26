//! Choices kept between starts.
use crate::audio::{Choice, Picked};
use crate::models::{self, Recogniser};
use crate::system;
use crate::voices::{self, Voice};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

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
    /// Play the voice to the headset as well as Discord.
    pub hear: bool,
    /// Volumes of the voice others hear and of the feedback, from 0 to 2. At 1 the voice is as loud
    /// as you are.
    pub volume: f32,
    pub feedback: f32,
    /// How quiet a sound still counts as you talking, from 0 to 1. At 1 any does.
    pub sensitivity: f32,
    pub devices: Choice,
    pub voice: &'static Voice,
    pub recogniser: &'static Recogniser,
    /// The one chosen to replace it, until that is here and gets loaded.
    pub next: Option<&'static Recogniser>,
}

impl Settings {
    pub fn load() -> Self {
        let text = fs::read_to_string(folder().join("settings.json")).unwrap_or_default();
        Self::from_json(&serde_json::from_str(&text).unwrap_or_default())
    }

    /// Losing a preference is not worth interrupting anyone for, so problems are ignored.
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
        let number = |which: &str, most: f64| {
            saved[which]
                .as_f64()
                .map_or(1.0, |v| v.clamp(0.0, most) as f32)
        };
        Self {
            hear: saved["hear"].as_bool().unwrap_or(true),
            volume: number("volume", 2.0),
            feedback: number("feedback", 2.0),
            sensitivity: number("sensitivity", 1.0),
            devices: Choice {
                mic: device("mic"),
                cable: device("cable"),
                headset: device("headset"),
            },
            voice: voices::find(saved["voice"].as_str().unwrap_or_default()),
            recogniser: models::find(saved["recogniser"].as_str(), &models::folder()),
            next: models::known(saved["next"].as_str()),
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
            "mic": device(&self.devices.mic),
            "cable": device(&self.devices.cable),
            "headset": device(&self.devices.headset),
            "voice": self.voice.id,
            "recogniser": self.recogniser.id,
            "next": self.next.map(|next| next.id),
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
        assert_eq!((settings.sensitivity, settings.next), (1.0, None));
        settings.hear = false;
        (settings.volume, settings.sensitivity) = (0.5, 0.25);
        for recogniser in models::RECOGNISERS {
            (settings.recogniser, settings.next) = (recogniser, Some(recogniser));
            assert_eq!(Settings::from_json(&settings.to_json()), settings);
        }
        let name = "Desk microphone".to_string();
        settings.devices.mic = Some(Picked {
            id: "wasapi:{1}".into(),
            name,
        });
        assert_eq!(Settings::from_json(&settings.to_json()), settings);
    }
}
