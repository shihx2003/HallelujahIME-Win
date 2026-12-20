//! Candidate assembly: the Rust counterpart of `ConversionEngine::getCandidates`.
//!
//! Order of the candidate list for a typed input:
//! 1. the user's Text-Expander substitution (highest priority);
//! 2. the typed input itself, exactly as typed (so `Space` commits what was
//!    typed, like upstream);
//! 3. prefix completions by frequency, with the typed case cloned onto them
//!    (`Alg` -> `Algorithm`, `ALG` -> `ALGORITHM`);
//! 4. spelling suggestions (SymSpell + Phonex) when there are no completions,
//!    or when a 4+ letter non-word has almost none;
//! 5. pinyin reverse lookups from `cedict_pinyin` (`suanfa` -> `algorithm`);
//!    they move ahead of the spelling guesses when nothing completes the input;
//! 6. deduplicated in order, capped at [`DEFAULT_MAX_CANDIDATES`].
//!
//! Startup is split: the prefix index (needed for the first keystroke) loads
//! synchronously; Phonex + SymSpell build on a background thread, and until
//! they are ready spelling suggestions are simply skipped, as upstream does.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use hallelujah_protocol::{CandidateItem, CandidateSource, SessionConfig, WordAnnotation};

use crate::error::EngineResult;
use crate::prefix_index::{PrefixIndex, WordEntry};
use crate::session::CandidateProvider;
use crate::spellcheck::{
    PhonexIndex, SpellChecker, SpellingSuggestion, SuggestionKind, DEFAULT_SYMSPELL_VOCABULARY,
};
use crate::sqlite_dict::SqliteDictionary;
use crate::substitutions::SubstitutionStore;

/// Candidate list cap (upstream `kMaxCandidates`).
pub const DEFAULT_MAX_CANDIDATES: usize = 50;
/// Spelling suggestions merged into one candidate list (upstream: 4 + 4).
pub const SPELLING_SUGGESTION_LIMIT: usize = 8;
/// A non-word at least this long with few completions is treated as a typo.
pub const TYPO_MIN_LENGTH: usize = 4;
/// "Few completions" for [`TYPO_MIN_LENGTH`].
pub const TYPO_MAX_PREFIX_HITS: usize = 3;

/// Bundled dictionary file name.
pub const DICTIONARY_FILE: &str = "words_with_frequency_and_translation_and_ipa.sqlite3";
/// Bundled Phonex bucket file name.
pub const PHONEX_FILE: &str = "phonex_encoded_words.json";
/// User Text-Expander database file name.
pub const SUBSTITUTIONS_FILE: &str = "substitutions.sqlite3";

/// Where the engine loads its data from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineConfig {
    pub dictionary_path: PathBuf,
    pub phonex_path: PathBuf,
    /// `None` keeps substitutions in memory only.
    pub substitutions_path: Option<PathBuf>,
    /// Most frequent words indexed by SymSpell.
    pub symspell_vocabulary: usize,
    pub max_candidates: usize,
}

impl EngineConfig {
    /// Bundled assets in `assets_dir`, in-memory substitutions.
    pub fn from_assets_dir(assets_dir: impl AsRef<Path>) -> Self {
        let assets_dir = assets_dir.as_ref();
        Self {
            dictionary_path: assets_dir.join(DICTIONARY_FILE),
            phonex_path: assets_dir.join(PHONEX_FILE),
            substitutions_path: None,
            symspell_vocabulary: DEFAULT_SYMSPELL_VOCABULARY,
            max_candidates: DEFAULT_MAX_CANDIDATES,
        }
    }

    /// Persists substitutions in `data_dir/substitutions.sqlite3`.
    pub fn with_data_dir(mut self, data_dir: impl AsRef<Path>) -> Self {
        self.substitutions_path = Some(data_dir.as_ref().join(SUBSTITUTIONS_FILE));
        self
    }
}

/// Measured startup phases.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StartupTimings {
    /// Opening the SQLite dictionary.
    pub sqlite_open: Duration,
    /// Reading every word + frequency and building the prefix index.
    pub prefix_index: Duration,
    /// Opening and caching substitutions.
    pub substitutions: Duration,
    /// Total synchronous part of [`Engine::open`].
    pub synchronous_total: Duration,
}

/// Result of the background spellcheck build.
#[derive(Debug)]
pub struct SpellcheckState {
    pub checker: SpellChecker,
    pub phonex_load: Duration,
    pub symspell_build: Duration,
    /// Set when `phonex_encoded_words.json` failed to load (sound-alike
    /// suggestions are then disabled; SymSpell still works).
    pub phonex_error: Option<String>,
}

/// The offline English engine.
#[derive(Debug)]
pub struct Engine {
    index: Arc<PrefixIndex>,
    dictionary: Option<SqliteDictionary>,
    substitutions: Mutex<SubstitutionStore>,
    spellcheck: Arc<OnceLock<SpellcheckState>>,
    loader: Mutex<Option<JoinHandle<()>>>,
    max_candidates: usize,
    timings: StartupTimings,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Engine {
    /// Loads the dictionary and prefix index synchronously and builds the
    /// spellchecker on a background thread.
    pub fn open(config: &EngineConfig) -> EngineResult<Self> {
        let started = Instant::now();
        let dictionary = SqliteDictionary::open(&config.dictionary_path)?;
        let sqlite_open = started.elapsed();

        let index_started = Instant::now();
        let index = Arc::new(PrefixIndex::from_entries(
            dictionary.load_word_frequencies()?,
        ));
        let prefix_index = index_started.elapsed();

        let substitutions_started = Instant::now();
        let substitutions = match &config.substitutions_path {
            Some(path) => SubstitutionStore::open(path)?,
            None => SubstitutionStore::open_in_memory()?,
        };
        let substitutions_elapsed = substitutions_started.elapsed();

        let spellcheck = Arc::new(OnceLock::new());
        let loader = {
            let index = Arc::clone(&index);
            let spellcheck = Arc::clone(&spellcheck);
            let phonex_path = config.phonex_path.clone();
            let vocabulary = config.symspell_vocabulary;
            std::thread::Builder::new()
                .name("hallelujah-spellcheck".to_owned())
                .spawn(move || {
                    let _ = spellcheck.set(build_spellcheck(&phonex_path, &index, vocabulary));
                })?
        };

        Ok(Self {
            index,
            dictionary: Some(dictionary),
            substitutions: Mutex::new(substitutions),
            spellcheck,
            loader: Mutex::new(Some(loader)),
            max_candidates: config.max_candidates.max(1),
            timings: StartupTimings {
                sqlite_open,
                prefix_index,
                substitutions: substitutions_elapsed,
                synchronous_total: started.elapsed(),
            },
        })
    }

    /// [`Self::open`] followed by [`Self::wait_until_ready`].
    pub fn open_blocking(config: &EngineConfig) -> EngineResult<Self> {
        let engine = Self::open(config)?;
        engine.wait_until_ready();
        Ok(engine)
    }

    /// Assembles an engine from prepared parts (tests, custom data sources).
    pub fn from_parts(
        index: PrefixIndex,
        dictionary: Option<SqliteDictionary>,
        substitutions: SubstitutionStore,
        spellcheck: Option<SpellChecker>,
    ) -> Self {
        let cell = OnceLock::new();
        if let Some(checker) = spellcheck {
            let _ = cell.set(SpellcheckState {
                checker,
                phonex_load: Duration::ZERO,
                symspell_build: Duration::ZERO,
                phonex_error: None,
            });
        }
        Self {
            index: Arc::new(index),
            dictionary,
            substitutions: Mutex::new(substitutions),
            spellcheck: Arc::new(cell),
            loader: Mutex::new(None),
            max_candidates: DEFAULT_MAX_CANDIDATES,
            timings: StartupTimings::default(),
        }
    }

    /// Blocks until the background spellcheck build has finished.
    pub fn wait_until_ready(&self) {
        let handle = lock(&self.loader).take();
        if let Some(handle) = handle {
            // A panicking build leaves spellcheck disabled; nothing to recover.
            let _ = handle.join();
        }
    }

    /// `true` once spelling suggestions are available.
    pub fn is_spellcheck_ready(&self) -> bool {
        self.spellcheck.get().is_some()
    }

    /// Background spellcheck build result, once finished.
    pub fn spellcheck_state(&self) -> Option<&SpellcheckState> {
        self.spellcheck.get()
    }

    /// Synchronous startup timings.
    pub fn startup_timings(&self) -> StartupTimings {
        self.timings
    }

    /// The in-memory prefix index.
    pub fn prefix_index(&self) -> &PrefixIndex {
        &self.index
    }

    /// `true` when the lower-case `word` is a dictionary word.
    pub fn contains_word(&self, word: &str) -> bool {
        self.index.contains_word(word)
    }

    /// Top `limit` completions of the lower-case `prefix`.
    pub fn completions(&self, prefix: &str, limit: usize) -> Vec<WordEntry<'_>> {
        self.index.complete(prefix, limit)
    }

    /// IPA + Chinese glosses for `word` (SQLite point lookup).
    pub fn annotation(&self, word: &str) -> Option<WordAnnotation> {
        self.dictionary.as_ref()?.get_annotation(word)
    }

    /// Preserve upstream ordering. Local aliases are suggestions, never substitutions.
    pub fn pinyin_candidates(&self, pinyin: &str) -> Vec<String> {
        let mut words = self
            .dictionary
            .as_ref()
            .map(|dictionary| dictionary.get_pinyin_candidates(pinyin))
            .unwrap_or_default();
        for line in include_str!("../../../assets/pinyin_aliases.tsv").lines() {
            if let Some((alias, word)) = line.split_once('\t') {
                if alias.eq_ignore_ascii_case(pinyin) && !words.iter().any(|w| w == word) {
                    words.push(word.to_owned());
                }
            }
        }
        words
    }

    /// Spelling corrections of the lower-case `input` (empty until ready).
    pub fn spelling_suggestions(&self, input: &str, limit: usize) -> Vec<SpellingSuggestion> {
        let Some(state) = self.spellcheck.get() else {
            return Vec::new();
        };
        state.checker.suggest(input, limit, |word| {
            self.index.frequency_of(word).unwrap_or(0)
        })
    }

    /// Text-Expander expansion of `key`.
    pub fn substitution(&self, key: &str) -> Option<String> {
        lock(&self.substitutions).get(key).map(str::to_owned)
    }

    /// Adds or replaces a Text-Expander rule.
    pub fn add_substitution(&self, key: &str, value: &str) -> EngineResult<()> {
        lock(&self.substitutions).add(key, value)
    }

    /// Removes a Text-Expander rule; returns whether it existed.
    pub fn remove_substitution(&self, key: &str) -> EngineResult<bool> {
        lock(&self.substitutions).remove(key)
    }

    /// All Text-Expander rules sorted by key.
    pub fn substitutions(&self) -> Vec<(String, String)> {
        lock(&self.substitutions).all()
    }

    pub fn edit_substitutions(
        &self,
        before: &[(String, String)],
        after: &[(String, String)],
    ) -> EngineResult<()> {
        lock(&self.substitutions).edit(before, after)
    }

    /// The ordered, deduplicated candidate list for `input` (see module docs).
    pub fn candidates(&self, input: &str) -> Vec<CandidateItem> {
        self.configured_candidates(input, SessionConfig::default())
    }
}

impl CandidateProvider for Engine {
    fn candidates(&self, input: &str) -> Vec<CandidateItem> {
        Engine::candidates(self, input)
    }

    fn annotation(&self, word: &str) -> Option<WordAnnotation> {
        Engine::annotation(self, word)
    }

    fn configured_candidates(&self, input: &str, config: SessionConfig) -> Vec<CandidateItem> {
        if input.is_empty() {
            return Vec::new();
        }
        let lower = input.to_lowercase();
        let mut list = CandidateList::new(self.max_candidates);

        // 1. Text-Expander substitution.
        if let Some(expansion) = self.substitution(&lower) {
            list.push(expansion, CandidateSource::TextExpander, 0);
        }

        // 2. The typed input, as typed.
        let typed_frequency = self.index.frequency_of(&lower).unwrap_or(0);
        list.push(input.to_owned(), CandidateSource::Exact, typed_frequency);

        // 3. Prefix completions.
        let completions = self.index.top_k_indices(&lower, self.max_candidates);
        for &index in &completions {
            let entry = self.index.entry(index as usize);
            if entry.word == lower {
                continue;
            }
            list.push(
                apply_typed_case(input, &lower, entry.word),
                CandidateSource::Prefix,
                entry.frequency,
            );
        }

        // 4 + 5. Spelling suggestions and pinyin reverse lookups.
        let looks_like_typo = completions.is_empty()
            || (lower.chars().count() >= TYPO_MIN_LENGTH
                && typed_frequency == 0
                && !self.index.contains_word(&lower)
                && completions.len() < TYPO_MAX_PREFIX_HITS);
        let pinyin = if config.pinyin {
            self.pinyin_candidates(&lower)
        } else {
            Vec::new()
        };
        let pinyin_first = completions.is_empty() && !pinyin.is_empty();
        if pinyin_first {
            self.push_pinyin(&mut list, pinyin.iter());
        }
        if looks_like_typo && !list.is_full() {
            for suggestion in self.spelling_suggestions(&lower, SPELLING_SUGGESTION_LIMIT) {
                let source = match suggestion.kind {
                    SuggestionKind::SymSpell => CandidateSource::SpellCheck,
                    SuggestionKind::Phonex => CandidateSource::Phonex,
                };
                list.push(
                    apply_typed_case(input, &lower, &suggestion.word),
                    source,
                    suggestion.frequency,
                );
            }
        }
        if !pinyin_first {
            self.push_pinyin(&mut list, pinyin.iter());
        }

        let mut items = list.into_items();
        // Reorder only pure pinyin results. Never displace a substitution or
        // change an English prefix, and keep unrelated spell corrections behind it.
        if pinyin_first
            && config.raw_position > 1
            && items
                .first()
                .is_some_and(|c| c.source == CandidateSource::Exact)
        {
            let end = items
                .iter()
                .skip(1)
                .take(config.raw_position.min(9) - 1)
                .take_while(|c| c.source == CandidateSource::Pinyin)
                .count();
            items[..=end].rotate_left(1);
        }
        items
    }
}

impl Engine {
    fn push_pinyin<'a>(&self, list: &mut CandidateList, words: impl Iterator<Item = &'a String>) {
        for word in words {
            let frequency = self.index.frequency_of(word).unwrap_or(0);
            list.push(word.clone(), CandidateSource::Pinyin, frequency);
        }
    }
}

fn build_spellcheck(phonex_path: &Path, index: &PrefixIndex, vocabulary: usize) -> SpellcheckState {
    let started = Instant::now();
    let (phonex, phonex_error) = match PhonexIndex::load(phonex_path) {
        Ok(phonex) => (phonex, None),
        Err(err) => (PhonexIndex::default(), Some(err.to_string())),
    };
    let phonex_load = started.elapsed();
    let symspell_started = Instant::now();
    let checker = SpellChecker::build(phonex, index, vocabulary);
    SpellcheckState {
        checker,
        phonex_load,
        symspell_build: symspell_started.elapsed(),
        phonex_error,
    }
}

/// Order-preserving, deduplicating, capped candidate list.
struct CandidateList {
    items: Vec<CandidateItem>,
    cap: usize,
}

impl CandidateList {
    fn new(cap: usize) -> Self {
        Self {
            items: Vec::with_capacity(cap),
            cap,
        }
    }

    fn is_full(&self) -> bool {
        self.items.len() >= self.cap
    }

    fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn push(&mut self, word: String, source: CandidateSource, frequency: u64) {
        if self.is_full() || word.is_empty() || self.items.iter().any(|item| item.word == word) {
            return;
        }
        self.items.push(CandidateItem {
            word,
            source,
            frequency,
        });
    }

    fn into_items(self) -> Vec<CandidateItem> {
        debug_assert!(self.is_empty() || self.items.len() <= self.cap);
        self.items
    }
}

/// Clones the typed case onto a dictionary `word` (always lower-case).
///
/// - all lower-case input: `word` unchanged;
/// - all-caps input of 2+ letters: `ALG` -> `ALGORITHM`;
/// - completion of the input: typed prefix kept, suffix from the dictionary
///   (`Alg` -> `Algorithm`, `aLG` -> `aLGorithm`), like upstream;
/// - other suggestions: capitalised when the input starts upper-case.
pub fn apply_typed_case(typed: &str, typed_lower: &str, word: &str) -> String {
    if !typed.chars().any(char::is_uppercase) {
        return word.to_owned();
    }
    let letters = typed.chars().filter(|c| c.is_alphabetic()).count();
    if letters >= 2 && typed.chars().all(|c| !c.is_lowercase()) {
        return word.to_uppercase();
    }
    if typed.len() == typed_lower.len() && word.starts_with(typed_lower) {
        if let Some(suffix) = word.get(typed_lower.len()..) {
            return format!("{typed}{suffix}");
        }
    }
    if typed.chars().next().is_some_and(char::is_uppercase) {
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            return first.to_uppercase().chain(chars).collect();
        }
    }
    word.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::symspell::{SymSpell, DEFAULT_MAX_EDIT_DISTANCE, DEFAULT_PREFIX_LENGTH};
    use rusqlite::Connection;

    fn fixture_engine() -> Engine {
        let words = [
            ("algorithm", 16_455_284u64),
            ("algorithms", 10_105_789),
            ("algebra", 6_837_784),
            ("connectivity", 10_113_914),
            ("courage", 6_352_530),
            ("definitely", 15_922_257),
            ("her", 391_961_061),
            ("here", 500_000_000),
        ];
        let index = PrefixIndex::from_entries(words);
        let connection = Connection::open_in_memory().unwrap_or_else(|e| panic!("{e}"));
        connection
            .execute_batch(
                "CREATE TABLE words (word TEXT PRIMARY KEY, frequency INT, translation TEXT, ipa TEXT);
                 CREATE TABLE cedict_pinyin (pinyin TEXT PRIMARY KEY, words TEXT);
                 INSERT INTO words VALUES ('algorithm', 16455284, 'n. 算法', 'ˈælgərɪðəm');
                 INSERT INTO cedict_pinyin VALUES ('suanfa', '算法\narithmetic\nalgorithm');",
            )
            .unwrap_or_else(|e| panic!("{e}"));
        let phonex =
            PhonexIndex::from_json_str(r#"{"C62": ["carriage", "courage"]}"#).unwrap_or_default();
        let symspell = SymSpell::build(words, DEFAULT_MAX_EDIT_DISTANCE, DEFAULT_PREFIX_LENGTH);
        let mut substitutions =
            SubstitutionStore::open_in_memory().unwrap_or_else(|e| panic!("{e}"));
        substitutions
            .add("yem", "you expand me")
            .unwrap_or_else(|e| panic!("{e}"));
        Engine::from_parts(
            index,
            Some(SqliteDictionary::from_connection(connection)),
            substitutions,
            Some(SpellChecker::new(phonex, symspell)),
        )
    }

    fn words(engine: &Engine, input: &str) -> Vec<String> {
        engine
            .candidates(input)
            .into_iter()
            .map(|c| c.word)
            .collect()
    }

    #[test]
    fn typed_input_first_then_completions() {
        let engine = fixture_engine();
        let candidates = engine.candidates("alg");
        assert_eq!(candidates[0].word, "alg");
        assert_eq!(candidates[0].source, CandidateSource::Exact);
        assert_eq!(
            words(&engine, "alg"),
            ["alg", "algorithm", "algorithms", "algebra"]
        );
        assert_eq!(candidates[1].source, CandidateSource::Prefix);
        assert_eq!(candidates[1].frequency, 16_455_284);
    }

    #[test]
    fn dictionary_word_stays_first() {
        let engine = fixture_engine();
        assert_eq!(words(&engine, "her"), ["her", "here"]);
        assert_eq!(engine.candidates("her")[0].frequency, 391_961_061);
    }

    #[test]
    fn case_is_cloned() {
        let engine = fixture_engine();
        assert_eq!(
            words(&engine, "Alg")[..3],
            ["Alg", "Algorithm", "Algorithms"]
        );
        assert_eq!(
            words(&engine, "ALG")[..3],
            ["ALG", "ALGORITHM", "ALGORITHMS"]
        );
        assert_eq!(words(&engine, "aLG")[1], "aLGorithm");
        assert_eq!(words(&engine, "Conectivity")[1], "Connectivity");
        assert_eq!(apply_typed_case("A", "a", "apple"), "Apple");
        assert_eq!(apply_typed_case("abc", "abc", "abcd"), "abcd");
    }

    #[test]
    fn substitution_has_highest_priority() {
        let engine = fixture_engine();
        let candidates = engine.candidates("yem");
        assert_eq!(candidates[0].word, "you expand me");
        assert_eq!(candidates[0].source, CandidateSource::TextExpander);
        assert_eq!(candidates[1].word, "yem");
        assert_eq!(engine.candidates("YEM")[0].word, "you expand me");
        engine
            .add_substitution("alg", "algorithmic")
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(words(&engine, "alg")[0], "algorithmic");
        assert!(engine.remove_substitution("alg").unwrap_or(false));
        assert_eq!(words(&engine, "alg")[0], "alg");
        assert_eq!(engine.substitutions().len(), 1);
    }

    #[test]
    fn typo_fallback_uses_symspell_and_phonex() {
        let engine = fixture_engine();
        let conectivity = engine.candidates("conectivity");
        assert_eq!(conectivity[1].word, "connectivity");
        assert_eq!(conectivity[1].source, CandidateSource::SpellCheck);
        assert!(words(&engine, "definately").contains(&"definitely".to_owned()));
        let kerrage = engine.candidates("kerrage");
        assert!(kerrage
            .iter()
            .any(|c| c.word == "courage" && c.source == CandidateSource::Phonex));
    }

    #[test]
    fn pinyin_reverse_lookup() {
        let engine = fixture_engine();
        let candidates = engine.candidates("suanfa");
        assert_eq!(candidates[0].word, "suanfa");
        assert_eq!(candidates[1].word, "算法");
        let mut config = SessionConfig {
            raw_position: 2,
            ..Default::default()
        };
        let reordered = engine.configured_candidates("suanfa", config);
        assert_eq!(reordered[0].word, "算法");
        assert_eq!(reordered[1].word, "suanfa");
        config.pinyin = false;
        assert!(engine
            .configured_candidates("suanfa", config)
            .iter()
            .all(|item| item.source != CandidateSource::Pinyin));
        let algorithm = candidates.iter().find(|c| c.word == "algorithm");
        assert_eq!(algorithm.map(|c| c.source), Some(CandidateSource::Pinyin));
    }

    #[test]
    fn deduplicates_and_caps() {
        let engine = fixture_engine();
        assert!(engine.candidates("").is_empty());
        let list = words(&engine, "a");
        let mut unique = list.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), list.len());
        assert!(list.len() <= DEFAULT_MAX_CANDIDATES);
    }

    #[test]
    fn annotation_lookup() {
        let engine = fixture_engine();
        let annotation = engine.annotation("Algorithm");
        assert_eq!(
            annotation.map(|a| a.translations),
            Some(vec!["n. 算法".to_owned()])
        );
        assert_eq!(engine.annotation("zzz"), None);
    }
}
