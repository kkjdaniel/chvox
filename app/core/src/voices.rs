//! The voices to choose from. To add one, put a clear 5 to 15 second recording of someone who agreed
//! to it in voice/files and list it in voice/src/lib.rs and here, with a copy of it as its sample.
//! Then make the real samples with core/examples/samples.rs. Every recording must be as long as the
//! others: the engine rebuilds itself for a new length, and loses hundreds of megabytes doing so.

#[derive(PartialEq, Debug)]
pub struct Voice {
    /// Kept in the settings, so it must not change.
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    /// The colour the website gives it.
    pub colour: u32,
    /// The recording that the voice copies, and a sample of the result.
    files: [&'static [u8]; 2],
}

/// The first is used until another is chosen. Names and colours are the website's.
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
/// The voice with this id, or the first one.
pub fn find(id: &str) -> &'static Voice {
    VOICES.iter().find(|v| v.id == id).unwrap_or(&VOICES[0])
}

impl Voice {
    pub fn copies(&self) -> Vec<f32> {
        read(self.files[0])
    }

    /// What it sounds like.
    pub fn sample(&self) -> Vec<f32> {
        read(self.files[1])
    }
}

/// The sound in one of our own WAV files: 16-bit mono at 24 kHz with a plain 44-byte header.
fn read(wav: &[u8]) -> Vec<f32> {
    let samples = wav[44..].as_chunks::<2>().0.iter();
    samples
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::RATE;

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
            let length = voice.copies().len();
            assert_eq!(length, VOICES[0].copies().len(), "{}", voice.id);
        }
    }

    #[test]
    fn an_unknown_voice_becomes_the_first() {
        assert_eq!(find("wJ5MX7uuKXZwFqGdWM4N").id, VOICES[0].id);
    }
}
