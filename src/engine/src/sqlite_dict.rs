//! On-demand SQLite dictionary lookups (bundled static SQLite, no DLL).
//!
//! Only primary-key point lookups run here; prefix completion never touches
//! SQLite (see [`crate::prefix_index`]).
//!
//! Schema (`words_with_frequency_and_translation_and_ipa.sqlite3`):
//! - `words(word TEXT PRIMARY KEY, frequency INT, translation TEXT, ipa TEXT)`
//! - `cedict_pinyin(pinyin TEXT PRIMARY KEY, words TEXT)` (newline separated)

use std::path::Path;
use std::sync::Mutex;

use hallelujah_protocol::WordAnnotation;
use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::error::EngineResult;

/// Maximum pinyin candidates returned (matches upstream `kMaxCandidates`).
pub const MAX_PINYIN_CANDIDATES: usize = 50;

const SQL_ANNOTATION: &str = "SELECT ipa, translation FROM words WHERE word = ?1";
const SQL_PINYIN: &str = "SELECT words FROM cedict_pinyin WHERE pinyin = ?1";
const SQL_ALL_FREQUENCIES: &str = "SELECT word, frequency FROM words";

/// Read-only handle to the bundled words database.
///
/// The connection is guarded by a mutex so the dictionary is `Sync` and can
/// be shared by the pipe and UI threads.
#[derive(Debug)]
pub struct SqliteDictionary {
    connection: Mutex<Connection>,
}

impl SqliteDictionary {
    /// Opens the database read-only (works from a read-only install folder).
    pub fn open(path: &Path) -> EngineResult<Self> {
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        Ok(Self::from_connection(connection))
    }

    /// Wraps an existing connection (used by tests with in-memory databases).
    pub fn from_connection(connection: Connection) -> Self {
        connection.set_prepared_statement_cache_capacity(8);
        Self {
            connection: Mutex::new(connection),
        }
    }

    fn with_connection<T>(
        &self,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> EngineResult<T> {
        // A poisoned lock only means another thread panicked mid-query; the
        // connection itself is still usable for read-only lookups.
        let guard = self
            .connection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(f(&guard)?)
    }

    /// Every `(word, frequency)` row, for building the in-memory prefix index.
    pub fn load_word_frequencies(&self) -> EngineResult<Vec<(String, u64)>> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(SQL_ALL_FREQUENCIES)?;
            let rows = statement.query_map([], |row| {
                let word: String = row.get(0)?;
                let frequency: Option<i64> = row.get(1)?;
                Ok((word, frequency.unwrap_or(0).max(0) as u64))
            })?;
            rows.collect()
        })
    }

    /// IPA + Chinese glosses of `word`, or `None` when unknown or empty.
    pub fn try_get_annotation(&self, word: &str) -> EngineResult<Option<WordAnnotation>> {
        let key = word.to_lowercase();
        let row = self.with_connection(|connection| {
            connection
                .prepare_cached(SQL_ANNOTATION)?
                .query_row([key.as_str()], |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                })
                .optional()
        })?;
        let Some((ipa, translation)) = row else {
            return Ok(None);
        };
        let ipa = ipa.unwrap_or_default().trim().to_owned();
        let translations: Vec<String> = translation
            .unwrap_or_default()
            .split('|')
            .map(str::trim)
            .filter(|gloss| !gloss.is_empty())
            .map(str::to_owned)
            .collect();
        if ipa.is_empty() && translations.is_empty() {
            return Ok(None);
        }
        Ok(Some(WordAnnotation { ipa, translations }))
    }

    /// Fail-soft [`Self::try_get_annotation`]: errors read as "no annotation".
    pub fn get_annotation(&self, word: &str) -> Option<WordAnnotation> {
        self.try_get_annotation(word).ok().flatten()
    }

    /// Words (Chinese and English glosses) for an exact pinyin key.
    pub fn try_get_pinyin_candidates(&self, pinyin: &str) -> EngineResult<Vec<String>> {
        if pinyin.is_empty() {
            return Ok(Vec::new());
        }
        let key = pinyin.to_lowercase();
        let joined: Option<Option<String>> = self.with_connection(|connection| {
            connection
                .prepare_cached(SQL_PINYIN)?
                .query_row([key.as_str()], |row| row.get(0))
                .optional()
        })?;
        Ok(joined
            .flatten()
            .unwrap_or_default()
            .split('\n')
            .map(str::trim)
            .filter(|word| !word.is_empty())
            .take(MAX_PINYIN_CANDIDATES)
            .map(str::to_owned)
            .collect())
    }

    /// Fail-soft [`Self::try_get_pinyin_candidates`].
    pub fn get_pinyin_candidates(&self, pinyin: &str) -> Vec<String> {
        self.try_get_pinyin_candidates(pinyin).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> SqliteDictionary {
        let connection = Connection::open_in_memory().unwrap_or_else(|_| unreachable!());
        connection
            .execute_batch(
                "CREATE TABLE words (word TEXT PRIMARY KEY, frequency INT, translation TEXT, ipa TEXT);
                 CREATE TABLE cedict_pinyin (pinyin TEXT PRIMARY KEY, words TEXT);
                 INSERT INTO words VALUES ('algorithm', 16455284, 'n. 算法', 'ˈælgərɪðəm');
                 INSERT INTO words VALUES ('the', 23135851162, 'art. 那|adv. 更加', 'ðə');
                 INSERT INTO words VALUES ('bare', 10, '', NULL);
                 INSERT INTO words VALUES ('nofreq', NULL, NULL, 'x');
                 INSERT INTO cedict_pinyin VALUES ('suanfa', '算法\narithmetic\nalgorithm\nmethod of calculation');",
            )
            .unwrap_or_else(|err| panic!("fixture: {err}"));
        SqliteDictionary::from_connection(connection)
    }

    #[test]
    fn annotation_splits_translations() {
        let dict = fixture();
        let annotation = dict.get_annotation("The");
        assert_eq!(
            annotation,
            Some(WordAnnotation {
                ipa: "ðə".to_owned(),
                translations: vec!["art. 那".to_owned(), "adv. 更加".to_owned()],
            })
        );
        assert_eq!(
            dict.get_annotation("algorithm").map(|a| a.ipa),
            Some("ˈælgərɪðəm".to_owned())
        );
        assert_eq!(dict.get_annotation("bare"), None);
        assert_eq!(dict.get_annotation("missing"), None);
    }

    #[test]
    fn pinyin_lookup_splits_lines() {
        let dict = fixture();
        let words = dict.get_pinyin_candidates("suanfa");
        assert_eq!(
            words,
            ["算法", "arithmetic", "algorithm", "method of calculation"]
        );
        assert!(dict.get_pinyin_candidates("nothing").is_empty());
        assert!(dict.get_pinyin_candidates("").is_empty());
    }

    #[test]
    fn loads_frequencies_with_null_as_zero() {
        let dict = fixture();
        let mut rows = dict.load_word_frequencies().unwrap_or_default();
        rows.sort();
        assert_eq!(rows.len(), 4);
        assert!(rows.contains(&("the".to_owned(), 23_135_851_162)));
        assert!(rows.contains(&("nofreq".to_owned(), 0)));
    }

    #[test]
    fn missing_file_is_an_error() {
        let missing = Path::new(env!("CARGO_MANIFEST_DIR")).join("does-not-exist.sqlite3");
        assert!(SqliteDictionary::open(&missing).is_err());
    }
}
