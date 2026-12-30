//! Your words, which the recogniser mostly has never heard of. It writes something that sounds the same instead, and
//! this puts them there. The recogniser can also be told of them, but then it stops early in half a sentence.
use crate::words::is_sound;
use std::collections::HashSet;
use std::sync::LazyLock;

/// How different what was heard may sound, for each sound of the longer of the two.
const MOST_DIFFERENT: f32 = 0.25;
/// The same for a real word, several words together, and a name with few sounds.
const ALMOST_ALIKE: f32 = 0.12;
const FEW: usize = 3;
/// How many words one name can be heard as, as "Mordenkainen" is as "more Denk Anon".
const MOST_SPLIT: usize = 3;
/// What it takes to leave out a sound that is hard to miss, such as an "n".
const CLEAR: f32 = 0.9;
const MARKS: [char; 6] = ['.', ',', '?', '!', ';', ':'];

/// The most common English words, from SCOWL. They are what was said, however much they sound like a name.
static COMMON: LazyLock<HashSet<&str>> =
    LazyLock::new(|| include_str!("common.txt").lines().collect());
/// Many less common ones, and well known names.
static KNOWN: LazyLock<HashSet<&str>> =
    LazyLock::new(|| include_str!("known.txt").lines().collect());

struct Name {
    written: Vec<String>,
    letters: String,
    sounds: Vec<char>,
    /// Whether it is about more than one.
    several: bool,
}

impl Name {
    /// Whether the other is the same name, or more than one of it.
    fn is_also(&self, other: &Name) -> bool {
        let more = other.letters.strip_prefix(&self.letters);
        more.is_some_and(|more| more.is_empty() || other.several && more == "s")
    }
}

#[derive(Default)]
pub struct Names(Vec<Name>);

impl Names {
    /// Takes one from each line.
    pub fn new(lines: &str) -> Self {
        let mut names: Vec<Name> = vec![];
        let mut add = |written: Vec<String>, several: bool| {
            let letters = letters(&written.concat());
            let known = names.iter().any(|name| name.letters == letters);
            if !letters.is_empty() && !known {
                let sounds = sounds(&letters);
                names.push(Name {
                    written,
                    letters,
                    sounds,
                    several,
                });
            }
        };
        for line in lines.lines() {
            let words: Vec<String> = line.split_whitespace().map(str::to_string).collect();
            let Some((last, first)) = words.split_last() else {
                continue;
            };
            add(words.clone(), false);
            add([first, &[format!("{last}s")]].concat(), true);
            // The rest of it may not have been heard yet.
            let odd = words
                .iter()
                .filter(|word| words.len() > 1 && !is_common(word));
            odd.for_each(|word| add(vec![word.clone()], false));
        }
        Self(names)
    }

    /// Puts them in place of what sounds like them. `starts` has a time for every word, or none at all.
    pub fn put(&self, words: Vec<String>, starts: Vec<f32>) -> (Vec<String>, Vec<f32>) {
        if self.0.is_empty() {
            return (words, starts);
        }
        let (mut new, mut new_starts, mut i) = (vec![], vec![], 0);
        while i < words.len() {
            let longest = MOST_SPLIT.min(words.len() - i);
            let found = (1..=longest).filter_map(|n| self.closest(&words[i..i + n]));
            let best = found.min_by(|a, b| a.0.total_cmp(&b.0));
            // In "a Taboxy", only the second word is the name.
            let best = best.filter(|(score, count, _)| {
                let later =
                    (i + 1..i + count).filter_map(|from| self.closest(&words[from..i + count]));
                later.map(|(other, ..)| other).all(|other| *score < other)
            });
            let best = best.map(|best| self.without_the_next(best, &words[i..]));
            let (count, instead) = match best {
                Some((_, count, name)) => (count, dressed(name, &words[i + count - 1])),
                None => (1, vec![words[i].clone()]),
            };
            for (k, word) in instead.into_iter().enumerate() {
                new.push(word);
                new_starts.extend(starts.get(i + k.min(count - 1)));
            }
            i += count;
        }
        (new, new_starts)
    }

    /// In "Fenria are", only the first word is Fenrir, though the two together sound more like it. A common word after
    /// a name was said, unless the name lacks a clear sound without it, as in "Tams in" for Tamsin.
    fn without_the_next<'a>(
        &'a self,
        mut found: (f32, usize, &'a Name),
        words: &[String],
    ) -> (f32, usize, &'a Name) {
        while found.1 > 1 && is_common(&words[found.1 - 1]) {
            let fewer = &words[..found.1 - 1];
            let lacks = difference(&sounds(&letters(&fewer.concat())), &found.2.sounds);
            match self.closest(fewer) {
                Some(shorter) if shorter.2.is_also(found.2) && lacks < CLEAR => found = shorter,
                _ => break,
            }
        }
        found
    }

    /// The one that these words together sound most like, if any does: how different it is, and how many words it is
    /// heard as.
    fn closest(&self, heard: &[String]) -> Option<(f32, usize, &Name)> {
        let (last, first) = heard.split_last()?;
        if first.iter().any(|word| word.ends_with(MARKS)) {
            return None;
        }
        let bare = [first, &[bare(last).to_string()]].concat();
        let letters = letters(&bare.concat());
        let sound = heard.iter().any(|word| is_sound(word));
        if sound || letters.is_empty() || bare.concat().contains(|c: char| c.is_ascii_digit()) {
            return None;
        }
        if let Some(name) = self.0.iter().find(|name| name.letters == letters) {
            return Some((0.0, heard.len(), name));
        }
        let known = |word: &String| is_common(word) || KNOWN.contains(self::letters(word).as_str());
        let all_known = bare.iter().all(known);
        if bare.iter().all(|word| is_common(word)) || all_known && bare.len() > 1 {
            return None;
        }
        let strict = all_known || bare.len() > 1;
        let sounds = sounds(&letters);
        let scores = self.0.iter().filter_map(|name| {
            let longer = sounds.len().max(name.sounds.len());
            let most = match strict || name.sounds.len() <= FEW {
                true => ALMOST_ALIKE,
                false => MOST_DIFFERENT,
            };
            let score = difference(&sounds, &name.sounds) / longer as f32;
            let score = if name.several { score + 0.05 } else { score };
            (score <= most).then_some((score, heard.len(), name))
        });
        scores.min_by(|a, b| a.0.total_cmp(&b.0))
    }
}
/// The name as it is written, with whatever came after the last word that was heard.
fn dressed(name: &Name, last: &str) -> Vec<String> {
    let mut words = name.written.clone();
    if let Some(word) = words.last_mut() {
        word.push_str(&last[bare(last).len()..]);
    }
    words
}

fn bare(word: &str) -> &str {
    let word = word.trim_end_matches(MARKS);
    word.strip_suffix("'s").unwrap_or(word)
}

fn letters(text: &str) -> String {
    let plain = text.chars().map(without_accent);
    plain
        .filter(char::is_ascii_alphabetic)
        .collect::<String>()
        .to_lowercase()
}

fn without_accent(letter: char) -> char {
    const PLAIN: [(char, &str); 14] = [
        ('a', "àáâãäåāă"),
        ('c', "çćč"),
        ('d', "ďđ"),
        ('e', "èéêëēęě"),
        ('g', "ğ"),
        ('i', "ìíîïīı"),
        ('l', "ł"),
        ('n', "ñńň"),
        ('o', "òóôõöøōő"),
        ('r', "ř"),
        ('s', "śšşș"),
        ('u', "ùúûüūůű"),
        ('y', "ýÿ"),
        ('z', "źżž"),
    ];
    let small = letter.to_lowercase().next().unwrap_or(letter);
    let found = PLAIN.iter().find(|(_, accented)| accented.contains(small));
    match found {
        Some((plain, _)) if small == letter => *plain,
        Some((plain, _)) => plain.to_ascii_uppercase(),
        None => letter,
    }
}

fn is_common(word: &str) -> bool {
    COMMON.contains(letters(word).as_str())
}

fn is_vowel(sound: char) -> bool {
    "aeiou".contains(sound.to_ascii_lowercase())
}

/// Roughly how it is said, with a letter for every sound. Several vowels together are one long sound, a capital.
fn sounds(letters: &str) -> Vec<char> {
    const SPELT: [(&str, &str); 13] = [
        ("tch", "C"),
        ("sch", "S"),
        ("ch", "C"),
        ("sh", "S"),
        ("ph", "f"),
        ("th", "0"),
        ("ck", "k"),
        ("qu", "kw"),
        ("dg", "j"),
        ("wh", "w"),
        ("gh", "g"),
        ("x", "ks"),
        ("q", "k"),
    ];
    let mut text = letters.to_string();
    for (spelt, said) in SPELT {
        text = text.replace(spelt, said);
    }
    let all: Vec<char> = text.chars().collect();
    let mut said: Vec<char> = vec![];
    for (i, &letter) in all.iter().enumerate() {
        let next = all.get(i + 1).copied();
        let before = i.checked_sub(1).map(|i| all[i]);
        let sound = match letter {
            'k' if i == 0 && next == Some('n') => continue,
            'w' if i == 0 && next == Some('r') => continue,
            'h' if before.is_some_and(is_vowel) && !next.is_some_and(is_vowel) => continue,
            'e' if next.is_none() && i > 2 && !before.is_some_and(is_vowel) => continue,
            'c' if next.is_some_and(|c| "eiy".contains(c)) => 's',
            'c' => 'k',
            'y' if i > 0 => 'i',
            _ => letter,
        };
        match said.last_mut() {
            Some(last) if is_vowel(*last) && is_vowel(sound) => *last = last.to_ascii_uppercase(),
            Some(last) if *last == sound => {}
            _ => said.push(sound),
        }
    }
    said
}

/// What it takes to turn one into the other. Vowels count for little, as names are spelt in so many ways.
fn difference(heard: &[char], name: &[char]) -> f32 {
    let mut row = vec![0.0];
    for sound in name {
        row.push(row[row.len() - 1] + left_out(*sound));
    }
    for (i, a) in heard.iter().enumerate() {
        let mut across = row[0];
        row[0] += left_out(*a);
        for (j, b) in name.iter().enumerate() {
            // People, and the recogniser, get the first sound right far more often.
            let weight = if i == 0 && j == 0 { 1.3 } else { 1.0 };
            let instead = across + mixed_up(*a, *b) * weight;
            across = row[j + 1];
            row[j + 1] = instead
                .min(across + left_out(*a))
                .min(row[j] + left_out(*b));
        }
    }
    row[name.len()]
}

fn left_out(sound: char) -> f32 {
    match sound {
        _ if is_vowel(sound) => 0.5,
        'h' | 'r' | 'd' | 't' | 'w' => 0.6,
        _ => CLEAR,
    }
}

fn mixed_up(a: char, b: char) -> f32 {
    const ALIKE: [&str; 13] = [
        "kgC", "td", "pb", "fv", "sSCj", "mn", "0tfds", "zsS", "lr", "wv", "jg", "bv", "tC",
    ];
    match (is_vowel(a), is_vowel(b)) {
        _ if a == b => 0.0,
        (true, true) if a.eq_ignore_ascii_case(&b) => 0.15,
        (true, true) => 0.35,
        (true, false) | (false, true) => 1.1,
        _ if ALIKE.iter().any(|all| all.contains(a) && all.contains(b)) => 0.5,
        _ => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(names: &str, heard: &str) -> String {
        let heard = heard.split_whitespace().map(str::to_string).collect();
        Names::new(names).put(heard, vec![]).0.join(" ")
    }

    #[test]
    fn what_sounds_like_your_words_becomes_them() {
        let names = "Strahd\nKaelith\n  tabaxi \r\n\nWaterdeep\nMordenkainen\nEldritch Blast";
        for (heard, wanted) in [
            ("I told Strad to wait.", "I told Strahd to wait."),
            ("Strad, Strod's and strahd!", "Strahd, Strahd's and Strahd!"),
            ("Is Keleth here?", "Is Kaelith here?"),
            ("two Taboxies and a Taboxy", "two tabaxis and a tabaxi"),
            ("In Water Deep, we rest.", "In Waterdeep, we rest."),
            ("Ask more Denkanin about it", "Ask Mordenkainen about it"),
            ("I cast Eldridge Blast twice", "I cast Eldritch Blast twice"),
            ("I cast Eldridge", "I cast Eldritch"),
        ] {
            assert_eq!(put(names, heard), wanted);
        }
    }

    #[test]
    fn the_word_after_a_name_stays() {
        let names = "Fenrir\nKaelith\nTamsin\nWaterdeep\nMordenkainen";
        for (heard, wanted) in [
            (
                "Keleth and Fenria are with me",
                "Kaelith and Fenrir are with me",
            ),
            ("Fenria, are you there?", "Fenrir, are you there?"),
            ("Fenria or Keleth", "Fenrir or Kaelith"),
            ("Get Tams in and run", "Get Tamsin and run"),
            (
                "In Water Deep are more Denkanin",
                "In Waterdeep are Mordenkainen",
            ),
        ] {
            assert_eq!(put(names, heard), wanted);
        }
    }

    #[test]
    fn what_you_really_said_stays() {
        let names = "Kael\nIo\nMim\nKobold\nStrahd\nWaterdeep";
        for heard in [
            "Call me, I will kill the coal fire in the cool hall.",
            "I owe you, um, mm-hmm, 20 coins.",
            "A strong street, straight on. We stood in the water, deep down.",
            "It cost $5.50 at 7:30.",
            "",
        ] {
            assert_eq!(put(names, heard), heard);
        }
        for names in ["", " \n\n", "東京\n🎲\n42", "- '."] {
            assert_eq!(put(names, "Strad was here"), "Strad was here", "{names}");
        }
        assert_eq!(put("Zoë\nÉowyn", "Zoe met Eowin"), "Zoë met Éowyn");
    }

    #[test]
    fn every_word_keeps_a_time() {
        let names = Names::new("Waterdeep\nEldritch Blast\nVan Helsing");
        let heard = [
            "In",
            "Water",
            "Deep",
            "Vanhelsing",
            "cast",
            "Eldridge",
            "Blast.",
        ];
        let heard = heard.map(str::to_string).to_vec();
        let starts = vec![0.0, 0.5, 0.8, 1.2, 1.9, 2.2, 2.6];
        let (words, times) = names.put(heard.clone(), starts);
        let wanted = "In Waterdeep Van Helsing cast Eldritch Blast.";
        assert_eq!(words.join(" "), wanted);
        assert_eq!(times, [0.0, 0.5, 1.2, 1.2, 1.9, 2.2, 2.6]);
        assert!(names.put(heard, vec![]).1.is_empty());
    }
}
