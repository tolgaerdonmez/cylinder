//! The hub's own `SQLite` file. It holds what boxes and devices handed in, nothing of cylinder's
//! state, and is safe to delete: boxes send their recent history again.

use std::cell::Cell;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use cylinder_approval::Signed;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::auth::refused;
use crate::error::ApiResult;

/// The database file inside the hub's folder.
pub const DB_FILE: &str = "hub.db";

/// One day in milliseconds.
pub const DAY_MS: i64 = 86_400_000;
/// How long activity and resolved requests are kept.
pub const KEEP_MS: i64 = 90 * DAY_MS;
/// How long change events are kept for clients that resume.
pub const KEEP_EVENTS_MS: i64 = 7 * DAY_MS;

const SCHEMA: &str = r"
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS counter (id INTEGER PRIMARY KEY CHECK (id = 1), seq INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS roster (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version INTEGER NOT NULL, signed TEXT NOT NULL, body TEXT NOT NULL, at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS boxes (
    name TEXT PRIMARY KEY, key TEXT NOT NULL, active INTEGER NOT NULL,
    last_seen_at INTEGER, audit_seq INTEGER, audit_hash TEXT
);
CREATE TABLE IF NOT EXISTS devices (
    id TEXT PRIMARY KEY, name TEXT NOT NULL, auth_key TEXT NOT NULL, active INTEGER NOT NULL,
    left_self INTEGER NOT NULL DEFAULT 0, last_seen_at INTEGER, last_decision_at INTEGER
);
CREATE TABLE IF NOT EXISTS pairings (
    id TEXT PRIMARY KEY, box TEXT NOT NULL, state TEXT NOT NULL, expires_at INTEGER NOT NULL,
    claim TEXT, device TEXT, auth_key TEXT, decide_key TEXT, reason TEXT
);
CREATE TABLE IF NOT EXISTS requests (
    id TEXT PRIMARY KEY, seq INTEGER NOT NULL, box TEXT NOT NULL, kind TEXT NOT NULL,
    tier TEXT NOT NULL, title TEXT NOT NULL, state TEXT NOT NULL,
    created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL, digest TEXT NOT NULL,
    signed TEXT NOT NULL, body TEXT NOT NULL, resolution TEXT, last_refusal TEXT,
    resolved_at INTEGER
);
CREATE INDEX IF NOT EXISTS requests_seq ON requests (seq);
CREATE INDEX IF NOT EXISTS requests_state ON requests (state, box);
CREATE TABLE IF NOT EXISTS decisions (
    request TEXT PRIMARY KEY, device TEXT NOT NULL, signed TEXT NOT NULL, at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS commands (
    id TEXT PRIMARY KEY, box TEXT NOT NULL, grant_id TEXT NOT NULL, device TEXT NOT NULL,
    signed TEXT NOT NULL, state TEXT NOT NULL, at INTEGER NOT NULL, message TEXT,
    expires_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS commands_box ON commands (box, state);
CREATE TABLE IF NOT EXISTS grants (
    box TEXT NOT NULL, id TEXT NOT NULL, seq INTEGER NOT NULL, state TEXT NOT NULL,
    tier TEXT NOT NULL, parent TEXT, max_expires_at INTEGER, body TEXT NOT NULL,
    reported_at INTEGER NOT NULL, PRIMARY KEY (box, id)
);
CREATE INDEX IF NOT EXISTS grants_state ON grants (state, tier);
CREATE TABLE IF NOT EXISTS activity (
    seq INTEGER PRIMARY KEY, box TEXT NOT NULL, audit_seq INTEGER, hash TEXT, at INTEGER NOT NULL,
    action TEXT NOT NULL, level TEXT NOT NULL, grant_id TEXT, request TEXT, tier TEXT,
    decided_by TEXT, device TEXT, job TEXT, profile TEXT, requester TEXT,
    title TEXT NOT NULL, detail TEXT
);
CREATE INDEX IF NOT EXISTS activity_box ON activity (box, at);
CREATE INDEX IF NOT EXISTS activity_level ON activity (level, seq);
CREATE INDEX IF NOT EXISTS activity_audit ON activity (box, audit_seq);
CREATE TABLE IF NOT EXISTS undone (
    request TEXT NOT NULL, decision TEXT NOT NULL, PRIMARY KEY (request, decision)
);
CREATE TABLE IF NOT EXISTS events (
    seq INTEGER PRIMARY KEY, at INTEGER NOT NULL, topic TEXT NOT NULL, box TEXT,
    id TEXT NOT NULL, state TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS nonces (
    signer TEXT NOT NULL, nonce TEXT NOT NULL, digest TEXT NOT NULL, until INTEGER NOT NULL,
    PRIMARY KEY (signer, nonce)
);
CREATE TABLE IF NOT EXISTS push_targets (
    device TEXT PRIMARY KEY, token TEXT NOT NULL, topic TEXT NOT NULL, environment TEXT NOT NULL,
    since INTEGER NOT NULL, refused TEXT
);
CREATE TABLE IF NOT EXISTS pushes (
    request TEXT NOT NULL, device TEXT NOT NULL, state TEXT NOT NULL, tries INTEGER NOT NULL,
    next_at INTEGER NOT NULL, PRIMARY KEY (request, device)
);
";

/// Columns that came after the first release, for a database an older hub made.
/// - `held_decision` and `held_until` of a request: the digest of the decision its box holds, and
///   when that counts, by the hub's clock.
/// - `request` of a command: the request it is about, for a command about a decision. `grant_id`
///   is then the grant that was asked for, which the command does not touch.
const COLUMNS_SINCE: [(&str, &str, &str); 3] = [
    ("requests", "held_decision", "TEXT"),
    ("requests", "held_until", "INTEGER"),
    ("commands", "request", "TEXT"),
];

/// Requests whose deadline the hub looks after. One whose decision is held was answered in time,
/// and its box says how it ends. A box that left the roster says nothing any more.
const EXPIRES: &str = "state IN ('pending', 'submitted')
    AND (held_until IS NULL OR box NOT IN (SELECT name FROM boxes WHERE active = 1))";

/// The open database.
#[derive(Debug)]
pub struct Store {
    conn: Mutex<Connection>,
}

/// One write transaction at one moment in time.
#[derive(Debug)]
pub struct Tx<'a> {
    /// The `SQLite` transaction.
    pub conn: &'a Transaction<'a>,
    /// The hub's time for everything in this transaction.
    pub now: i64,
    changed: Cell<bool>,
}

impl Tx<'_> {
    /// The next number of the one counter every change gets.
    ///
    /// # Errors
    ///
    /// A database error.
    pub fn next_seq(&self) -> ApiResult<i64> {
        self.changed.set(true);
        Ok(self.conn.query_row(
            "UPDATE counter SET seq = seq + 1 WHERE id = 1 RETURNING seq",
            [],
            |r| r.get(0),
        )?)
    }

    /// Records a thin change event and returns its number.
    ///
    /// # Errors
    ///
    /// A database error.
    pub fn event(&self, topic: &str, name: Option<&str>, id: &str, state: &str) -> ApiResult<i64> {
        let seq = self.next_seq()?;
        self.event_at(seq, topic, name, id, state)?;
        Ok(seq)
    }

    /// Records a change event under a number that was already taken.
    ///
    /// # Errors
    ///
    /// A database error.
    pub fn event_at(
        &self,
        seq: i64,
        topic: &str,
        name: Option<&str>,
        id: &str,
        state: &str,
    ) -> ApiResult<()> {
        self.conn.execute(
            "INSERT INTO events (seq, at, topic, box, id, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![seq, self.now, topic, name, id, state],
        )?;
        Ok(())
    }

    /// Wakes waiting calls although no numbered change happened (pairing states).
    pub fn wake(&self) {
        self.changed.set(true);
    }
}

impl Store {
    /// Opens (creating if needed) the database in `dir`. A new one starts its numbers at `now`,
    /// so that every number of an earlier database is too old to resume from.
    ///
    /// # Errors
    ///
    /// The file cannot be opened or written.
    pub fn open(dir: &Path, now: i64) -> rusqlite::Result<Self> {
        let conn = Connection::open(dir.join(DB_FILE))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(SCHEMA)?;
        conn.execute_batch("BEGIN IMMEDIATE")?;
        add_columns(&conn)?;
        if conn.execute(
            "INSERT OR IGNORE INTO counter (id, seq) VALUES (1, ?1)",
            [now],
        )? > 0
        {
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('events_floor', ?1)",
                [now.to_string()],
            )?;
        }
        conn.execute_batch("COMMIT")?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `f` in one transaction that commits only when `f` succeeds. The second value is the
    /// counter when waiting calls must look again.
    ///
    /// # Errors
    ///
    /// The error of `f`, or a database error.
    pub fn write<T>(
        &self,
        now: i64,
        f: impl FnOnce(&Tx<'_>) -> ApiResult<T>,
    ) -> ApiResult<(T, Option<i64>)> {
        let mut conn = self.lock();
        let db = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let tx = Tx {
            conn: &db,
            now,
            changed: Cell::new(false),
        };
        let out = f(&tx)?;
        let changed = if tx.changed.get() {
            Some(seq(&db)?)
        } else {
            None
        };
        db.commit()?;
        Ok((out, changed))
    }

    /// Runs `f` on the connection for reading.
    ///
    /// # Errors
    ///
    /// The error of `f`.
    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> ApiResult<T>) -> ApiResult<T> {
        f(&self.lock())
    }
}

fn add_columns(conn: &Connection) -> rusqlite::Result<()> {
    for (table, name, kind) in COLUMNS_SINCE {
        let there: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
            [table, name],
            |r| r.get(0),
        )?;
        if !there {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {name} {kind}"))?;
        }
    }
    Ok(())
}

/// The digest a command and a box name a decision by.
///
/// # Errors
///
/// `signed` is not the text of a signed body.
pub fn decision_digest(signed: &str) -> ApiResult<String> {
    let signed: Signed = serde_json::from_str(signed)?;
    let body = signed.body_bytes().map_err(|r| refused(&r))?;
    Ok(cylinder_approval::digest(&body))
}

/// Whether a box said that this decision was taken back. It never counts again.
///
/// # Errors
///
/// A database error.
pub fn was_undone(conn: &Connection, request: &str, decision: &str) -> ApiResult<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM undone WHERE request = ?1 AND decision = ?2)",
        [request, decision],
        |r| r.get(0),
    )?)
}

/// The newest number given to a change.
///
/// # Errors
///
/// A database error.
pub fn seq(conn: &Connection) -> ApiResult<i64> {
    Ok(conn.query_row("SELECT seq FROM counter WHERE id = 1", [], |r| r.get(0))?)
}

/// A value from `meta`.
///
/// # Errors
///
/// A database error.
pub fn meta(conn: &Connection, key: &str) -> ApiResult<Option<String>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

/// Writes a value to `meta`.
///
/// # Errors
///
/// A database error.
pub fn set_meta(conn: &Connection, key: &str, value: &str) -> ApiResult<()> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [key, value],
    )?;
    Ok(())
}

/// Moves everything whose time has come: overdue requests, commands, offers and grants. Returns
/// when to look again.
///
/// # Errors
///
/// A database error.
pub fn sweep(tx: &Tx<'_>) -> ApiResult<Option<i64>> {
    let now = tx.now;
    let overdue: Vec<(String, String, i64)> = tx
        .conn
        .prepare_cached(&format!(
            "SELECT id, box, expires_at FROM requests WHERE {EXPIRES} AND expires_at <= ?1"
        ))?
        .query_map([now], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    for (id, name, at) in overdue {
        let seq = tx.event("request", Some(&name), &id, "expired")?;
        let resolution = serde_json::json!({
            "decision": null, "decided_by": "system", "device": null, "at": at,
            "note": null, "confirmed_by_box": false,
        });
        tx.conn.execute(
            "UPDATE requests SET state = 'expired', seq = ?2, resolution = ?3, resolved_at = ?4,
                                 held_decision = NULL, held_until = NULL
             WHERE id = ?1",
            params![id, seq, resolution.to_string(), at],
        )?;
    }
    let commands: Vec<(String, String, String)> = tx
        .conn
        .prepare_cached(
            "SELECT id, box, grant_id FROM commands WHERE state = 'queued' AND expires_at <= ?1",
        )?
        .query_map([now], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    for (id, name, grant) in commands {
        tx.conn.execute(
            "UPDATE commands SET state = 'expired', at = ?2 WHERE id = ?1",
            params![id, now],
        )?;
        tx.event("command", Some(&name), &id, "expired")?;
        crate::grants::touch(tx, &name, &grant)?;
    }
    let grants: Vec<(String, String)> = tx
        .conn
        .prepare_cached(
            "SELECT box, id FROM grants WHERE state = 'active' AND max_expires_at <= ?1",
        )?
        .query_map([now], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (name, id) in grants {
        crate::grants::set_state(tx, &name, &id, "expired")?;
    }
    if tx.conn.execute(
        "UPDATE pairings SET state = 'expired'
         WHERE state IN ('open', 'claimed') AND expires_at <= ?1",
        [now],
    )? > 0
    {
        tx.wake();
    }
    Ok(tx.conn.query_row(
        &format!(
            "SELECT MIN(at) FROM (
            SELECT MIN(expires_at) AS at FROM requests WHERE {EXPIRES}
            UNION ALL SELECT MIN(expires_at) FROM commands WHERE state = 'queued'
            UNION ALL SELECT MIN(max_expires_at) FROM grants WHERE state = 'active'
            UNION ALL SELECT MIN(expires_at) FROM pairings WHERE state IN ('open', 'claimed'))"
        ),
        [],
        |r| r.get(0),
    )?)
}

/// Drops what is older than the hub keeps: activity, resolved requests and ended grants after 90
/// days, events after 7, used nonces once they cannot be replayed.
///
/// # Errors
///
/// A database error.
pub fn retain(tx: &Tx<'_>) -> ApiResult<()> {
    let old = tx.now - KEEP_MS;
    let conn = tx.conn;
    conn.execute("DELETE FROM activity WHERE at < ?1", [old])?;
    conn.execute(
        "DELETE FROM decisions WHERE request IN (SELECT id FROM requests WHERE resolved_at < ?1)",
        [old],
    )?;
    conn.execute("DELETE FROM requests WHERE resolved_at < ?1", [old])?;
    conn.execute(
        "DELETE FROM undone WHERE request NOT IN (SELECT id FROM requests)",
        [],
    )?;
    conn.execute(
        "DELETE FROM commands WHERE state != 'queued' AND at < ?1",
        [old],
    )?;
    conn.execute(
        "DELETE FROM grants WHERE state != 'active' AND reported_at < ?1",
        [old],
    )?;
    conn.execute(
        "DELETE FROM pairings WHERE state NOT IN ('open', 'claimed') AND expires_at < ?1",
        [tx.now - DAY_MS],
    )?;
    conn.execute("DELETE FROM nonces WHERE until < ?1", [tx.now])?;
    conn.execute(
        "DELETE FROM pushes WHERE request NOT IN (SELECT id FROM requests)",
        [],
    )?;
    let events = tx.now - KEEP_EVENTS_MS;
    let floor: Option<i64> =
        conn.query_row("SELECT MAX(seq) FROM events WHERE at < ?1", [events], |r| {
            r.get(0)
        })?;
    if let Some(floor) = floor {
        conn.execute("DELETE FROM events WHERE seq <= ?1", [floor])?;
        set_meta(conn, "events_floor", &floor.to_string())?;
    }
    Ok(())
}
