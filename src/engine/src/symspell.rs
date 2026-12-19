//! Offline SymSpell (symmetric delete) spelling correction.
//!
//! Replaces macOS `NSSpellChecker` with a pure-Rust, data-local corrector.
//!
//! Memory layout: instead of a `HashMap<String, Vec<word>>` of delete strings
//! (hundreds of MB for a large vocabulary) every delete of a word's first
//! `prefix_length` bytes is reduced to a 32-bit FNV-1a hash and packed with the
//! word index into one sorted `Vec<u64>` (`hash << 32 | word_index`). Hash
//! collisions can only add false candidates, and every candidate is verified
//! with a real bounded OSA distance, so results stay exact.
//!
//! Deletes are hashed by skipping byte positions directly, so neither the build
//! nor a lookup allocates a string per delete.

use crate::distance::bounded_damerau_levenshtein;

/// Default maximum edit distance.
pub const DEFAULT_MAX_EDIT_DISTANCE: usize = 2;
/// Default SymSpell prefix length.
pub const DEFAULT_PREFIX_LENGTH: usize = 7;
/// Hard cap on the supported edit distance (keeps delete fan-out bounded).
const MAX_SUPPORTED_DISTANCE: usize = 3;

/// One correction candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SymSpellSuggestion<'a> {
    pub word: &'a str,
    pub distance: usize,
    pub frequency: u64,
}

/// Symmetric-delete index over a vocabulary.
#[derive(Debug, Default)]
pub struct SymSpell {
    max_distance: usize,
    prefix_length: usize,
    arena: String,
    offsets: Vec<u32>,
    frequencies: Vec<u64>,
    /// Sorted `hash << 32 | word_index`.
    deletes: Vec<u64>,
}

const FNV_OFFSET: u32 = 0x811C_9DC5;
const FNV_PRIME: u32 = 0x0100_0193;

/// FNV-1a over `bytes` with the positions in `skip` (sorted, unique) omitted.
#[inline]
fn hash_skipping(bytes: &[u8], skip: &[usize]) -> u32 {
    let mut hash = FNV_OFFSET;
    let mut next_skip = 0;
    for (position, byte) in bytes.iter().enumerate() {
        if next_skip < skip.len() && skip[next_skip] == position {
            next_skip += 1;
            continue;
        }
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    // Fold in the resulting length as a cheap extra discriminator.
    hash ^ (bytes.len() - skip.len()) as u32
}

/// Calls `emit` with the hash of every delete of `bytes` removing up to
/// `max_distance` positions (including the zero-delete original).
fn for_each_delete_hash(bytes: &[u8], max_distance: usize, emit: &mut impl FnMut(u32)) {
    let mut skip = [0usize; MAX_SUPPORTED_DISTANCE];
    emit(hash_skipping(bytes, &[]));
    let depth_limit = max_distance.min(bytes.len()).min(MAX_SUPPORTED_DISTANCE);
    recurse(bytes, 0, 0, depth_limit, &mut skip, emit);

    fn recurse(
        bytes: &[u8],
        first: usize,
        depth: usize,
        depth_limit: usize,
        skip: &mut [usize; MAX_SUPPORTED_DISTANCE],
        emit: &mut impl FnMut(u32),
    ) {
        if depth == depth_limit {
            return;
        }
        for position in first..bytes.len() {
            skip[depth] = position;
            emit(hash_skipping(bytes, &skip[..=depth]));
            recurse(bytes, position + 1, depth + 1, depth_limit, skip, emit);
        }
    }
}

impl SymSpell {
    /// Builds the index from `(word, frequency)` pairs.
    ///
    /// Only lower-case ASCII words are indexed (the bundled dictionary is
    /// `[a-z]+`); others are skipped.
    pub fn build<I, S>(entries: I, max_distance: usize, prefix_length: usize) -> Self
    where
        I: IntoIterator<Item = (S, u64)>,
        S: AsRef<str>,
    {
        let max_distance = max_distance.min(MAX_SUPPORTED_DISTANCE);
        let prefix_length = prefix_length.max(max_distance + 1);
        let mut arena = String::new();
        let mut offsets = vec![0u32];
        let mut frequencies = Vec::new();
        let mut deletes: Vec<u64> = Vec::new();
        let mut word_hashes: Vec<u32> = Vec::with_capacity(128);

        for (word, frequency) in entries {
            let word = word.as_ref();
            if word.is_empty() || !word.is_ascii() || arena.len() + word.len() > u32::MAX as usize {
                continue;
            }
            let index = frequencies.len() as u64;
            arena.push_str(word);
            offsets.push(arena.len() as u32);
            frequencies.push(frequency);

            let bytes = word.as_bytes();
            let prefix = &bytes[..bytes.len().min(prefix_length)];
            word_hashes.clear();
            for_each_delete_hash(prefix, max_distance, &mut |hash| word_hashes.push(hash));
            word_hashes.sort_unstable();
            word_hashes.dedup();
            deletes.extend(
                word_hashes
                    .iter()
                    .map(|hash| (u64::from(*hash) << 32) | index),
            );
        }
        deletes.sort_unstable();
        deletes.shrink_to_fit();

        Self {
            max_distance,
            prefix_length,
            arena,
            offsets,
            frequencies,
            deletes,
        }
    }

    /// Number of indexed words.
    pub fn len(&self) -> usize {
        self.frequencies.len()
    }

    /// `true` when no word is indexed.
    pub fn is_empty(&self) -> bool {
        self.frequencies.is_empty()
    }

    /// Number of packed delete entries.
    pub fn delete_count(&self) -> usize {
        self.deletes.len()
    }

    /// Maximum edit distance the index was built for.
    pub fn max_distance(&self) -> usize {
        self.max_distance
    }

    /// Approximate heap footprint in bytes.
    pub fn memory_bytes(&self) -> usize {
        self.arena.capacity()
            + self.offsets.capacity() * 4
            + self.frequencies.capacity() * 8
            + self.deletes.capacity() * 8
    }

    fn word(&self, index: usize) -> &str {
        match (self.offsets.get(index), self.offsets.get(index + 1)) {
            (Some(&start), Some(&end)) => {
                self.arena.get(start as usize..end as usize).unwrap_or("")
            }
            _ => "",
        }
    }

    /// Words within `max_distance` (clamped to the build distance) of the
    /// lower-case `input`, ordered by distance, then frequency descending, then
    /// word. The input itself is returned with distance 0 when it is indexed.
    pub fn lookup(
        &self,
        input: &str,
        max_distance: usize,
        limit: usize,
    ) -> Vec<SymSpellSuggestion<'_>> {
        let max_distance = max_distance.min(self.max_distance);
        if input.is_empty() || !input.is_ascii() || limit == 0 || self.deletes.is_empty() {
            return Vec::new();
        }
        let bytes = input.as_bytes();
        let prefix = &bytes[..bytes.len().min(self.prefix_length)];

        let mut candidates: Vec<u32> = Vec::with_capacity(256);
        for_each_delete_hash(prefix, max_distance, &mut |hash| {
            let low = u64::from(hash) << 32;
            let start = self.deletes.partition_point(|entry| *entry < low);
            for entry in &self.deletes[start..] {
                if entry >> 32 != u64::from(hash) {
                    break;
                }
                candidates.push(*entry as u32);
            }
        });
        candidates.sort_unstable();
        candidates.dedup();

        let mut suggestions: Vec<SymSpellSuggestion<'_>> = candidates
            .into_iter()
            .filter_map(|index| {
                let index = index as usize;
                let word = self.word(index);
                if word.len().abs_diff(input.len()) > max_distance {
                    return None;
                }
                bounded_damerau_levenshtein(input, word, max_distance).map(|distance| {
                    SymSpellSuggestion {
                        word,
                        distance,
                        frequency: self.frequencies.get(index).copied().unwrap_or(0),
                    }
                })
            })
            .collect();
        suggestions.sort_unstable_by(|a, b| {
            a.distance
                .cmp(&b.distance)
                .then(b.frequency.cmp(&a.frequency))
                .then(a.word.cmp(b.word))
        });
        suggestions.truncate(limit);
        suggestions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SymSpell {
        SymSpell::build(
            [
                ("connectivity", 10_113_914u64),
                ("algorithm", 16_455_284),
                ("algorithms", 10_105_789),
                ("definitely", 15_922_257),
                ("definite", 1_000_000),
                ("the", 23_135_851_162),
                ("then", 500_000_000),
                ("they", 600_000_000),
                ("tea", 10_000_000),
                ("a", 9_081_174_698),
            ],
            DEFAULT_MAX_EDIT_DISTANCE,
            DEFAULT_PREFIX_LENGTH,
        )
    }

    fn top(spell: &SymSpell, input: &str) -> Option<String> {
        spell
            .lookup(input, 2, 5)
            .first()
            .map(|suggestion| suggestion.word.to_owned())
    }

    #[test]
    fn corrects_common_typos() {
        let spell = sample();
        assert_eq!(top(&spell, "conectivity").as_deref(), Some("connectivity"));
        assert_eq!(top(&spell, "algoritm").as_deref(), Some("algorithm"));
        assert_eq!(top(&spell, "definately").as_deref(), Some("definitely"));
        assert_eq!(top(&spell, "teh").as_deref(), Some("the"));
    }

    #[test]
    fn exact_word_has_distance_zero() {
        let spell = sample();
        let suggestions = spell.lookup("algorithm", 2, 5);
        assert_eq!(
            suggestions.first().map(|s| (s.word, s.distance)),
            Some(("algorithm", 0))
        );
        assert_eq!(
            suggestions.get(1).map(|s| (s.word, s.distance)),
            Some(("algorithms", 1))
        );
    }

    #[test]
    fn ranks_by_distance_then_frequency() {
        let spell = sample();
        let words: Vec<&str> = spell.lookup("thy", 1, 10).iter().map(|s| s.word).collect();
        // the / they / then(2 edits, excluded) ; distance 1 ties broken by frequency.
        assert_eq!(words, ["the", "they"]);
    }

    #[test]
    fn respects_limit_and_distance_cap() {
        let spell = sample();
        assert!(spell.lookup("zzzzzzzz", 2, 5).is_empty());
        assert_eq!(spell.lookup("the", 2, 1).len(), 1);
        assert!(spell.lookup("", 2, 5).is_empty());
        assert!(spell.lookup("算法", 2, 5).is_empty());
        assert_eq!(spell.max_distance(), 2);
        assert!(spell.delete_count() > spell.len());
    }

    #[test]
    fn delete_enumeration_counts() {
        let mut count = 0;
        for_each_delete_hash(b"abcdefg", 2, &mut |_| count += 1);
        assert_eq!(count, 1 + 7 + 21);
        let mut short = 0;
        for_each_delete_hash(b"ab", 2, &mut |_| short += 1);
        assert_eq!(short, 1 + 2 + 1);
    }
}
