//! Text-Expander substitutions (`yem` -> `you expand me`).
//!
//! Persisted in a user-writable `substitutions.sqlite3` that is never
//! overwritten by upgrades (upstream schema), mirrored in a `HashMap` so the
//! per-keystroke lookup is O(1) and never touches SQLite.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use hallelujah_protocol::MAX_STRING_LEN;
use rusqlite::{params, Connection, TransactionBehavior};

use crate::error::{EngineError, EngineResult};

const SQL_CREATE: &str =
    "CREATE TABLE IF NOT EXISTS substitutions (key TEXT PRIMARY KEY, value TEXT)";
const SQL_SELECT_ALL: &str = "SELECT key, value FROM substitutions";
const SQL_INSERT: &str = "INSERT INTO substitutions (key, value) VALUES (?1, ?2)";
const SQL_DELETE: &str = "DELETE FROM substitutions WHERE key = ?1 COLLATE NOCASE";
const SQL_DELETE_MATCHING: &str =
    "DELETE FROM substitutions WHERE key = ?1 COLLATE NOCASE AND value = ?2";
const SQL_EXISTS_NOCASE: &str =
    "SELECT EXISTS(SELECT 1 FROM substitutions WHERE key = ?1 COLLATE NOCASE)";

/// Normalises a key: trimmed and lower-cased, since lookups use the
/// lower-cased typed buffer (upstream `self.substitutions[buffer]`).
fn normalize_key(key: &str) -> String {
    key.trim().to_lowercase()
}

fn is_valid_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_lowercase())
}

fn validate_value(value: &str) -> EngineResult<()> {
    if value.trim().is_empty() {
        return Err(EngineError::InvalidInput("substitution value is empty"));
    }
    if value.len() > MAX_STRING_LEN {
        return Err(EngineError::InvalidInput("substitution value is too long"));
    }
    Ok(())
}

/// SQLite-backed substitution table with an in-memory cache.
#[derive(Debug)]
pub struct SubstitutionStore {
    connection: Connection,
    cache: HashMap<String, String>,
}

impl SubstitutionStore {
    /// Opens (creating if needed) the database at `path`, creating missing
    /// parent directories.
    pub fn open(path: &Path) -> EngineResult<Self> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        Self::from_connection(Connection::open(path)?)
    }

    /// Opens a private in-memory store (tests, or when no data dir is set).
    pub fn open_in_memory() -> EngineResult<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(connection: Connection) -> EngineResult<Self> {
        connection.execute(SQL_CREATE, [])?;
        let mut store = Self {
            connection,
            cache: HashMap::new(),
        };
        store.reload()?;
        Ok(store)
    }

    /// Re-reads every row into the cache.
    pub fn reload(&mut self) -> EngineResult<()> {
        let mut statement = self.connection.prepare(SQL_SELECT_ALL)?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        let mut cache = HashMap::new();
        for row in rows {
            let (key, value) = row?;
            let key = normalize_key(&key);
            match value {
                Some(value) if !key.is_empty() && !value.is_empty() => {
                    cache.insert(key, value);
                }
                _ => {}
            }
        }
        self.cache = cache;
        Ok(())
    }

    /// Expansion of `key` (case-insensitive), O(1).
    pub fn get(&self, key: &str) -> Option<&str> {
        if key.chars().any(char::is_uppercase) || key.trim().len() != key.len() {
            return self.cache.get(&normalize_key(key)).map(String::as_str);
        }
        self.cache.get(key).map(String::as_str)
    }

    /// Adds or replaces `key -> value`.
    pub fn add(&mut self, key: &str, value: &str) -> EngineResult<()> {
        let key = normalize_key(key);
        if key.is_empty() {
            return Err(EngineError::InvalidInput("substitution key is empty"));
        }
        if !is_valid_key(&key) {
            return Err(EngineError::InvalidInput(
                "substitution key must contain ASCII letters only",
            ));
        }
        validate_value(value)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(SQL_DELETE, params![&key])?;
        tx.execute(SQL_INSERT, params![&key, value])?;
        tx.commit()?;
        self.cache.insert(key, value.to_owned());
        Ok(())
    }

    /// Removes `key`; returns whether it existed.
    pub fn remove(&mut self, key: &str) -> EngineResult<bool> {
        let key = normalize_key(key);
        let deleted = self.connection.execute(SQL_DELETE, params![key])?;
        let cached = self.cache.remove(&key).is_some();
        Ok(deleted > 0 || cached)
    }

    /// Apply the dialog's edits as one transaction. A stale editor must never
    /// overwrite a newer entry or remove another writer's changes.
    pub fn edit(
        &mut self,
        before: &[(String, String)],
        after: &[(String, String)],
    ) -> EngineResult<()> {
        if before == after {
            return Ok(());
        }
        let stale = EngineError::InvalidInput("substitutions changed since opening preferences");
        if before != self.all() {
            return Err(stale);
        }
        let next: HashMap<_, _> = after.iter().cloned().collect();
        if next.len() != after.len()
            || after
                .iter()
                .any(|(k, v)| !is_valid_key(k) || validate_value(v).is_err())
        {
            return Err(EngineError::InvalidInput("invalid shortcut or expansion"));
        }
        let before_keys: HashSet<&str> = before.iter().map(|(k, _)| k.as_str()).collect();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (key, value) in before {
            if next.get(key) != Some(value)
                && tx.execute(SQL_DELETE_MATCHING, params![key, value])? != 1
            {
                return Err(stale);
            }
        }
        for (key, value) in after {
            if self.cache.get(key) != Some(value) {
                if !before_keys.contains(key.as_str()) {
                    let exists: i64 =
                        tx.query_row(SQL_EXISTS_NOCASE, params![key], |row| row.get(0))?;
                    if exists != 0 {
                        return Err(stale);
                    }
                }
                tx.execute(SQL_INSERT, params![key, value])?;
            }
        }
        tx.commit()?;
        self.cache = next;
        Ok(())
    }

    /// All substitutions sorted by key.
    pub fn all(&self) -> Vec<(String, String)> {
        let mut entries: Vec<(String, String)> = self
            .cache
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        entries.sort();
        entries
    }

    /// Number of substitutions.
    pub fn len(&self) -> usize {
        self.cache.len()
    }

    /// `true` when there are no substitutions.
    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_changes_are_atomic_and_reject_stale_edits() {
        let mut store = SubstitutionStore::open_in_memory().unwrap();
        let entries = vec![("btw".to_owned(), "by the way".to_owned())];
        store.edit(&[], &entries).unwrap();
        store.reload().unwrap();
        assert_eq!(store.all(), entries);
        store.add("abc", "example").unwrap();
        assert!(store.edit(&entries, &[]).is_err());
        assert_eq!(store.len(), 2);
        store.edit(&store.all(), &[]).unwrap();
        store.reload().unwrap();
        assert!(store.is_empty());
    }

    #[test]
    fn add_get_remove_in_memory() {
        let mut store = SubstitutionStore::open_in_memory().unwrap_or_else(|e| panic!("{e}"));
        assert!(store.is_empty());
        store
            .add("yem", "you expand me")
            .unwrap_or_else(|e| panic!("{e}"));
        store
            .add("BTW", "by the way")
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(store.get("yem"), Some("you expand me"));
        assert_eq!(store.get("YEM"), Some("you expand me"));
        assert_eq!(store.get("btw"), Some("by the way"));
        assert_eq!(store.get("nope"), None);
        assert_eq!(
            store.all(),
            vec![
                ("btw".to_owned(), "by the way".to_owned()),
                ("yem".to_owned(), "you expand me".to_owned()),
            ]
        );

        store
            .add("yem", "you extend me")
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(store.get("yem"), Some("you extend me"));
        assert_eq!(store.len(), 2);

        assert!(store.remove("yem").unwrap_or(false));
        assert!(!store.remove("yem").unwrap_or(true));
        assert_eq!(store.get("yem"), None);
    }

    #[test]
    fn rejects_empty_key_or_value() {
        let mut store = SubstitutionStore::open_in_memory().unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(
            store.add("  ", "x"),
            Err(EngineError::InvalidInput(_))
        ));
        assert!(matches!(
            store.add("k", ""),
            Err(EngineError::InvalidInput(_))
        ));
        assert!(matches!(
            store.add("k", "   "),
            Err(EngineError::InvalidInput(_))
        ));
        assert!(matches!(
            store.add("k1", "x"),
            Err(EngineError::InvalidInput(_))
        ));
        let oversized = "a".repeat(MAX_STRING_LEN + 1);
        assert!(matches!(
            store.add("ok", &oversized),
            Err(EngineError::InvalidInput(_))
        ));
    }

    #[test]
    fn edit_validates_ascii_lowercase_keys_value_bounds_and_nocase_uniqueness() {
        let mut store = SubstitutionStore::open_in_memory().unwrap();
        // Uppercase key rejected
        assert!(matches!(
            store.edit(&[], &[("BTW".to_owned(), "by the way".to_owned())]),
            Err(EngineError::InvalidInput(_))
        ));
        // Non-ASCII / digit key rejected
        assert!(matches!(
            store.edit(&[], &[("a1".to_owned(), "x".to_owned())]),
            Err(EngineError::InvalidInput(_))
        ));
        assert!(matches!(
            store.edit(&[], &[("café".to_owned(), "x".to_owned())]),
            Err(EngineError::InvalidInput(_))
        ));
        // Whitespace-only value rejected
        assert!(matches!(
            store.edit(&[], &[("btw".to_owned(), "   ".to_owned())]),
            Err(EngineError::InvalidInput(_))
        ));
        // Oversized value rejected
        let oversized = "a".repeat(MAX_STRING_LEN + 1);
        assert!(matches!(
            store.edit(&[], &[("btw".to_owned(), oversized)]),
            Err(EngineError::InvalidInput(_))
        ));
        assert!(store.is_empty());

        // Max-length value accepted
        let exact_max = "a".repeat(MAX_STRING_LEN);
        store
            .edit(&[], &[("btw".to_owned(), exact_max.clone())])
            .unwrap();
        assert_eq!(store.get("btw"), Some(exact_max.as_str()));

        // External uppercase row with same key is rejected on conflicting insert
        let mut store2 = SubstitutionStore::open_in_memory().unwrap();
        store2
            .connection
            .execute(SQL_INSERT, params!["YEM", "external"])
            .unwrap();
        // Without reload, cache is empty so `before = []` passes, but SQL_EXISTS_NOCASE catches 'YEM'!
        assert!(matches!(
            store2.edit(&[], &[("yem".to_owned(), "mine".to_owned())]),
            Err(EngineError::InvalidInput(_))
        ));
        assert!(store2.is_empty());

        // `add` and `remove` also handle mixed-case rows via COLLATE NOCASE
        store2.add("yem", "updated").unwrap();
        assert_eq!(
            store2
                .connection
                .query_row("SELECT COUNT(*) FROM substitutions", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(store2.get("yem"), Some("updated"));
        assert!(store2.remove("YEM").unwrap());
        assert_eq!(
            store2
                .connection
                .query_row("SELECT COUNT(*) FROM substitutions", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn persists_across_reopen() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("engine-test-tmp");
        let path = dir.join(format!("substitutions-unit-{}.sqlite3", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let mut store = SubstitutionStore::open(&path).unwrap_or_else(|e| panic!("{e}"));
            store
                .add("yem", "you expand me")
                .unwrap_or_else(|e| panic!("{e}"));
        }
        let store = SubstitutionStore::open(&path).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(store.get("yem"), Some("you expand me"));
        drop(store);
        let _ = std::fs::remove_file(&path);
    }
}
