//! Spelling suggestions: Phonex sound-alike buckets + offline SymSpell.
//!
//! Mirrors `ConversionEngine.mm`:
//! - `phonex_encoded_words.json` maps a Phonex code to the dictionary words
//!   sharing it; a typo's bucket is filtered to Damerau-Levenshtein distance
//!   `<= 3` and stably sorted by distance (`sortByDamerauLevenshteinDistance`);
//! - `NSSpellChecker` guesses are replaced by [`SymSpell`] (distance `<= 2`).

use std::collections::HashMap;
use std::path::Path;

use crate::distance::bounded_damerau_levenshtein;
use crate::error::EngineResult;
use crate::phonex::phonex;
use crate::prefix_index::PrefixIndex;
use crate::symspell::{SymSpell, DEFAULT_MAX_EDIT_DISTANCE, DEFAULT_PREFIX_LENGTH};

/// Maximum distance kept from a phonetic bucket (upstream uses 3).
pub const PHONEX_MAX_DISTANCE: usize = 3;
/// Default number of most frequent words indexed by SymSpell.
pub const DEFAULT_SYMSPELL_VOCABULARY: usize = 80_000;

/// Compact Phonex code -> words map.
///
/// All words live in one arena; each bucket is a `(first_span, count)` slice of
/// `spans`, so the ~1 MB JSON costs roughly its own size in memory.
#[derive(Debug, Default)]
pub struct PhonexIndex {
    arena: String,
    spans: Vec<(u32, u32)>,
    buckets: HashMap<Box<str>, (u32, u32)>,
}

impl PhonexIndex {
    /// Parses the `{ "code": ["word", ...], ... }` JSON document.
    pub fn from_json_str(json: &str) -> EngineResult<Self> {
        let parsed: HashMap<String, Vec<String>> = serde_json::from_str(json)?;
        let mut index = Self {
            arena: String::with_capacity(json.len() / 2),
            spans: Vec::new(),
            buckets: HashMap::with_capacity(parsed.len()),
        };
        for (code, words) in parsed {
            let first = index.spans.len() as u32;
            for word in &words {
                let start = index.arena.len() as u32;
                index.arena.push_str(word);
                index.spans.push((start, word.len() as u32));
            }
            index
                .buckets
                .insert(code.into_boxed_str(), (first, words.len() as u32));
        }
        index.arena.shrink_to_fit();
        index.spans.shrink_to_fit();
        Ok(index)
    }

    /// Reads and parses `phonex_encoded_words.json`.
    pub fn load(path: &Path) -> EngineResult<Self> {
        let json = std::fs::read_to_string(path)?;
        Self::from_json_str(&json)
    }

    /// Number of codes.
    pub fn len(&self) -> usize {
        self.buckets.len()
    }

    /// `true` when no code is loaded.
    pub fn is_empty(&self) -> bool {
        self.buckets.is_empty()
    }

    /// Approximate heap footprint in bytes.
    pub fn memory_bytes(&self) -> usize {
        let keys: usize = self.buckets.keys().map(|key| key.len() + 24).sum();
        self.arena.capacity() + self.spans.capacity() * 8 + keys
    }

    /// Words stored under `code`, in file order (most frequent first).
    pub fn bucket(&self, code: &str) -> impl Iterator<Item = &str> + '_ {
        let (first, count) = self.buckets.get(code).copied().unwrap_or((0, 0));
        let spans = self
            .spans
            .get(first as usize..(first + count) as usize)
            .unwrap_or(&[]);
        spans.iter().map(move |&(start, length)| {
            self.arena
                .get(start as usize..(start + length) as usize)
                .unwrap_or("")
        })
    }

    /// Sound-alike words of `input`: its Phonex bucket filtered to OSA distance
    /// `<= PHONEX_MAX_DISTANCE`, stably sorted by distance, excluding `input`.
    /// Like upstream, inputs of 3 letters or fewer yield nothing.
    pub fn sound_alikes(&self, input: &str) -> Vec<(&str, usize)> {
        if input.chars().count() <= 3 {
            return Vec::new();
        }
        let code = phonex(input);
        let mut matches: Vec<(&str, usize)> = self
            .bucket(&code)
            .filter(|word| *word != input)
            .filter_map(|word| {
                bounded_damerau_levenshtein(input, word, PHONEX_MAX_DISTANCE)
                    .map(|distance| (word, distance))
            })
            .collect();
        matches.sort_by_key(|(_, distance)| *distance); // stable, like NSSortDescriptor
        matches
    }
}

/// Where a spelling suggestion came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionKind {
    /// SymSpell edit-distance correction.
    SymSpell,
    /// Phonex sound-alike.
    Phonex,
}

/// A merged spelling suggestion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpellingSuggestion {
    pub word: String,
    pub distance: usize,
    pub frequency: u64,
    pub kind: SuggestionKind,
}

/// Phonex + SymSpell spelling corrector.
#[derive(Debug, Default)]
pub struct SpellChecker {
    phonex: PhonexIndex,
    symspell: SymSpell,
}

impl SpellChecker {
    /// Combines a loaded Phonex index with a built SymSpell index.
    pub fn new(phonex: PhonexIndex, symspell: SymSpell) -> Self {
        Self { phonex, symspell }
    }

    /// Builds SymSpell over the `vocabulary` most frequent words of `index`.
    pub fn build(phonex: PhonexIndex, index: &PrefixIndex, vocabulary: usize) -> Self {
        let mut ranked: Vec<u32> = (0..index.len() as u32).collect();
        if ranked.len() > vocabulary {
            ranked.select_nth_unstable_by(vocabulary.saturating_sub(1), |a, b| {
                index
                    .frequency(*b as usize)
                    .cmp(&index.frequency(*a as usize))
            });
            ranked.truncate(vocabulary);
        }
        let symspell = SymSpell::build(
            ranked
                .iter()
                .map(|&i| (index.word(i as usize), index.frequency(i as usize))),
            DEFAULT_MAX_EDIT_DISTANCE,
            DEFAULT_PREFIX_LENGTH,
        );
        Self { phonex, symspell }
    }

    /// The Phonex index.
    pub fn phonex_index(&self) -> &PhonexIndex {
        &self.phonex
    }

    /// The SymSpell index.
    pub fn symspell(&self) -> &SymSpell {
        &self.symspell
    }

    /// Approximate heap footprint in bytes.
    pub fn memory_bytes(&self) -> usize {
        self.phonex.memory_bytes() + self.symspell.memory_bytes()
    }

    /// Merged corrections for the lower-case `input`, excluding `input` itself.
    ///
    /// SymSpell (distance `<= 2`) and Phonex (distance `<= 3`) results are
    /// ranked together by `(distance, frequency desc)`; on a tie SymSpell wins.
    /// `frequency_of` supplies frequencies for Phonex words.
    pub fn suggest(
        &self,
        input: &str,
        limit: usize,
        frequency_of: impl Fn(&str) -> u64,
    ) -> Vec<SpellingSuggestion> {
        if input.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut merged: Vec<SpellingSuggestion> = self
            .symspell
            .lookup(input, DEFAULT_MAX_EDIT_DISTANCE, limit * 2)
            .into_iter()
            .filter(|suggestion| suggestion.distance > 0)
            .map(|suggestion| SpellingSuggestion {
                word: suggestion.word.to_owned(),
                distance: suggestion.distance,
                frequency: suggestion.frequency,
                kind: SuggestionKind::SymSpell,
            })
            .collect();
        for (word, distance) in self.phonex.sound_alikes(input).into_iter().take(limit * 2) {
            if merged.iter().any(|existing| existing.word == word) {
                continue;
            }
            merged.push(SpellingSuggestion {
                word: word.to_owned(),
                distance,
                frequency: frequency_of(word),
                kind: SuggestionKind::Phonex,
            });
        }
        merged.sort_by(|a, b| {
            a.distance
                .cmp(&b.distance)
                .then(b.frequency.cmp(&a.frequency))
        });
        merged.truncate(limit);
        merged
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"{
        "C62": ["carriage", "courage", "garage", "cherokee"],
        "C52313": ["connectivity"],
        "A25": ["awesome", "assume"]
    }"#;

    fn checker() -> SpellChecker {
        let index = PrefixIndex::from_entries([
            ("courage", 6_352_530u64),
            ("carriage", 3_000_000),
            ("connectivity", 10_113_914),
            ("awesome", 9_000_000),
            ("assume", 8_000_000),
            ("algorithm", 16_455_284),
            ("definitely", 15_922_257),
        ]);
        let phonex = PhonexIndex::from_json_str(JSON).unwrap_or_default();
        SpellChecker::build(phonex, &index, 1_000)
    }

    #[test]
    fn parses_compact_buckets() {
        let phonex = PhonexIndex::from_json_str(JSON).unwrap_or_default();
        assert_eq!(phonex.len(), 3);
        let words: Vec<&str> = phonex.bucket("C62").collect();
        assert_eq!(words, ["carriage", "courage", "garage", "cherokee"]);
        assert_eq!(phonex.bucket("ZZZ").count(), 0);
        assert!(PhonexIndex::from_json_str("not json").is_err());
    }

    #[test]
    fn sound_alikes_filter_and_sort_by_distance() {
        let phonex = PhonexIndex::from_json_str(JSON).unwrap_or_default();
        let kerrage: Vec<&str> = phonex
            .sound_alikes("kerrage")
            .iter()
            .map(|(w, _)| *w)
            .collect();
        assert!(kerrage.contains(&"courage"), "{kerrage:?}");
        assert!(!kerrage.contains(&"cherokee"));
        let cerrage: Vec<&str> = phonex
            .sound_alikes("cerrage")
            .iter()
            .map(|(w, _)| *w)
            .collect();
        assert!(cerrage.contains(&"courage"), "{cerrage:?}");
        // The input itself is never suggested; short inputs are skipped.
        assert!(phonex
            .sound_alikes("courage")
            .iter()
            .all(|(w, _)| *w != "courage"));
        assert!(phonex.sound_alikes("cor").is_empty());
    }

    #[test]
    fn merged_suggestions() {
        let checker = checker();
        let freq = |_: &str| 0;
        let first = |input: &str| {
            checker
                .suggest(input, 5, freq)
                .first()
                .map(|s| s.word.clone())
        };
        assert_eq!(first("conectivity").as_deref(), Some("connectivity"));
        assert_eq!(first("algoritm").as_deref(), Some("algorithm"));
        assert_eq!(first("definately").as_deref(), Some("definitely"));
        let aosome: Vec<String> = checker
            .suggest("aosome", 5, freq)
            .into_iter()
            .map(|s| s.word)
            .collect();
        assert!(aosome.contains(&"awesome".to_owned()), "{aosome:?}");
        let kerrage = checker.suggest("kerrage", 5, freq);
        assert!(kerrage
            .iter()
            .any(|s| s.word == "courage" && s.kind == SuggestionKind::Phonex));
        assert!(checker
            .suggest("connectivity", 5, freq)
            .iter()
            .all(|s| s.word != "connectivity"));
    }
}
