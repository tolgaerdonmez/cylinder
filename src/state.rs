//! The cylinder state directory, the journal stored in it and cylinder's own tables.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cylinder_core::{Journal, Roots, Store};
use rusqlite::OptionalExtension;

/// The database file inside the state directory.
pub const DB_FILE: &str = "cylinder.db";

/// The version of cylinder's own tables (`grants`, `pushes`), kept in `app_meta`.
pub const APP_SCHEMA: i64 = 1;

const APP_TABLES: &str = r"
CREATE TABLE IF NOT EXISTS app_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS grants (
    id TEXT PRIMARY KEY,
    subject TEXT NOT NULL,
    profile TEXT NOT NULL,
    requester TEXT NOT NULL,
    state TEXT NOT NULL,
    request TEXT NOT NULL,
    verdict TEXT NOT NULL,
    summary TEXT NOT NULL,
    code TEXT,
    quote TEXT,
    factor TEXT,
    error TEXT,
    fiber_id TEXT,
    lease_hash TEXT,
    created_at INTEGER NOT NULL,
    decided_at INTEGER,
    pending_until INTEGER,
    issued_at INTEGER,
    max_expires_at INTEGER,
    last_used_at INTEGER,
    end_on_exit INTEGER NOT NULL DEFAULT 0,
    ended_at INTEGER
);
CREATE INDEX IF NOT EXISTS grants_state ON grants (state);
CREATE TABLE IF NOT EXISTS pushes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    grant_id TEXT NOT NULL,
    local_ref TEXT NOT NULL,
    local_sha TEXT NOT NULL,
    remote_ref TEXT NOT NULL,
    at INTEGER NOT NULL
);
";

/// Columns added to `grants` after schema 1. They are nullable and added when missing, so an older
/// `cy` keeps working on the same database and ignores them.
const GRANT_COLUMNS: [(&str, &str); 13] = [
    ("explanation", "TEXT"),
    ("prompt", "TEXT"),
    ("note", "TEXT"),
    ("decided_by", "TEXT"),
    ("device", "TEXT"),
    ("approved_until", "INTEGER"),
    ("scope", "TEXT"),
    ("command", "TEXT"),
    ("run_started_at", "INTEGER"),
    ("partial", "TEXT"),
    ("refused", "TEXT"),
    ("guards", "TEXT"),
    ("plugins", "TEXT"),
];

fn missing_grant_columns(
    conn: &rusqlite::Connection,
) -> rusqlite::Result<Vec<(&'static str, &'static str)>> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('grants')")?;
    let present = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(GRANT_COLUMNS
        .into_iter()
        .filter(|(name, _)| !present.iter().any(|p| p == name))
        .collect())
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

fn absolute_var(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn xdg(var: &str, fallback: &str) -> Option<PathBuf> {
    absolute_var(var)
        .or_else(|| home().map(|h| h.join(fallback)))
        .map(|base| base.join("cylinder"))
}

/// The state directory: `CYLINDER_STATE_DIR`, else `$XDG_STATE_HOME/cylinder`, else
/// `~/.local/state/cylinder`; under `cy-priv` always the fixed one.
#[must_use]
pub fn state_dir() -> Option<PathBuf> {
    if let Some(roots) = crate::privileged::active() {
        return Some(roots.state.clone());
    }
    std::env::var_os("CYLINDER_STATE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| xdg("XDG_STATE_HOME", ".local/state"))
}

/// The owner config directory: `CYLINDER_CONFIG_DIR`, else `$XDG_CONFIG_HOME/cylinder`, else
/// `~/.config/cylinder`; under `cy-priv` always the fixed one.
#[must_use]
pub fn config_dir() -> Option<PathBuf> {
    if let Some(roots) = crate::privileged::active() {
        return Some(roots.config.clone());
    }
    std::env::var_os("CYLINDER_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| xdg("XDG_CONFIG_HOME", ".config"))
}

/// Where grant workspaces live: `CYLINDER_WORKSPACE_DIR`, else `$XDG_RUNTIME_DIR/cylinder` on
/// Linux (tmpfs, gone at reboot), else `$TMPDIR/cylinder` (macOS), else the state directory;
/// under `cy-priv` always the fixed one.
#[must_use]
pub fn workspace_root(state: &Path) -> PathBuf {
    if let Some(roots) = crate::privileged::active() {
        return roots.workspaces.clone();
    }
    if let Some(dir) = absolute_var("CYLINDER_WORKSPACE_DIR") {
        return dir;
    }
    let runtime = if cfg!(target_os = "linux") {
        absolute_var("XDG_RUNTIME_DIR")
    } else {
        None
    };
    runtime
        .or_else(|| absolute_var("TMPDIR"))
        .map_or_else(|| state.join("workspaces"), |d| d.join("cylinder"))
}

fn absolute(dir: &Path) -> PathBuf {
    std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf())
}

/// The directory of `cy run` locks: `<state>/run`, under `cy-priv` the fixed one.
#[must_use]
pub fn run_root(state: &Path) -> PathBuf {
    crate::privileged::active().map_or_else(|| absolute(state).join("run"), |r| r.run.clone())
}

/// The fixed roots compensators may derive targets from.
#[must_use]
pub fn roots(dir: &Path, workspaces: &Path) -> Roots {
    let dir = absolute(dir);
    Roots::new()
        .with("workspaces", absolute(workspaces))
        .with("tokens", dir.join("tokens"))
        .with("run", run_root(&dir))
}

/// Whether the state directory already holds a database.
#[must_use]
pub fn exists(dir: &Path) -> bool {
    dir.join(DB_FILE).exists()
}

/// Opens (creating with mode 0700 if needed) the state directory's journal and cylinder's tables,
/// with workspaces in their default place.
///
/// # Errors
///
/// The directory cannot be created, the database cannot be opened, or cylinder's tables are
/// newer than this build.
pub fn open(dir: &Path) -> Result<Arc<Journal>, String> {
    open_with(dir, &workspace_root(dir))
}

/// [`open`] with workspaces under `workspaces`.
///
/// # Errors
///
/// As [`open`].
pub fn open_with(dir: &Path, workspaces: &Path) -> Result<Arc<Journal>, String> {
    crate::fsutil::private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let store = Store::open(&dir.join(DB_FILE)).map_err(|e| e.to_string())?;
    let ready = store
        .read(|conn| {
            let schema: Option<String> = conn
                .query_row("SELECT value FROM app_meta WHERE key = 'schema'", [], |r| {
                    r.get(0)
                })
                .optional()
                .unwrap_or(None);
            Ok(schema.as_deref() == Some("1")
                && missing_grant_columns(conn)?.is_empty()
                && !crate::approval::store::is_older(conn)?)
        })
        .map_err(|e| e.to_string())?;
    if ready {
        return Ok(Arc::new(Journal::new(
            Arc::new(store),
            roots(dir, workspaces),
        )));
    }
    store
        .write(|tx| {
            let conn = tx.conn();
            conn.execute_batch(APP_TABLES)?;
            let version: Option<String> = conn
                .query_row("SELECT value FROM app_meta WHERE key = 'schema'", [], |r| {
                    r.get(0)
                })
                .optional()?;
            match version.as_deref().map(str::parse::<i64>) {
                None => {
                    conn.execute(
                        "INSERT INTO app_meta (key, value) VALUES ('schema', ?1)",
                        [APP_SCHEMA.to_string()],
                    )?;
                }
                Some(Ok(APP_SCHEMA)) => {}
                Some(Ok(newer)) if newer > APP_SCHEMA => {
                    return Err(cylinder_core::Error::Journal(format!(
                        "cylinder tables version {newer} are newer than this build supports \
                         ({APP_SCHEMA}); refusing to touch them"
                    )));
                }
                Some(other) => {
                    return Err(cylinder_core::Error::Journal(format!(
                        "cylinder tables have an unknown version {other:?}"
                    )));
                }
            }
            for (name, kind) in missing_grant_columns(conn)? {
                conn.execute_batch(&format!("ALTER TABLE grants ADD COLUMN {name} {kind}"))?;
            }
            if crate::approval::store::is_older(conn)? {
                crate::approval::store::add_columns(conn)?;
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    Ok(Arc::new(Journal::new(
        Arc::new(store),
        roots(dir, workspaces),
    )))
}
