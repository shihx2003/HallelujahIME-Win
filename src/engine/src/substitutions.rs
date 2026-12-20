//! Text-Expander substitutions (`yem` -> `you expand me`).
//!
//! Persisted in a user-writable `substitutions.sqlite3` that is never
//! overwritten by upgrades (upstream schema), mirrored in a `HashMap` so the
//! per-keystroke lookup is O(1) and never touches SQLite.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{params, Connection};

use crate::error::{EngineError, EngineResult};

const SQL_CREATE: &str =
    "CREATE TABLE IF NOT EXISTS substitutions (key TEXT PRIMARY KEY, value TEXT)";
const SQL_SELECT_ALL: &str = "SELECT key, value FROM substitutions";
const SQL_UPSERT: &str = "INSERT OR REPLACE INTO substitutions (key, value) VALUES (?1, ?2)";
const SQL_DELETE: &str = "DELETE FROM substitutions WHERE key = ?1";

/// Normalises a key: trimmed and lower-cased, since lookups use the
/// lower-cased typed buffer (upstream `self.substitutions[buffer]`).
fn normalize_key(key: &str) -> String {
    key.trim().to_lowercase()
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
        if value.is_empty() {
            return Err(EngineError::InvalidInput("substitution value is empty"));
        }
        self.connection.execute(SQL_UPSERT, params![key, value])?;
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
                .any(|(k, v)| k.is_empty() || normalize_key(k) != *k || v.is_empty())
        {
            return Err(EngineError::InvalidInput("invalid shortcut or expansion"));
        }
        let tx = self.connection.transaction()?;
        for (key, value) in before {
            if next.get(key) != Some(value)
                && tx.execute(
                    "DELETE FROM substitutions WHERE key = ?1 COLLATE NOCASE AND value = ?2",
                    params![key, value],
                )? != 1
            {
                return Err(stale);
            }
        }
        for (key, value) in after {
            if self.cache.get(key) != Some(value) {
                tx.execute(
                    "INSERT INTO substitutions (key,value) VALUES (?1,?2)",
                    params![key, value],
                )?;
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
