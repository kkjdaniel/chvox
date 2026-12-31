use crate::download::{Remote, agent, fetch};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub const VOICE: &str = "voxtream3-q8_0.gguf";
pub const DETECTOR: &str = "silero_vad.onnx";
pub const STARLING: &str = "starling-6.gguf";

/// What changes your voice.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Model {
    /// The recogniser and the voice engine.
    Standard,
    /// Our own, called Storyteller. It came out as Starling, which is still its name in the code, in the settings and
    /// in its file. It never turns what you say into text.
    Starling,
}

impl Model {
    /// The first is used until another is chosen.
    pub const ALL: [Self; 2] = [Self::Standard, Self::Starling];

    /// Kept in the settings, so it must not change.
    pub fn id(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Starling => "starling",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Starling => "Storyteller",
        }
    }

    /// Whether it is still being tested.
    pub fn is_beta(self) -> bool {
        self == Self::Starling
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::Standard => "Recognises your words, then says them in another voice",
            Self::Starling => "Still being tested. Changes your voice as you speak",
        }
    }

    pub fn find(id: Option<&str>) -> Self {
        let known = Self::ALL.into_iter().find(|model| Some(model.id()) == id);
        known.unwrap_or(Self::ALL[0])
    }
}

/// How your voice is changed: the model, and what recognises your words if that is the standard one.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Way {
    pub model: Model,
    pub recogniser: &'static Recogniser,
}

impl Way {
    pub fn files(self) -> Files {
        match self.model {
            Model::Standard => self.recogniser.files(),
            Model::Starling => Files(vec![&DETECTOR_FILE, &STARLING_FILE]),
        }
    }

    /// How many percent of what sets it apart are here, once this many bytes of everything are done.
    pub fn percent(self, done: u64) -> u64 {
        match self.model {
            Model::Standard => self.recogniser.percent(done),
            Model::Starling => share(done, STARLING_FILE.size),
        }
    }
}

/// What has to be downloaded for something to work.
pub struct Files(Vec<&'static Remote<'static>>);

#[derive(PartialEq, Debug)]
pub struct Recogniser {
    /// Kept in the settings, so it must not change.
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    /// Seconds of new sound before it is worth recognising again, on a fast computer.
    pub every: f64,
    files: [Remote<'static>; 4],
}

/// sherpa-onnx only offers these as one archive. So Chvox has its own copy, in a release that has to stay
/// a pre-release: `update` would take it for the latest version otherwise.
macro_rules! light {
    ($file:literal, $size:literal, $sha256:literal) => {
        Remote {
            name: concat!("parakeet-110m-", $file),
            url: concat!(
                "https://github.com/kkjdaniel/chvox/releases/download/models-1/parakeet-110m-",
                $file
            ),
            spare: Some(concat!(
                "https://huggingface.co/akm9191/sherpa-onnx-parakeet-tdt-110m-int8/resolve/",
                "c15c8bf5d4d9b189fb45b423b285a2dffae39064/",
                $file
            )),
            size: $size,
            sha256: $sha256,
        }
    };
}

macro_rules! full {
    ($file:literal, $size:literal, $sha256:literal) => {
        Remote {
            name: $file,
            url: concat!(
                "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/resolve/",
                "84b478d541cdbf0c296a7ab5f1e20a6f8f998114/",
                $file
            ),
            spare: None,
            size: $size,
            sha256: $sha256,
        }
    };
}

/// NVIDIA Parakeet TDT-CTC 110M (CC-BY-4.0).
pub static LIGHT: Recogniser = Recogniser {
    id: "light",
    name: "Light",
    about: "Half the work for your computer",
    every: 0.08,
    files: [
        light!(
            "tokens.txt",
            9_953,
            "450e56bd2f036fe5b6aa821865838cc5aa9d8b0106134ce9a9ba0664abe6cd10"
        ),
        light!(
            "joiner.int8.onnx",
            1_411_403,
            "bf7dff69e9f2cdbe9943d70da358f38b361c115ba0105bae7e908e0d6ec782f6"
        ),
        light!(
            "decoder.int8.onnx",
            3_955_863,
            "f7c331c5504c2e593c76ed22b728e3f554af6c4a383dde862e719ced08b1da19"
        ),
        light!(
            "encoder.int8.onnx",
            131_113_202,
            "0f35509ddeb9b39002fb077d979a9fe74f06eb0bc4dd5c34f512f82e5111d657"
        ),
    ],
};

/// NVIDIA Parakeet TDT 0.6B v2 (CC-BY-4.0), which everything was tuned with.
pub static FULL: Recogniser = Recogniser {
    id: "full",
    name: "Full",
    about: "Hears a bit better, for twice the work",
    every: 0.15,
    files: [
        full!(
            "tokens.txt",
            9_384,
            "ec182b70dd42113aff6c5372c75cac58c952443eb22322f57bbd7f53977d497d"
        ),
        full!(
            "joiner.int8.onnx",
            1_739_080,
            "77a29f3e5ac7d37074e0af465391b80f314015d5b97f0f90c6c7767f1d56f428"
        ),
        full!(
            "decoder.int8.onnx",
            7_257_753,
            "4d097bae3bac5c96018d5293ba39f1b657296102b142affda40378f38b020f41"
        ),
        full!(
            "encoder.int8.onnx",
            652_282_309,
            "92a10bd9c23936ea0566c29f963bc57c2a5df4261b6a8921c39abea66557ca8b"
        ),
    ],
};

pub static RECOGNISERS: [&Recogniser; 2] = [&LIGHT, &FULL];

static DETECTOR_FILE: Remote = Remote {
    name: DETECTOR,
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx",
    spare: None,
    size: 643_854,
    sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
};

/// VoXtream3 by Nikita Torgashov (CC-BY-NC-4.0) as converted for audio.cpp.
static VOICE_FILE: Remote = Remote {
    name: VOICE,
    url: "https://huggingface.co/audio-cpp/audio.cpp-gguf/resolve/\
          11e3c47bb075d56ca5ecce2a71efd10a912188a9/VoXtream3-GGUF/voxtream3-q8_0.gguf",
    spare: None,
    size: 876_675_936,
    sha256: "573e7cbc0d1820256a3ae36313ca15669745500113a6bfcd737bcfcb2aaaaaaf",
};

/// Our own model, with ContentVec and Vocos (both MIT) in the same file. Its voice was learnt from Hi-Fi TTS, and how
/// different people speak from VCTK (both CC-BY-4.0). It is in the same release as the light recogniser.
static STARLING_FILE: Remote = Remote {
    name: STARLING,
    url: "https://github.com/kkjdaniel/chvox/releases/download/models-1/starling-6.gguf",
    spare: None,
    size: 255_024_096,
    sha256: "21fd015bfcf4ad7edcf71c58abb81144a840852238a1aa4769862f4dbc3e3422",
};

const PLENTY: usize = 16;

static DOWNLOADING: Mutex<()> = Mutex::new(());

impl Recogniser {
    /// The names of its tokens, joiner, decoder and encoder.
    pub fn names(&self) -> [&'static str; 4] {
        self.files.each_ref().map(|file| file.name)
    }

    pub fn files(&'static self) -> Files {
        let first = std::iter::once(&DETECTOR_FILE);
        Files(first.chain(&self.files).chain([&VOICE_FILE]).collect())
    }

    /// How many percent of the recogniser itself are here, once this many bytes of everything are done.
    pub fn percent(&'static self, done: u64) -> u64 {
        share(done, self.files.iter().map(|file| file.size).sum())
    }

    pub fn fetching(&'static self, done: u64) -> &'static str {
        match done + VOICE_FILE.size < self.files().total() {
            true => "Speech recognition",
            false => "The voice",
        }
    }
}

/// How many percent of something this big are here. The detector always comes before it.
fn share(done: u64, size: u64) -> u64 {
    (done.saturating_sub(DETECTOR_FILE.size) * 100 / size).min(100)
}

impl Files {
    /// Bytes in all of them together.
    pub fn total(&self) -> u64 {
        self.0.iter().map(|file| file.size).sum()
    }

    /// Bytes that still have to be fetched, not counting what an interrupted download left.
    pub fn missing(&self, folder: &Path) -> u64 {
        self.total() - self.have(folder)
    }

    /// Bytes that are here already, from before.
    pub fn have(&self, folder: &Path) -> u64 {
        let size = |name: &str| fs::metadata(folder.join(name)).map_or(0, |m| m.len());
        let file = |file: &&Remote| match complete(folder, file) {
            true => file.size,
            false => size(&format!("{}.part", file.name)).min(file.size),
        };
        self.0.iter().map(file).sum()
    }

    pub fn ready(&self, folder: &Path) -> bool {
        self.0.iter().all(|file| complete(folder, file))
    }

    /// Fetches whatever is missing, carrying on from where an interrupted download stopped.
    pub fn download(&self, folder: &Path, done: &AtomicU64) -> Result<(), String> {
        fs::create_dir_all(folder)
            .map_err(|e| format!("Could not create {}: {e}", folder.display()))?;
        done.store(0, Relaxed);
        let _alone = DOWNLOADING.lock();
        let agent = agent();
        for file in &self.0 {
            if complete(folder, file) {
                done.fetch_add(file.size, Relaxed);
            } else {
                fetch(&agent, folder, file, done)?;
            }
        }
        Ok(())
    }
}

pub fn recommended() -> &'static Recogniser {
    suited(std::thread::available_parallelism().map_or(1, usize::from))
}

fn suited(processors: usize) -> &'static Recogniser {
    match processors >= PLENTY {
        true => &FULL,
        false => &LIGHT,
    }
}

/// The recogniser with this id. If none was ever chosen it is the recommended one, unless only the
/// other is here: that is from an older Chvox, and nobody should have to wait for a download again.
pub fn find(id: Option<&str>, folder: &Path) -> &'static Recogniser {
    known(id).unwrap_or_else(|| usual(recommended(), folder))
}

pub fn known(id: Option<&str>) -> Option<&'static Recogniser> {
    RECOGNISERS.into_iter().find(|r| Some(r.id) == id)
}

fn usual(best: &'static Recogniser, folder: &Path) -> &'static Recogniser {
    let here = |r: &&Recogniser| r.files.iter().all(|file| complete(folder, file));
    let mut choices = [best].into_iter().chain(RECOGNISERS);
    choices.find(here).unwrap_or(best)
}

pub fn folder() -> PathBuf {
    crate::settings::plain_folder().join("models")
}

fn complete(folder: &Path, file: &Remote) -> bool {
    fs::metadata(folder.join(file.name)).is_ok_and(|m| m.len() == file.size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder_with(name: &str, here: &[&Recogniser]) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("chvox-models-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        for file in here.iter().flat_map(|r| &r.files) {
            let made = fs::File::create(folder.join(file.name)).unwrap();
            made.set_len(file.size).unwrap();
        }
        folder
    }

    #[test]
    fn recognisers_never_share_a_file() {
        let mut names = [LIGHT.names(), FULL.names()].concat();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 8);
    }

    #[test]
    fn only_computers_with_power_to_spare_get_the_full_one() {
        assert_eq!(suited(4).id, "light");
        assert_eq!(suited(10).id, "light");
        assert_eq!(suited(16).id, "full");
    }

    #[test]
    fn an_older_chvox_keeps_its_recogniser() {
        for (name, here, expected) in [
            ("none", &[][..], &LIGHT),
            ("old", &[&FULL], &FULL),
            ("both", &[&FULL, &LIGHT], &LIGHT),
        ] {
            let folder = folder_with(name, here);
            assert_eq!(usual(&LIGHT, &folder).id, expected.id, "{name}");
            assert_eq!(find(Some("full"), &folder).id, "full", "{name}");
            fs::remove_dir_all(folder).unwrap();
        }
    }

    #[test]
    fn what_an_interrupted_download_left_is_not_missing() {
        let folder = folder_with("part", &[&LIGHT]);
        fs::write(folder.join(format!("{VOICE}.part")), "12345").unwrap();
        let missing = DETECTOR_FILE.size + VOICE_FILE.size - 5;
        assert_eq!(LIGHT.files().missing(&folder), missing);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn starling_needs_no_recogniser() {
        let way = Way {
            model: Model::Starling,
            recogniser: &FULL,
        };
        let folder = folder_with("starling", &[]);
        assert_eq!(way.files().missing(&folder), way.files().total());
        for file in [&DETECTOR_FILE, &STARLING_FILE] {
            let made = fs::File::create(folder.join(file.name)).unwrap();
            made.set_len(file.size).unwrap();
        }
        assert!(way.files().ready(&folder) && !FULL.files().ready(&folder));
        assert_eq!(way.percent(DETECTOR_FILE.size), 0);
        assert_eq!(way.percent(way.files().total()), 100);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn progress_counts_only_the_recogniser() {
        assert_eq!(FULL.percent(0), 0);
        assert_eq!(FULL.percent(DETECTOR_FILE.size), 0);
        assert_eq!(FULL.percent(FULL.files().total() - VOICE_FILE.size), 100);
        assert_eq!(FULL.percent(FULL.files().total()), 100);
    }
}
