//! Pure offline English completion, spellcheck, pinyin reverse-lookup, and dictionary engine.
//!
//! Zero dependency on Windows TSF COM or any graphical UI framework.

pub mod distance;
pub mod engine;
pub mod error;
pub mod grid_state;
pub mod phonex;
pub mod prefix_index;
pub mod session;
pub mod spellcheck;
pub mod sqlite_dict;
pub mod substitutions;
pub mod symspell;

pub use distance::{bounded_damerau_levenshtein, damerau_levenshtein};
pub use engine::{
    apply_typed_case, Engine, EngineConfig, SpellcheckState, StartupTimings,
    DEFAULT_MAX_CANDIDATES, DICTIONARY_FILE, PHONEX_FILE, SPELLING_SUGGESTION_LIMIT,
    SUBSTITUTIONS_FILE,
};
pub use error::{EngineError, EngineResult};
pub use grid_state::{GridState, DEFAULT_COLUMNS, MAX_COLUMNS, MIN_COLUMNS, VISIBLE_ROWS};
pub use phonex::phonex;
pub use prefix_index::{PrefixIndex, WordEntry, DEFAULT_LIMIT as DEFAULT_PREFIX_LIMIT};
pub use session::{vk, CandidateProvider, InputSession, KeyInput, SessionConfig, SessionOutput};
pub use spellcheck::{
    PhonexIndex, SpellChecker, SpellingSuggestion, SuggestionKind, DEFAULT_SYMSPELL_VOCABULARY,
    PHONEX_MAX_DISTANCE,
};
pub use sqlite_dict::{SqliteDictionary, MAX_PINYIN_CANDIDATES};
pub use substitutions::SubstitutionStore;
pub use symspell::{
    SymSpell, SymSpellSuggestion, DEFAULT_MAX_EDIT_DISTANCE, DEFAULT_PREFIX_LENGTH,
};

/// Version identifier for the core engine crate.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Returns the current engine version string.
pub fn version() -> &'static str {
    ENGINE_VERSION
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_non_empty_version() {
        assert!(!version().is_empty());
    }
}
