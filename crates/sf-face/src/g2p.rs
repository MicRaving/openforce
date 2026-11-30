// SPDX-License-Identifier: GPL-3.0-or-later
//! English letters to mouth classes (FACE-01-12, FACE-02-04): a small rule-based
//! grapheme-to-phoneme pass over a line's text, meant only to say *which mouth shapes come in
//! which order*, not to pronounce. Everything here is ours: the rules are the usual English
//! spelling patterns, the exception list is the common words the patterns get wrong, and the
//! classes are the analyser's eighteen [`Class`]es (FACE-02-04; FACE-01 had eleven).
//!
//! A word becomes a string of one-letter codes, then [`Token`]s:
//!
//! | code | sound | class |
//! |---|---|---|
//! | `p b` | stop | [`Class::Mbp`] (closure) |
//! | `m` | nasal | [`Class::Mbp`] (closure) |
//! | `f v` | fricative | [`Class::Fv`] |
//! | `T` | th | [`Class::Th`] |
//! | `s z` | fricative | [`Class::Sz`] |
//! | `S` | sh, ch, j | [`Class::Sh`] |
//! | `d t` | stop | [`Class::Tdn`] |
//! | `n` | nasal | [`Class::Tdn`] |
//! | `k g` | stop | [`Class::Kg`] |
//! | `l` | liquid | [`Class::L`] |
//! | `r` | liquid | [`Class::R`] |
//! | `w` / `y` | glide | [`Class::W`] / [`Class::Iy`] |
//! | `A Q E I O U R` | vowel | [`Class::Aa`] / `Ae` / `Eh` / `Iy` / `Oh` / `Uw` / `Er` |
//!
//! `h` is dropped (it shows nothing on the lips). Text that is a stage direction (in brackets) or
//! has no letters gives no tokens, and the caller falls back to the audio alone.

use crate::track::Class;

/// How a sound is produced, which decides what it looks like in the audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Manner {
    Vowel,
    Glide,
    /// A stop: a closure (silence or a quiet dip) then a burst.
    Stop,
    /// A nasal: voiced murmur with the energy below 900 Hz.
    Nasal,
    Fricative,
    /// L and R: vowel-like, quieter.
    Liquid,
}

/// One expected sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Phone {
    pub class: Class,
    pub manner: Manner,
}

impl Phone {
    /// Does the mouth close for this sound (P, B, M)?
    pub fn is_closure(self) -> bool {
        self.class == Class::Mbp
    }
    /// Is it a vowel (or a vowel-like glide) that rounds the lips?
    pub fn is_rounded(self) -> bool {
        matches!(self.class, Class::Uw | Class::Oh | Class::W | Class::Er)
    }
}

/// How long a gap in the speech is expected to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pause {
    /// Between two words (often none at all).
    Word,
    /// A comma, dash, semicolon.
    Comma,
    /// A full stop, question mark, exclamation, ellipsis.
    Sentence,
}

/// An element of the expected sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Phone(Phone),
    Pause(Pause),
}

/// The letters of a text that are meant to be spoken: parenthesised or bracketed passages are
/// stage directions or captions of an action and are dropped; curly quotes become plain ones.
pub fn spoken(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0u32;
    for ch in text.chars() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            '\u{2019}' | '\u{2018}' => out.push('\''),
            '\u{2026}' => out.push_str("..."),
            '\u{2013}' | '\u{2014}' => out.push_str(" - "),
            c => out.push(c),
        }
    }
    out
}

/// The expected sequence of a line's text, words separated by [`Pause`] tokens (punctuation sets
/// the pause's length). Empty when there is nothing to say.
pub fn tokens(text: &str) -> Vec<Token> {
    let text = spoken(text);
    let mut out: Vec<Token> = Vec::new();
    let mut word = String::new();
    let mut gap = Pause::Word;
    let mut spoke = false;
    let flush = |word: &mut String, out: &mut Vec<Token>, gap: &mut Pause, spoke: &mut bool| {
        if word.is_empty() {
            return;
        }
        let codes = word_codes(word);
        word.clear();
        if codes.is_empty() {
            return;
        }
        if *spoke {
            out.push(Token::Pause(*gap));
        }
        *gap = Pause::Word;
        *spoke = true;
        out.extend(codes.chars().filter_map(phone_of).map(Token::Phone));
    };
    for ch in text.chars() {
        if ch.is_ascii_alphabetic() {
            word.push(ch.to_ascii_lowercase());
        } else if ch == '\'' {
            // Contractions are one word: "don't" is spelt without the apostrophe.
        } else {
            flush(&mut word, &mut out, &mut gap, &mut spoke);
            match ch {
                '.' | '!' | '?' => gap = gap.max(Pause::Sentence),
                ',' | ';' | ':' | '-' => gap = gap.max(Pause::Comma),
                _ => {}
            }
        }
    }
    flush(&mut word, &mut out, &mut gap, &mut spoke);
    out
}

/// The number of closures (P, B, M sounds) the text asks for.
pub fn closure_count(tokens: &[Token]) -> usize {
    tokens
        .iter()
        .filter(|t| matches!(t, Token::Phone(p) if p.is_closure()))
        .count()
}

fn phone_of(code: char) -> Option<Phone> {
    let (class, manner) = match code {
        'p' | 'b' => (Class::Mbp, Manner::Stop),
        'm' => (Class::Mbp, Manner::Nasal),
        'f' | 'v' => (Class::Fv, Manner::Fricative),
        'T' => (Class::Th, Manner::Fricative),
        's' | 'z' => (Class::Sz, Manner::Fricative),
        'S' => (Class::Sh, Manner::Fricative),
        'd' | 't' => (Class::Tdn, Manner::Stop),
        'n' => (Class::Tdn, Manner::Nasal),
        'k' | 'g' => (Class::Kg, Manner::Stop),
        'l' => (Class::L, Manner::Liquid),
        'r' => (Class::R, Manner::Liquid),
        'w' => (Class::W, Manner::Glide),
        'y' => (Class::Iy, Manner::Glide),
        'A' => (Class::Aa, Manner::Vowel),
        'Q' => (Class::Ae, Manner::Vowel),
        'E' => (Class::Eh, Manner::Vowel),
        'I' => (Class::Iy, Manner::Vowel),
        'O' => (Class::Oh, Manner::Vowel),
        'U' => (Class::Uw, Manner::Vowel),
        'R' => (Class::Er, Manner::Vowel),
        _ => return None,
    };
    Some(Phone { class, manner })
}

/// Words the spelling rules get wrong, as code strings.
fn exception(w: &str) -> Option<&'static str> {
    Some(match w {
        "the" => "TE",
        "a" => "A",
        "of" => "Av",
        "to" | "too" | "two" => "tU",
        "do" => "dU",
        "you" => "yU",
        "your" | "youre" => "yOr",
        "youll" => "yUl",
        "youve" => "yUv",
        "i" => "AI",
        "im" => "AIm",
        "ive" => "AIv",
        "ill" => "AIl",
        "are" => "Ar",
        "was" => "wAz",
        "were" | "where" | "weve" => "wEr",
        "one" => "wAn",
        "once" => "wAns",
        "who" => "U",
        "whom" => "Um",
        "whose" => "Uz",
        "have" => "Qv",
        "has" => "Qz",
        "said" => "sEd",
        "says" => "sEz",
        "come" => "kAm",
        "comes" => "kAmz",
        "some" => "sAm",
        "love" => "lAv",
        "above" => "AbAv",
        "does" => "dAz",
        "done" => "dAn",
        "none" => "nAn",
        "other" | "others" => "ATEr",
        "another" => "AnATEr",
        "mother" => "mATEr",
        "brother" => "brATEr",
        "month" => "mAnT",
        "money" => "mAnI",
        "son" => "sAn",
        "nothing" => "nATIn",
        "something" => "sAmTIn",
        "anything" => "EnITIn",
        "everything" => "EvrITIn",
        "would" | "wood" => "wUd",
        "could" => "kUd",
        "should" => "SUd",
        "put" => "pUt",
        "push" => "pUS",
        "pull" => "pUl",
        "full" => "fUl",
        "good" => "gUd",
        "book" => "bUk",
        "look" => "lUk",
        "took" => "tUk",
        "foot" => "fUt",
        "blood" => "blAd",
        "flood" => "flAd",
        "door" => "dOr",
        "floor" => "flOr",
        "poor" => "pUr",
        "four" | "for" => "fOr",
        "or" => "Or",
        "more" => "mOr",
        "before" => "bIfOr",
        "their" | "there" | "theyre" => "TEr",
        "they" => "TEI",
        "them" => "TEm",
        "then" => "TEn",
        "this" => "TIs",
        "that" | "thats" => "TEt",
        "with" => "wIT",
        "what" | "whats" => "wAt",
        "when" => "wEn",
        "which" => "wIS",
        "why" => "wAI",
        "how" => "AU",
        "now" => "nAU",
        "know" => "nOU",
        "people" => "pIpl",
        "been" => "bIn",
        "want" => "wAnt",
        "water" => "wOtEr",
        "war" => "wOr",
        "walk" => "wOk",
        "talk" => "tOk",
        "also" => "OlsO",
        "always" => "Olwez",
        "because" => "bIkOz",
        "though" => "TOU",
        "through" => "TrU",
        "thought" => "TOt",
        "ought" => "Ot",
        "bought" => "bOt",
        "brought" => "brOt",
        "caught" => "kOt",
        "taught" => "tOt",
        "daughter" => "dOtEr",
        "laugh" => "lEf",
        "enough" => "InAf",
        "eye" | "eyes" => "AI",
        "die" => "dAI",
        "lie" => "lAI",
        "tie" => "tAI",
        "pie" => "pAI",
        "give" | "gives" => "gIv",
        "live" | "lives" => "lIv",
        "gone" => "gOn",
        "move" => "mUv",
        "prove" => "prUv",
        "friend" | "friends" => "frEnd",
        "heart" => "hArt",
        "earth" => "ErT",
        "learn" => "lErn",
        "great" => "grEI",
        "break" => "brEIk",
        "head" => "hEd",
        "dead" => "dEd",
        "death" => "dET",
        "breath" => "brET",
        "bread" => "brEd",
        "ready" => "rEdI",
        "key" => "kI",
        "very" => "vErI",
        "every" => "EvrI",
        "instead" => "InstEd",
        "weapon" | "weapons" => "wEpEn",
        "get" | "gets" | "forget" | "together" | "begin" | "girl" | "gift" => return None,
        "dont" => "dOUnt",
        "cant" => "kEnt",
        "wont" => "wOUnt",
        "its" => "Its",
        "lets" => "lEts",
        "hes" => "Iz",
        "shes" => "SIz",
        "he" => "I",
        "she" => "SI",
        "be" => "bI",
        "me" => "mI",
        "we" => "wI",
        "my" => "mAI",
        "by" => "bAI",
        "try" => "trAI",
        "no" => "nOU",
        "go" => "gOU",
        "so" => "sOU",
        _ => return None,
    })
}

fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u')
}

/// The letter `k` places after `i`, or NUL.
fn at(c: &[char], k: usize) -> char {
    c.get(k).copied().unwrap_or('\0')
}

/// Is `rest` a vowel followed by a rhotic `r` that ends the syllable (`er`, `ir`, `ur` before a
/// consonant or the word's end)? "her" and "bird" are one ER vowel, "here" and "fury" are not.
fn rhotic(rest: &str) -> bool {
    let mut c = rest.chars();
    let _vowel = c.next();
    let r = c.next();
    let after = c.next();
    r == Some('r') && after.is_none_or(|x| !is_vowel(x))
}

/// Is the vowel at `i` long by the silent-e rule: vowel, one consonant, `e`, then the word's end
/// (or `s`/`d`/`r`)?
fn magic_e(c: &[char], i: usize) -> bool {
    let n = c.len();
    let mid = at(c, i + 1);
    mid != '\0'
        && !is_vowel(mid)
        && at(c, i + 2) == 'e'
        && (i + 3 >= n || (i + 4 == n && matches!(at(c, i + 3), 's' | 'd' | 'r')))
}

/// A word (lower-case letters only) as a code string.
pub fn word_codes(w: &str) -> String {
    if let Some(e) = exception(w) {
        return e.to_string();
    }
    let c: Vec<char> = w.chars().collect();
    let n = c.len();
    let mut out = String::new();
    let mut i = 0;
    while i < n {
        let rest: String = c.iter().skip(i).collect();
        let prev = if i > 0 { at(&c, i - 1) } else { '\0' };
        let (codes, used) = rule(&rest, prev, i == 0, magic_e(&c, i), n, i);
        out.push_str(codes);
        i += used.max(1);
    }
    out
}

/// One spelling rule at the start of `rest`: the codes and the letters consumed. `n`/`i` are the
/// word length and the position.
fn rule(
    rest: &str,
    prev: char,
    start: bool,
    magic: bool,
    n: usize,
    i: usize,
) -> (&'static str, usize) {
    let left = n - i;
    let first = rest.chars().next().unwrap_or('\0');
    let next = rest.chars().nth(1).unwrap_or('\0');
    let sw = |p: &str| rest.starts_with(p);
    // Clusters first.
    if left >= 4 && (sw("tion") || sw("sion")) {
        return ("Sn", 4);
    }
    if left >= 5 && (sw("cious") || sw("tious")) {
        return ("SAs", 5);
    }
    if sw("sch") {
        return ("sk", 3);
    }
    if sw("tch") {
        return ("S", 3);
    }
    if sw("dge") {
        return ("dS", 3);
    }
    if sw("ch") || sw("sh") {
        return ("S", 2);
    }
    if sw("th") {
        return ("T", 2);
    }
    if sw("ph") {
        return ("f", 2);
    }
    if sw("ck") {
        return ("k", 2);
    }
    if sw("wh") && start {
        return ("w", 2);
    }
    if (sw("kn") || sw("gn")) && start {
        return ("n", 2);
    }
    if sw("wr") && start {
        return ("r", 2);
    }
    if sw("ng") {
        return ("n", 2);
    }
    if sw("gh") && !start {
        return ("", 2);
    }
    if sw("mb") && left == 2 {
        return ("m", 2);
    }
    if sw("qu") {
        return ("kw", 2);
    }
    // Doubled consonants sound once.
    if first == prev && !is_vowel(first) {
        return ("", 1);
    }
    match first {
        'a' => {
            if sw("ai") || sw("ay") {
                ("EI", 2)
            } else if sw("au") || sw("aw") {
                ("O", 2)
            } else if sw("all") || sw("alk") || sw("alt") {
                ("O", 1)
            } else if magic {
                ("EI", 1)
            } else if next == 'r' || left == 1 {
                ("A", 1)
            } else {
                ("Q", 1)
            }
        }
        'e' => {
            if sw("ee") {
                ("I", 2)
            } else if sw("ea") {
                let after = rest.get(2..).unwrap_or("");
                if after.starts_with('d') || after.starts_with("th") || after.starts_with("lth") {
                    ("E", 2)
                } else {
                    ("I", 2)
                }
            } else if sw("ei") || sw("ey") {
                ("EI", 2)
            } else if sw("eu") || sw("ew") {
                ("U", 2)
            } else if sw("er") && rhotic(rest) {
                ("R", 2)
            } else if left == 1 && !is_vowel(prev) && n > 2 {
                ("", 1)
            } else if left == 2 && next == 's' && !is_vowel(prev) {
                if matches!(prev, 's' | 'z' | 'x' | 'c' | 'g') {
                    ("Es", 2)
                } else {
                    ("s", 2)
                }
            } else if left == 2 && next == 'd' && !is_vowel(prev) {
                if matches!(prev, 't' | 'd') {
                    ("Ed", 2)
                } else {
                    ("d", 2)
                }
            } else if magic || left == 1 {
                ("I", 1)
            } else {
                ("E", 1)
            }
        }
        'i' => {
            if sw("igh") {
                ("AI", 3)
            } else if sw("ie") {
                if left == 2 {
                    ("AI", 2)
                } else {
                    ("I", 2)
                }
            } else if magic || sw("ind") || sw("ild") {
                ("AI", 1)
            } else if sw("ir") && rhotic(rest) {
                ("R", 2)
            } else if next == 'r' {
                ("E", 1)
            } else {
                ("I", 1)
            }
        }
        'o' => {
            if sw("oa") {
                ("OU", 2)
            } else if sw("oi") || sw("oy") {
                ("OI", 2)
            } else if sw("oo") {
                ("U", 2)
            } else if sw("ou") {
                ("AU", 2)
            } else if sw("ow") {
                if left == 2 && n >= 3 {
                    ("OU", 2)
                } else {
                    ("AU", 2)
                }
            } else if sw("oe") {
                ("O", 2)
            } else if magic || sw("old") || sw("olt") || sw("ost") || sw("oll") {
                ("OU", 1)
            } else if next == 'r' {
                ("O", 1)
            } else if left == 1 && n >= 2 {
                ("OU", 1)
            } else {
                ("A", 1)
            }
        }
        'u' => {
            if sw("ue") || sw("ui") {
                ("U", 2)
            } else if sw("ur") && rhotic(rest) {
                ("R", 2)
            } else if magic {
                ("U", 1)
            } else {
                ("A", 1)
            }
        }
        'y' => {
            if start || is_vowel(next) {
                ("y", 1)
            } else if left == 1 {
                if n >= 3 {
                    ("I", 1)
                } else {
                    ("AI", 1)
                }
            } else {
                ("I", 1)
            }
        }
        'c' => {
            if matches!(next, 'e' | 'i' | 'y') {
                ("s", 1)
            } else {
                ("k", 1)
            }
        }
        'g' => {
            if matches!(next, 'e' | 'i' | 'y') {
                ("S", 1)
            } else {
                ("g", 1)
            }
        }
        'x' => ("ks", 1),
        'j' => ("S", 1),
        'z' | 's' => ("s", 1),
        'h' => ("", 1),
        'b' => ("b", 1),
        'p' => ("p", 1),
        'm' => ("m", 1),
        'f' => ("f", 1),
        'v' => ("v", 1),
        'd' => ("d", 1),
        't' => ("t", 1),
        'k' => ("k", 1),
        'n' => ("n", 1),
        'l' => ("l", 1),
        'r' => ("r", 1),
        'w' => ("w", 1),
        _ => ("", 1),
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use super::*;

    fn classes(text: &str) -> Vec<&'static str> {
        tokens(text)
            .into_iter()
            .map(|t| match t {
                Token::Phone(p) => p.class.label(),
                Token::Pause(_) => "_",
            })
            .collect()
    }

    #[test]
    fn labials_are_found() {
        let t = tokens("A map of Bob's plump palm");
        // map(m,p) Bob's(b,b) plump(p,m,p) palm(p,m)
        assert_eq!(closure_count(&t), 9);
    }

    #[test]
    fn silent_letters_drop() {
        assert_eq!(word_codes("knight"), "nAIt");
        assert_eq!(word_codes("lamb"), "lQm");
        assert_eq!(word_codes("make"), "mEIk");
    }

    #[test]
    fn the_eighteen_classes_are_spelt() {
        // The sounds FACE-01's eleven visemes could not tell apart.
        assert_eq!(word_codes("think"), "TInk");
        assert_eq!(word_codes("the"), "TE");
        assert_eq!(word_codes("cat"), "kQt");
        assert_eq!(word_codes("her"), "R");
        assert_eq!(word_codes("bird"), "bRd");
        assert_eq!(word_codes("turn"), "tRn");
        assert_eq!(word_codes("here"), "Ir"); // magic e, not ER
        assert_eq!(word_codes("lemon"), "lEmAn");
        assert_eq!(word_codes("key"), "kI");
        let k: Vec<&'static str> = classes("thin cat her");
        assert!(
            k.contains(&"TH") && k.contains(&"AE") && k.contains(&"ER"),
            "{k:?}"
        );
    }

    #[test]
    fn stage_directions_are_not_spoken() {
        assert!(tokens("(The gate is locked.)").is_empty());
        assert!(tokens("   ...  ").is_empty());
        assert!(!tokens("Hello (aside) there").is_empty());
    }

    #[test]
    fn punctuation_sets_pauses() {
        let t = tokens("Go, now. Wait");
        let pauses: Vec<Pause> = t
            .iter()
            .filter_map(|t| match t {
                Token::Pause(p) => Some(*p),
                Token::Phone(_) => None,
            })
            .collect();
        assert_eq!(pauses, vec![Pause::Comma, Pause::Sentence]);
    }

    #[test]
    fn rounded_vowels_and_apostrophes() {
        assert!(classes("you").contains(&"UW"));
        assert!(classes("don't").contains(&"OH"));
        assert_eq!(tokens("don't"), tokens("dont"));
    }

    #[test]
    fn every_ascii_word_terminates_and_stays_sane() {
        for w in [
            "rhythm", "xyzzy", "queue", "aaaa", "eeeee", "a", "", "ghgh", "tion",
        ] {
            let _ = word_codes(w);
        }
    }
}
