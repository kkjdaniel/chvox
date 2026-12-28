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
    pub hear: bool,
    /// Volumes of the voice others hear and of the feedback, from 0 to 2. At 1 the voice is as loud
    /// as you are.
    pub volume: f32,
    pub feedback: f32,
    /// How quiet a sound still counts as you talking, from 0 to 1. At 1 any does.
    pub sensitivity: f32,
    pub devices: Choice,
    /// Where recordings go, if not the usual folder.
    pub recordings: Option<PathBuf>,
    /// Whether your original voice is recorded too.
    pub original: bool,
    pub voice: &'static Voice,
    pub recogniser: &'static Recogniser,
    pub next: Option<&'static Recogniser>,
}

impl Settings {
    pub fn load() -> Self {
        let text = fs::read_to_string(folder().join("settings.json")).unwrap_or_default();
        Self::from_json(&serde_json::from_str(&text).unwrap_or_default())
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
        Self {
            hear: saved["hear"].as_bool().unwrap_or(true),
            volume: number("volume", 1.0, 2.0),
            feedback: number("feedback", 1.0, 2.0),
            sensitivity: number("sensitivity", 0.8, 1.0),
            devices: Choice {
                mic: device("mic"),
                cable: device("cable"),
                headset: device("headset"),
            },
            recordings: saved["recordings"].as_str().map(PathBuf::from),
            original: saved["original"].as_bool().unwrap_or(false),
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
            "recordings": self.recordings.as_ref().map(|folder| folder.to_string_lossy()),
            "original": self.original,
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
        assert_eq!((settings.sensitivity, settings.next), (0.8, None));
        assert!(!settings.original && settings.recordings_folder().ends_with("Chvox"));
        let home = dirs::home_dir().unwrap();
        settings.recordings = Some(home.join("Game night"));
        assert_eq!(settings.recordings_name(), "Game night");
        settings.recordings = Some(home.clone());
        assert_eq!(settings.recordings_name(), home.display().to_string());
        settings.hear = false;
        (settings.volume, settings.sensitivity) = (0.5, 0.25);
        for recogniser in models::RECOGNISERS {
            (settings.recogniser, settings.next) = (recogniser, Some(recogniser));
            assert_eq!(Settings::from_json(&settings.to_json()), settings);
        }
        let name = "Desk microphone".to_string();
        (settings.recordings, settings.original) = (Some("/Volumes/Zoë 🎲/D&D".into()), true);
        settings.devices.mic = Some(Picked {
            id: "wasapi:{1}".into(),
            name,
        });
        assert_eq!(Settings::from_json(&settings.to_json()), settings);
    }
}
