//! Native Rust port of the Phonex phonetic algorithm.
//!
//! Ported line-by-line from `talisman/phonetics/phonex` as bundled by
//! hallelujahIM (`src/phonex.js`, 106 lines):
//!
//! ```text
//! Talisman phonetics/phonex
//! Link: https://github.com/Yomguithereal/talisman/blob/master/src/phonetics/phonex.js
//! License: The MIT License (MIT)
//! Copyright (c) 2016 Guillaume Plique (Yomguithereal)
//!
//! Implementation of the "Phonex" algorithm.
//! [Reference]: http://homepages.cs.ncl.ac.uk/brian.randell/Genealogy/NameMatching.pdf
//! [Article]: Lait, A. J. and B. Randell. "An Assessment of Name Matching Algorithms".
//! ```
//!
//! The port keeps the JavaScript semantics exactly, including two quirks that
//! the bundled `phonex_encoded_words.json` was generated with:
//! - the loop bound is fixed before the loop starts, and
//! - an `M`/`N` followed by `D`/`G` overwrites that next letter with itself,
//!   so `sandy` encodes like `sanny`.
//!
//! The only divergence is the degenerate case of an input that becomes empty
//! after normalisation (`""`, `"s"`, `"h"`, digits only): JavaScript returns
//! `""` or `undefined`; this port always returns an empty string.

/// Initial-letter substitutions, applied to the first character only.
const INITIALS: [(&[u8], u8); 6] = [
    (b"AEIOUY", b'A'),
    (b"BP", b'B'),
    (b"VF", b'F'),
    (b"KQC", b'C'),
    (b"JG", b'G'),
    (b"ZS", b'S'),
];

#[inline]
fn is_b_set(letter: u8) -> bool {
    matches!(letter, b'B' | b'P' | b'F' | b'V')
}

#[inline]
fn is_c_set(letter: u8) -> bool {
    matches!(
        letter,
        b'C' | b'S' | b'K' | b'G' | b'J' | b'Q' | b'X' | b'Z'
    )
}

#[inline]
fn is_vowel(letter: Option<u8>) -> bool {
    matches!(letter, Some(b'A' | b'E' | b'I' | b'O' | b'U' | b'Y'))
}

/// Computes the Phonex code of `name` (e.g. `courage` -> `C62`).
pub fn phonex(name: &str) -> String {
    // name.toUpperCase().replace(/[^A-Z]/g, "")
    let mut name: Vec<u8> = name
        .bytes()
        .filter(u8::is_ascii_alphabetic)
        .map(|byte| byte.to_ascii_uppercase())
        .collect();

    // Removing trailing S: name.replace(/S+$/, "")
    while name.last() == Some(&b'S') {
        name.pop();
    }

    // Substitution of some initials.
    if name.len() >= 2 {
        let replacement = match (name[0], name[1]) {
            (b'K', b'N') => Some(b'N'),
            (b'P', b'H') => Some(b'F'),
            (b'W', b'R') => Some(b'R'),
            _ => None,
        };
        if let Some(letter) = replacement {
            name.splice(0..2, [letter]);
        }
    }

    // Ignoring first H if present.
    if name.first() == Some(&b'H') {
        name.remove(0);
    }

    let Some(first) = name.first_mut() else {
        return String::new();
    };

    // Encoding first character.
    if let Some((_, replacement)) = INITIALS.iter().find(|(letters, _)| letters.contains(first)) {
        *first = *replacement;
    }

    let mut code: Vec<u8> = Vec::with_capacity(name.len());
    code.push(name[0]);
    let mut last = name[0];

    // `l` is captured once, exactly like `for (let i = 1, l = name.length; ...)`.
    let length = name.len();
    for i in 1..length {
        let letter = name[i];
        let next_letter = name.get(i + 1).copied();

        let mut encoding = b'0';
        if is_b_set(letter) {
            encoding = b'1';
        } else if is_c_set(letter) {
            encoding = b'2';
        } else if letter == b'D' || letter == b'T' {
            if next_letter != Some(b'C') {
                encoding = b'3';
            }
        } else if letter == b'L' {
            if is_vowel(next_letter) || i + 1 == length {
                encoding = b'4';
            }
        } else if letter == b'M' || letter == b'N' {
            if matches!(next_letter, Some(b'D' | b'G')) {
                // name = name.slice(0, i + 1) + letter + name.slice(i + 2)
                name[i + 1] = letter;
            }
            encoding = b'5';
        } else if letter == b'R' && (is_vowel(next_letter) || i + 1 == length) {
            encoding = b'6';
        }

        if encoding != last && encoding != b'0' {
            code.push(encoding);
        }
        // last = code.slice(-1)
        last = code.last().copied().unwrap_or(b'0');
    }

    // Only ASCII bytes were ever pushed.
    String::from_utf8(code).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::phonex;

    #[test]
    fn courage_family_shares_one_code() {
        assert_eq!(phonex("courage"), "C62");
        assert_eq!(phonex("kerrage"), "C62");
        assert_eq!(phonex("cerrage"), "C62");
    }

    #[test]
    fn awesome_family_shares_one_code() {
        assert_eq!(phonex("awesome"), "A25");
        assert_eq!(phonex("aosome"), "A25");
        assert_eq!(phonex("ausome"), "A25");
    }

    #[test]
    fn initial_kn_ph_wr_substitutions() {
        assert_eq!(phonex("knight"), "N23");
        assert_eq!(phonex("night"), "N23");
        assert_eq!(phonex("phone"), "F5");
        assert_eq!(phonex("fone"), "F5");
        assert_eq!(phonex("wright"), "R23");
        assert_eq!(phonex("right"), "R23");
    }

    #[test]
    fn leading_h_is_ignored() {
        assert_eq!(phonex("hello"), "A4");
        assert_eq!(phonex("ello"), "A4");
        assert_eq!(phonex("hour"), phonex("our"));
    }

    #[test]
    fn trailing_s_is_removed() {
        assert_eq!(phonex("cats"), "C3");
        assert_eq!(phonex("catsss"), "C3");
        assert_eq!(phonex("cat"), "C3");
    }

    #[test]
    fn case_and_non_letters_are_normalised() {
        assert_eq!(phonex("CoUrAgE"), "C62");
        assert_eq!(phonex("cou-rage!"), "C62");
        assert_eq!(phonex("connectivity"), phonex("conectivity"));
    }

    #[test]
    fn m_or_n_before_d_or_g_overwrites_the_next_letter() {
        // "sandy" behaves like "sanny": N(5) then N again (skipped as repeat).
        assert_eq!(phonex("sandy"), "S5");
        assert_eq!(phonex("finger"), phonex("finner"));
    }

    #[test]
    fn d_or_t_before_c_and_l_r_rules() {
        // T before C encodes nothing; L/R only before a vowel or at the end.
        assert_eq!(phonex("match"), "M2");
        assert_eq!(phonex("bell"), "B4");
        assert_eq!(phonex("bard"), "B3");
        assert_eq!(phonex("bar"), "B6");
    }

    #[test]
    fn matches_bundled_dictionary_codes() {
        // Keys sampled from phonex_encoded_words.json.
        assert_eq!(phonex("extended"), "A2353");
        assert_eq!(phonex("philadelphia"), "F431");
        assert_eq!(phonex("telegraphed"), "T42613");
        assert_eq!(phonex("print"), "B653");
        assert_eq!(phonex("usually"), "A24");
    }

    #[test]
    fn degenerate_inputs_return_empty() {
        assert_eq!(phonex(""), "");
        assert_eq!(phonex("s"), "");
        assert_eq!(phonex("sss"), "");
        assert_eq!(phonex("h"), "");
        assert_eq!(phonex("123"), "");
    }
}
