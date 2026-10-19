//! The shared `state` service: transactional JSON documents in the store's database.
//!
//! Keys are paths. A plugin reads and writes its own namespace (`<plugin>/...`) and the shared
//! one (`shared/...`), nothing else. Every document carries a version that starts at 1 and grows
//! with each write; a write may name the version it expects (`0` = must not exist), so plugins
//! can update shared documents without losing each other's changes. After a write commits,
//! [`StateChanged`] is emitted.

use std::sync::Arc;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::Error;
use crate::event::{Event, mode};
use crate::plugin::Service;
use crate::runtime::Ctx;
use crate::store::{Store, now_ms};

const TABLE: &str = "CREATE TABLE IF NOT EXISTS shared_state (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    version INTEGER NOT NULL,
    writer TEXT NOT NULL,
    updated_at INTEGER NOT NULL
)";

/// The longest key accepted.
pub const MAX_KEY: usize = 512;

/// The namespace every plugin may use.
pub const SHARED: &str = "shared/";

/// One stored document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// The key.
    pub key: String,
    /// The value.
    pub value: Value,
    /// Its version.
    pub version: u64,
    /// The plugin that wrote it last.
    pub writer: String,
}

/// One operation of a transaction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Op {
    /// Stores `value` under `key`.
    Put {
        /// The key.
        key: String,
        /// The value.
        value: Value,
        /// The version the document must have (`0` = absent).
        #[serde(default)]
        expect: Option<u64>,
    },
    /// Removes `key`.
    Delete {
        /// The key.
        key: String,
        /// The version the document must have.
        #[serde(default)]
        expect: Option<u64>,
    },
}

/// Why a state operation failed.
#[derive(Debug, thiserror::Error)]
pub enum StateError {
    /// The key is outside the caller's namespaces.
    #[error("`{key}` is outside `{plugin}/` and `shared/`")]
    Namespace {
        /// The key.
        key: String,
        /// The calling plugin.
        plugin: String,
    },
    /// The key is empty, too long or contains NUL.
    #[error("invalid key `{0}`")]
    Key(String),
    /// The document's version is not the expected one.
    #[error("`{key}` is at version {found}, expected {expected}")]
    Conflict {
        /// The key.
        key: String,
        /// The expected version.
        expected: u64,
        /// The stored version (0 = absent).
        found: u64,
    },
    /// The store failed.
    #[error(transparent)]
    Store(#[from] Error),
}

impl From<rusqlite::Error> for StateError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Store(Error::Store(e))
    }
}

/// What [`StateChanged`] carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateChange {
    /// The key.
    pub key: String,
    /// The writing plugin.
    pub writer: String,
    /// The new version, or `None` when deleted.
    pub version: Option<u64>,
}

/// Emitted after each committed write, once per changed key.
pub struct StateChanged;

impl Event for StateChanged {
    const NAME: &'static str = "state/changed";
    type Args = StateChange;
    type Out = ();
    type Mode = mode::Emit;
}

/// The `state` service.
#[derive(Debug, Clone)]
pub struct SharedState {
    store: Arc<Store>,
}

impl Service for SharedState {
    const NAME: &'static str = "state";
}

fn check(plugin: &str, key: &str) -> Result<(), StateError> {
    if key.is_empty() || key.len() > MAX_KEY || key.contains('\0') {
        return Err(StateError::Key(key.chars().take(80).collect()));
    }
    let own = format!("{plugin}/");
    let rest = key.strip_prefix(&own).or_else(|| key.strip_prefix(SHARED));
    match rest {
        Some(rest) if !rest.is_empty() => Ok(()),
        _ => Err(StateError::Namespace {
            key: key.to_owned(),
            plugin: plugin.to_owned(),
        }),
    }
}

fn current(conn: &rusqlite::Connection, key: &str) -> Result<u64, StateError> {
    let v: Option<i64> = conn
        .query_row(
            "SELECT version FROM shared_state WHERE key = ?1",
            [key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(v.and_then(|v| u64::try_from(v).ok()).unwrap_or(0))
}

impl SharedState {
    /// The service over `store`, creating its table if needed.
    ///
    /// # Errors
    ///
    /// A database error.
    pub fn open(store: Arc<Store>) -> Result<Self, Error> {
        store.raw().execute(TABLE, [])?;
        Ok(Self { store })
    }

    /// A handle that acts as the plugin behind `ctx` and emits [`StateChanged`] through it.
    #[must_use]
    pub fn scoped(&self, ctx: &Ctx) -> StateHandle {
        StateHandle {
            state: self.clone(),
            plugin: ctx.plugin_name(),
            ctx: Some(ctx.clone()),
        }
    }

    /// A handle acting as `plugin` that emits nothing (for host code without a context).
    #[must_use]
    pub fn as_plugin(&self, plugin: &str) -> StateHandle {
        StateHandle {
            state: self.clone(),
            plugin: plugin.to_owned(),
            ctx: None,
        }
    }
}

/// The `state` service as one plugin sees it.
#[derive(Debug, Clone)]
pub struct StateHandle {
    state: SharedState,
    plugin: String,
    ctx: Option<Ctx>,
}

impl StateHandle {
    /// The document under `key`.
    ///
    /// # Errors
    ///
    /// A namespace or database error.
    pub fn get(&self, key: &str) -> Result<Option<Entry>, StateError> {
        check(&self.plugin, key)?;
        let row: Option<(String, i64, String)> = self.state.store.read(|conn| {
            Ok(conn
                .query_row(
                    "SELECT value, version, writer FROM shared_state WHERE key = ?1",
                    [key],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?)
        })?;
        Ok(row.map(|(value, version, writer)| Entry {
            key: key.to_owned(),
            value: serde_json::from_str(&value).unwrap_or(Value::Null),
            version: u64::try_from(version).unwrap_or(0),
            writer,
        }))
    }

    /// Every document whose key starts with `prefix`, in key order.
    ///
    /// # Errors
    ///
    /// A namespace or database error.
    pub fn list(&self, prefix: &str) -> Result<Vec<Entry>, StateError> {
        check(&self.plugin, &format!("{prefix}x"))?;
        let rows: Vec<(String, String, i64, String)> = self.state.store.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT key, value, version, writer FROM shared_state
                 WHERE substr(key, 1, length(?1)) = ?1 ORDER BY key",
            )?;
            let rows = stmt.query_map([prefix], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        Ok(rows
            .into_iter()
            .map(|(key, value, version, writer)| Entry {
                key,
                value: serde_json::from_str(&value).unwrap_or(Value::Null),
                version: u64::try_from(version).unwrap_or(0),
                writer,
            })
            .collect())
    }

    /// Stores `value` under `key` and returns the new version.
    ///
    /// # Errors
    ///
    /// A namespace, conflict or database error.
    pub fn put(&self, key: &str, value: Value, expect: Option<u64>) -> Result<u64, StateError> {
        let versions = self.transaction(&[Op::Put {
            key: key.to_owned(),
            value,
            expect,
        }])?;
        Ok(versions[0].unwrap_or(0))
    }

    /// Removes `key`; returns whether it existed.
    ///
    /// # Errors
    ///
    /// A namespace, conflict or database error.
    pub fn delete(&self, key: &str, expect: Option<u64>) -> Result<bool, StateError> {
        let existed = self.get(key)?.is_some();
        self.transaction(&[Op::Delete {
            key: key.to_owned(),
            expect,
        }])?;
        Ok(existed)
    }

    /// Applies every operation or none; returns each operation's new version (`None` for
    /// deletes).
    ///
    /// # Errors
    ///
    /// The first namespace or conflict error (nothing applied), or a database error.
    pub fn transaction(&self, ops: &[Op]) -> Result<Vec<Option<u64>>, StateError> {
        for op in ops {
            let (Op::Put { key, .. } | Op::Delete { key, .. }) = op;
            check(&self.plugin, key)?;
        }
        let plugin = self.plugin.clone();
        let mut conflict: Option<StateError> = None;
        let result = self.state.store.write(|tx| {
            let conn = tx.conn();
            let mut out = Vec::with_capacity(ops.len());
            for op in ops {
                let (Op::Put { key, expect, .. } | Op::Delete { key, expect }) = op;
                let found = current(conn, key).map_err(|e| match e {
                    StateError::Store(e) => e,
                    other => Error::Journal(other.to_string()),
                })?;
                if let Some(expected) = *expect
                    && expected != found
                {
                    conflict = Some(StateError::Conflict {
                        key: key.clone(),
                        expected,
                        found,
                    });
                    return Err(Error::Journal("conflict".to_owned()));
                }
                match op {
                    Op::Put { key, value, .. } => {
                        let version = found + 1;
                        conn.execute(
                            "INSERT INTO shared_state (key, value, version, writer, updated_at)
                             VALUES (?1, ?2, ?3, ?4, ?5)
                             ON CONFLICT (key) DO UPDATE SET value = ?2, version = ?3,
                                 writer = ?4, updated_at = ?5",
                            params![
                                key,
                                value.to_string(),
                                i64::try_from(version).unwrap_or(i64::MAX),
                                plugin,
                                now_ms()
                            ],
                        )?;
                        out.push(Some(version));
                    }
                    Op::Delete { key, .. } => {
                        conn.execute("DELETE FROM shared_state WHERE key = ?1", [key])?;
                        out.push(None);
                    }
                }
            }
            Ok(out)
        });
        let versions = match (result, conflict) {
            (_, Some(conflict)) => return Err(conflict),
            (Err(e), None) => return Err(e.into()),
            (Ok(v), None) => v,
        };
        if let Some(ctx) = &self.ctx {
            for (op, version) in ops.iter().zip(&versions) {
                let (Op::Put { key, .. } | Op::Delete { key, .. }) = op;
                ctx.emit::<StateChanged>(&StateChange {
                    key: key.clone(),
                    writer: self.plugin.clone(),
                    version: *version,
                });
            }
        }
        Ok(versions)
    }
}
