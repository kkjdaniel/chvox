use regex_lite::Regex;
use std::sync::LazyLock;

static SOUNDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        "^(?:m+h*m+|h+m+|mhm+|u+h+|u+m+|uhhuh|uhuh|e+r+m*|a+h+|ha+h*|heh+|a?(?:h+[aeio]+){2,}h*|ugh|phew)$",
    )
    .expect("the pattern is valid")
});

const JOINERS: &[&str] = &[
    "a", "an", "the", "to", "of", "in", "on", "at", "and", "or", "but", "so", "if", "as", "for",
    "with", "from", "by", "my", "your", "his", "her", "our", "their", "its", "i", "he", "she",
    "we", "they", "you", "it", "is", "was", "are", "were", "be", "am", "this", "that", "because",
    "could", "would", "should", "can", "will", "not", "very",
];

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

/// Whether the voice needs to have these two words together to say them well. "7:30" alone gets an "am", and
/// "$5" its "dollars" before the "million".
pub fn joined(word: &str, next: &str) -> bool {
    word.contains(|c: char| c.is_ascii_digit())
        || JOINERS.contains(&plain(word).as_str())
        || LEANERS.contains(&plain(next).as_str())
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
