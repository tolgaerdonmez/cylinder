//! The SQLite store shared by the journal and the audit log.
//!
//! One database file, WAL mode, a 5 s busy timeout and `BEGIN IMMEDIATE` for every write, so
//! short-lived processes on one box serialize their writes without a daemon.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, TransactionBehavior};

use crate::audit;
use crate::error::{Error, Result};

/// The schema version this build writes (`PRAGMA user_version`).
pub const SCHEMA_VERSION: i64 = 1;

/// The `tag` columns are not used; they stay so that versions that name them can open the file.
const SCHEMA: &str = r"
CREATE TABLE fibers (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    record TEXT NOT NULL,
    state TEXT NOT NULL,
    expires_at INTEGER,
    owner TEXT,
    lease_until INTEGER,
    created_at INTEGER NOT NULL,
    tag BLOB
);
CREATE TABLE effects (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    fiber_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    version INTEGER NOT NULL,
    label TEXT NOT NULL,
    payload TEXT,
    handle TEXT,
    state TEXT NOT NULL,
    owner TEXT,
    lease_until INTEGER,
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    created_at INTEGER NOT NULL,
    tag BLOB
);
CREATE INDEX effects_fiber ON effects (fiber_id, id);
CREATE INDEX effects_state ON effects (state);
CREATE TABLE audit (
    seq INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    plugin TEXT NOT NULL,
    action TEXT NOT NULL,
    subject TEXT NOT NULL,
    data TEXT NOT NULL,
    prev_hash TEXT NOT NULL,
    hash TEXT NOT NULL
);
CREATE TRIGGER audit_no_update BEFORE UPDATE ON audit
    BEGIN SELECT RAISE(ABORT, 'audit is append-only'); END;
CREATE TRIGGER audit_no_delete BEFORE DELETE ON audit
    BEGIN SELECT RAISE(ABORT, 'audit is append-only'); END;
";

/// Milliseconds since the Unix epoch.
#[must_use]
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Who caused an operation; recorded in every audit record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cause {
    /// The plugin (fiber) name.
    pub plugin: String,
}

impl Cause {
    /// A cause attributed to `plugin`.
    pub fn new(plugin: impl Into<String>) -> Self {
        Self {
            plugin: plugin.into(),
        }
    }
}

impl From<&crate::runtime::Ctx> for Cause {
    fn from(ctx: &crate::runtime::Ctx) -> Self {
        Self::new(ctx.plugin_name())
    }
}

/// A write transaction. Audit appended through it commits or rolls back with the operation.
pub struct Tx<'c> {
    tx: rusqlite::Transaction<'c>,
}

impl Tx<'_> {
    /// The underlying connection, for the operation's own statements.
    #[must_use]
    pub fn conn(&self) -> &Connection {
        &self.tx
    }

    /// Appends an audit record inside this transaction.
    ///
    /// # Errors
    ///
    /// Any database error; the caller's operation must then fail.
    pub fn audit(
        &self,
        cause: &Cause,
        action: &str,
        subject: &str,
        data: &serde_json::Value,
    ) -> Result<()> {
        audit::append(&self.tx, cause, action, subject, data)
    }
}

/// The SQLite store.
pub struct Store {
    conn: Mutex<Connection>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Store")
    }
}

impl Store {
    /// Opens (creating if needed) the database at `path`.
    ///
    /// # Errors
    ///
    /// A database error, or a schema newer than this build.
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    /// An in-memory database, for tests.
    ///
    /// # Errors
    ///
    /// A database error.
    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        match version {
            0 => {
                tx.execute_batch(SCHEMA)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            SCHEMA_VERSION => {}
            newer => {
                return Err(Error::Journal(format!(
                    "database schema version {newer} is newer than this build supports \
                     ({SCHEMA_VERSION}); refusing to touch it"
                )));
            }
        }
        tx.commit()?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Runs `f` in an immediate write transaction; commits if it returns `Ok`.
    ///
    /// # Errors
    ///
    /// The error of `f` or of the commit; the transaction is rolled back.
    pub fn write<T>(&self, f: impl FnOnce(&Tx<'_>) -> Result<T>) -> Result<T> {
        let mut conn = self.lock();
        let tx = Tx {
            tx: conn.transaction_with_behavior(TransactionBehavior::Immediate)?,
        };
        let out = f(&tx)?;
        tx.tx.commit()?;
        Ok(out)
    }

    /// Runs `f` with the connection, for reads.
    ///
    /// # Errors
    ///
    /// The error of `f`.
    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        f(&self.lock())
    }

    /// The raw connection. For diagnostics and tests (fault injection); plugins are trusted
    /// code, so this is a convenience, not a boundary.
    pub fn raw(&self) -> MutexGuard<'_, Connection> {
        self.lock()
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
