//! What counts as a word, a laugh, or a natural place to break.
use regex_lite::Regex;
use std::sync::LazyLock;

/// Laughs and murmurs. A voice garbles these, so your own sound is used.
/// Must not match real words: it once swallowed "he" and "hi".
static SOUNDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        "^(?:m+h*m+|h+m+|mhm+|u+h+|u+m+|uhhuh|uhuh|e+r+m*|a+h+|ha+h*|heh+|a?(?:h+[aeio]+){2,}h*|ugh|phew)$",
    )
    .expect("the pattern is valid")
});

/// A piece of speech sounds unfinished if it stops on one of these.
const JOINERS: &[&str] = &[
    "a", "an", "the", "to", "of", "in", "on", "at", "and", "or", "but", "so", "if", "as", "for",
    "with", "from", "by", "my", "your", "his", "her", "our", "their", "its", "i", "he", "she",
    "we", "they", "you", "it", "is", "was", "are", "were", "be", "am", "this", "that", "because",
    "could", "would", "should", "can", "will", "not", "very",
];

/// New thoughts usually start on one of these, so the word before is a good place to break.
const OPENERS: &[&str] = &[
    "and", "but", "so", "because", "then", "when", "while", "who", "which", "that", "if", "or",
    "although", "though", "until", "after", "before",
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

pub fn joins(word: &str) -> bool {
    JOINERS.contains(&plain(word).as_str())
}

pub fn opens(word: &str) -> bool {
    OPENERS.contains(&plain(word).as_str())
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
