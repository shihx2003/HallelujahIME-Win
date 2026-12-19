//! Compact in-memory prefix index over the ~140k dictionary words.
//!
//! Layout (cache friendly, ~3 MB for the bundled dictionary):
//! - `arena`: every word concatenated into one UTF-8 buffer, sorted by bytes;
//! - `offsets`: `n + 1` `u32` boundaries into `arena`;
//! - `frequencies`: one `u64` per word (corpus counts exceed `u32::MAX`).
//!
//! A prefix query binary-searches the contiguous range of words sharing the
//! prefix and selects the top-K by `(frequency desc, word asc)`. Because the
//! words are sorted, "word asc" is simply "index asc", so the comparator never
//! touches string bytes.
//!
//! Short prefixes (`s`, `co`, `pre`...) match thousands of words. Every prefix
//! whose range exceeds [`HOT_RANGE_THRESHOLD`] has its top [`HOT_TOP_K`]
//! precomputed at build time, so no query ever scans more than
//! `HOT_RANGE_THRESHOLD` entries.

use std::collections::HashMap;
use std::ops::Range;

/// Ranges larger than this get a precomputed top-K list.
pub const HOT_RANGE_THRESHOLD: usize = 384;
/// Length of each precomputed top-K list (>= the panel's 50-candidate cap).
pub const HOT_TOP_K: usize = 64;
/// Default completion limit (matches upstream `kMaxCandidates`).
pub const DEFAULT_LIMIT: usize = 50;

/// One dictionary word with its corpus frequency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WordEntry<'a> {
    pub word: &'a str,
    pub frequency: u64,
}

/// Sorted, arena-backed word list with prefix top-K queries.
#[derive(Debug, Default)]
pub struct PrefixIndex {
    arena: String,
    offsets: Vec<u32>,
    frequencies: Vec<u64>,
    hot: HashMap<Box<[u8]>, Box<[u32]>>,
}

impl PrefixIndex {
    /// Builds the index from `(word, frequency)` pairs.
    ///
    /// Words are lower-cased (ASCII) and trimmed; empty words are dropped and
    /// duplicates keep their highest frequency.
    pub fn from_entries<I, S>(entries: I) -> Self
    where
        I: IntoIterator<Item = (S, u64)>,
        S: AsRef<str>,
    {
        let mut words: Vec<(String, u64)> = entries
            .into_iter()
            .filter_map(|(word, frequency)| {
                let word = word.as_ref().trim();
                (!word.is_empty()).then(|| (word.to_ascii_lowercase(), frequency))
            })
            .collect();
        // Sort by bytes (== SQLite BINARY collation); for duplicates keep the
        // highest frequency first so `dedup_by` retains it.
        words.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        words.dedup_by(|later, earlier| later.0 == earlier.0);

        let total_bytes: usize = words.iter().map(|(word, _)| word.len()).sum();
        let mut arena = String::with_capacity(total_bytes);
        let mut offsets = Vec::with_capacity(words.len() + 1);
        let mut frequencies = Vec::with_capacity(words.len());
        offsets.push(0u32);
        for (word, frequency) in &words {
            // The arena of a 140k-word dictionary is ~1 MB; anything that would
            // overflow u32 offsets is truncated rather than corrupted.
            if arena.len() + word.len() > u32::MAX as usize {
                break;
            }
            arena.push_str(word);
            offsets.push(arena.len() as u32);
            frequencies.push(*frequency);
        }

        let mut index = Self {
            arena,
            offsets,
            frequencies,
            hot: HashMap::new(),
        };
        index.build_hot_cache();
        index
    }

    /// Number of words.
    pub fn len(&self) -> usize {
        self.frequencies.len()
    }

    /// `true` when the index holds no words.
    pub fn is_empty(&self) -> bool {
        self.frequencies.is_empty()
    }

    /// Number of precomputed hot prefixes.
    pub fn hot_prefix_count(&self) -> usize {
        self.hot.len()
    }

    /// Approximate heap footprint in bytes.
    pub fn memory_bytes(&self) -> usize {
        let hot: usize = self
            .hot
            .iter()
            .map(|(key, value)| key.len() + value.len() * 4 + 32)
            .sum();
        self.arena.capacity() + self.offsets.capacity() * 4 + self.frequencies.capacity() * 8 + hot
    }

    /// Word at `index` (empty for an out-of-range index).
    pub fn word(&self, index: usize) -> &str {
        match (self.offsets.get(index), self.offsets.get(index + 1)) {
            (Some(&start), Some(&end)) => {
                self.arena.get(start as usize..end as usize).unwrap_or("")
            }
            _ => "",
        }
    }

    #[inline]
    fn word_bytes(&self, index: usize) -> &[u8] {
        self.word(index).as_bytes()
    }

    /// Frequency at `index` (0 for an out-of-range index).
    pub fn frequency(&self, index: usize) -> u64 {
        self.frequencies.get(index).copied().unwrap_or(0)
    }

    /// Entry at `index`.
    pub fn entry(&self, index: usize) -> WordEntry<'_> {
        WordEntry {
            word: self.word(index),
            frequency: self.frequency(index),
        }
    }

    /// Iterates all entries in sorted order.
    pub fn iter(&self) -> impl Iterator<Item = WordEntry<'_>> + '_ {
        (0..self.len()).map(|index| self.entry(index))
    }

    /// Index of the exact (lower-case) `word`, O(log N).
    pub fn find(&self, word: &str) -> Option<usize> {
        let target = word.as_bytes();
        let start = self.lower_bound(target);
        (start < self.len() && self.word_bytes(start) == target).then_some(start)
    }

    /// `true` when the exact (lower-case) `word` is in the dictionary.
    pub fn contains_word(&self, word: &str) -> bool {
        self.find(word).is_some()
    }

    /// Frequency of the exact (lower-case) `word`.
    pub fn frequency_of(&self, word: &str) -> Option<u64> {
        self.find(word).map(|index| self.frequency(index))
    }

    /// First index whose word is `>= target`.
    fn lower_bound(&self, target: &[u8]) -> usize {
        let (mut low, mut high) = (0usize, self.len());
        while low < high {
            let mid = low + (high - low) / 2;
            if self.word_bytes(mid) < target {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low
    }

    /// Contiguous index range of the words starting with `prefix`.
    pub fn prefix_range(&self, prefix: &str) -> Range<usize> {
        let prefix = prefix.as_bytes();
        let start = self.lower_bound(prefix);
        let (mut low, mut high) = (start, self.len());
        while low < high {
            let mid = low + (high - low) / 2;
            if self.word_bytes(mid).starts_with(prefix) {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        start..low
    }

    /// Number of words starting with `prefix`.
    pub fn count_prefix(&self, prefix: &str) -> usize {
        self.prefix_range(prefix).len()
    }

    /// Indices of the top `limit` words starting with `prefix`, ordered by
    /// frequency descending then word ascending. An empty prefix yields nothing.
    pub fn top_k_indices(&self, prefix: &str, limit: usize) -> Vec<u32> {
        if prefix.is_empty() || limit == 0 {
            return Vec::new();
        }
        let range = self.prefix_range(prefix);
        if range.is_empty() {
            return Vec::new();
        }
        if range.len() > HOT_RANGE_THRESHOLD && limit <= HOT_TOP_K {
            if let Some(top) = self.hot.get(prefix.as_bytes()) {
                return top[..limit.min(top.len())].to_vec();
            }
        }
        self.select_top(range, limit)
    }

    /// Top `limit` completions of `prefix` (see [`Self::top_k_indices`]).
    pub fn complete(&self, prefix: &str, limit: usize) -> Vec<WordEntry<'_>> {
        self.top_k_indices(prefix, limit)
            .into_iter()
            .map(|index| self.entry(index as usize))
            .collect()
    }

    /// Top `limit` indices of `range` by `(frequency desc, index asc)`.
    fn select_top(&self, range: Range<usize>, limit: usize) -> Vec<u32> {
        let frequencies = &self.frequencies;
        let rank = |a: &u32, b: &u32| {
            frequencies[*b as usize]
                .cmp(&frequencies[*a as usize])
                .then(a.cmp(b))
        };
        let mut indices: Vec<u32> = (range.start as u32..range.end as u32).collect();
        if indices.len() > limit {
            indices.select_nth_unstable_by(limit - 1, rank);
            indices.truncate(limit);
        }
        indices.sort_unstable_by(rank);
        indices
    }

    /// Precomputes top-K lists for every prefix matching more than
    /// [`HOT_RANGE_THRESHOLD`] words. All ancestors of such a prefix match even
    /// more words, so a depth-first walk that only descends into large ranges
    /// visits exactly the set of hot prefixes.
    fn build_hot_cache(&mut self) {
        let mut hot = HashMap::new();
        let mut stack: Vec<(usize, Range<usize>)> = vec![(0, 0..self.len())];
        while let Some((depth, range)) = stack.pop() {
            let mut cursor = range.start;
            // The word equal to the shared prefix (if any) sorts first.
            while cursor < range.end && self.word_bytes(cursor).len() <= depth {
                cursor += 1;
            }
            while cursor < range.end {
                let child_start = cursor;
                let byte = self.word_bytes(cursor).get(depth).copied();
                while cursor < range.end && self.word_bytes(cursor).get(depth).copied() == byte {
                    cursor += 1;
                }
                let child = child_start..cursor;
                if child.len() > HOT_RANGE_THRESHOLD {
                    let key: Box<[u8]> = self.word_bytes(child_start)[..=depth].into();
                    let top = self.select_top(child.clone(), HOT_TOP_K);
                    hot.insert(key, top.into_boxed_slice());
                    stack.push((depth + 1, child));
                }
            }
        }
        self.hot = hot;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PrefixIndex {
        PrefixIndex::from_entries([
            ("algorithm", 16_455_284u64),
            ("algorithms", 10_105_789),
            ("algebra", 6_837_784),
            ("algae", 2_068_644),
            ("alga", 2_068_644),
            ("all", 900_000_000),
            ("al", 5),
            ("beta", 7),
            ("Alpha", 100),
            ("all", 1), // duplicate, lower frequency is dropped
        ])
    }

    #[test]
    fn sorts_dedupes_and_lowercases() {
        let index = sample();
        let words: Vec<&str> = index.iter().map(|entry| entry.word).collect();
        assert_eq!(
            words,
            [
                "al",
                "alga",
                "algae",
                "algebra",
                "algorithm",
                "algorithms",
                "all",
                "alpha",
                "beta"
            ]
        );
        assert_eq!(index.frequency_of("all"), Some(900_000_000));
    }

    #[test]
    fn contains_and_find() {
        let index = sample();
        assert!(index.contains_word("algorithm"));
        assert!(index.contains_word("alpha"));
        assert!(!index.contains_word("alg"));
        assert!(!index.contains_word(""));
        assert!(!index.contains_word("zzz"));
        assert_eq!(index.word(index.find("beta").unwrap_or(usize::MAX)), "beta");
    }

    #[test]
    fn prefix_top_k_orders_by_frequency_then_word() {
        let index = sample();
        let words: Vec<&str> = index.complete("alg", 10).iter().map(|e| e.word).collect();
        // alga/algae tie on frequency -> ascending word order.
        assert_eq!(
            words,
            ["algorithm", "algorithms", "algebra", "alga", "algae"]
        );
        let limited: Vec<&str> = index.complete("alg", 2).iter().map(|e| e.word).collect();
        assert_eq!(limited, ["algorithm", "algorithms"]);
        assert_eq!(index.count_prefix("al"), 8);
        assert!(index.complete("", 10).is_empty());
        assert!(index.complete("zzz", 10).is_empty());
        assert!(index.complete("alg", 0).is_empty());
    }

    #[test]
    fn hot_cache_matches_full_scan() {
        // 26 * 26 * 26 = 17,576 synthetic words with pseudo-random frequencies.
        let mut entries = Vec::new();
        let mut seed = 12_345u64;
        for a in b'a'..=b'z' {
            for b in b'a'..=b'z' {
                for c in b'a'..=b'z' {
                    seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                    let word = String::from_utf8(vec![a, b, c]).unwrap_or_default();
                    entries.push((word, (seed >> 40) % 1000));
                }
            }
        }
        let index = PrefixIndex::from_entries(entries);
        assert!(index.hot_prefix_count() >= 26);
        for prefix in ["a", "m", "z", "ab", "zz", "abc"] {
            let cached = index.top_k_indices(prefix, DEFAULT_LIMIT);
            let scanned = index.select_top(index.prefix_range(prefix), DEFAULT_LIMIT);
            assert_eq!(cached, scanned, "prefix {prefix}");
        }
        // Limits above the hot list length fall back to a scan.
        assert_eq!(index.top_k_indices("a", 200).len(), 200);
    }

    #[test]
    fn empty_index_is_safe() {
        let index = PrefixIndex::from_entries(Vec::<(String, u64)>::new());
        assert!(index.is_empty());
        assert!(!index.contains_word("a"));
        assert!(index.complete("a", 5).is_empty());
        assert_eq!(index.word(3), "");
        assert_eq!(index.frequency(3), 0);
    }
}
