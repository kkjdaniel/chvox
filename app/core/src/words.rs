use regex_lite::Regex;
use std::sync::LazyLock;

static SOUNDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        "^(?:m+h*m+|h+m+|mhm+|u+h+|u+m+|uhhuh|uhuh|e+r+m*|a+h+|ha+h*|heh+|a?(?:h+[aeio]+){2,}h*|ugh|phew)$",
    )
    .expect("the pattern is valid")
});

/// How these sound depends on the word before, as in "I have read" and "I never use".
const LEANERS: &[&str] = &[
    "read", "use", "live", "close", "record", "present", "perfect", "produce", "project",
    "progress", "object", "refuse", "separate", "contract", "permit", "protest", "suspect",
    "estimate", "house", "tear", "wind", "wound",
];

pub fn plain(word: &str) -> String {
    word.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

pub fn is_sound(word: &str) -> bool {
    let word = plain(word);
    word.is_empty() || SOUNDS.is_match(&word)
}

/// The murmurs that the voices say well, and how to spell them so that they do. "Uh" and "mm-hmm" come out as other
/// words too often.
static SAYABLE: LazyLock<[(Regex, &str); 3]> = LazyLock::new(|| {
    [
        ("^(?:u+h+|u+m+|e+r+m*)$", "Um."),
        ("^(?:h+m+|mm+)$", "Hmm."),
        ("^(?:m+h+m+|uhhuh)$", "Uh-huh."),
    ]
    .map(|(sounds, say)| (Regex::new(sounds).expect("the pattern is valid"), say))
});

/// What the voice says for a murmur. Nothing for a laugh or a sigh, which it makes a mess of: silence is better, and
/// so it is than your own voice.
pub fn sound_to_say(sound: &str) -> Option<&'static str> {
    let sound = plain(sound);
    let known = SAYABLE.iter().find(|(sounds, _)| sounds.is_match(&sound));
    known.map(|(_, say)| *say)
}

/// Whether the voice needs to have these two words together to say them well. "7:30" alone gets an "am", and
/// "$5" its "dollars" before the "million".
pub fn joined(word: &str, next: &str) -> bool {
    word.contains(|c: char| c.is_ascii_digit()) || LEANERS.contains(&plain(next).as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn laughs_and_murmurs_are_sounds() {
        for word in [
            "haha", "Hahaha!", "mm-hmm", "Mhm.", "uh", "um,", "ah", "hehe", "erm", "ugh",
        ] {
            assert!(is_sound(word), "{word}");
        }
    }

    #[test]
    fn the_voice_says_murmurs_and_leaves_out_laughs() {
        for (sound, say) in [
            ("Um", "Um."),
            ("uhhh,", "Um."),
            ("erm", "Um."),
            ("Hmm.", "Hmm."),
            ("mmm", "Hmm."),
            ("Mm-hmm.", "Uh-huh."),
            ("mhm", "Uh-huh."),
            ("uh-huh", "Uh-huh."),
        ] {
            assert!(is_sound(sound), "{sound}");
            assert_eq!(sound_to_say(sound), Some(say), "{sound}");
        }
        // "Uh-uh" means no, and must not come out as a yes.
        for sound in ["haha", "Hahaha!", "hehe", "ah", "ugh", "phew", "uh-uh", ""] {
            assert!(is_sound(sound), "{sound}");
            assert_eq!(sound_to_say(sound), None, "{sound}");
        }
        assert_eq!(sound_to_say("hello"), None);
    }

    #[test]
    fn real_words_are_not_sounds() {
        for word in [
            "he", "hi", "her", "home", "am", "a", "I", "oh", "me", "hey", "ahead", "mum",
        ] {
            assert!(!is_sound(word), "{word}");
        }
    }

    #[test]
    fn plain_drops_case_and_punctuation() {
        assert_eq!(plain("Don't,"), "dont");
    }
}
