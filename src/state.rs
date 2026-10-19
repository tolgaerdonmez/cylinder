//! The cylinder state directory and the journal stored in it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cylinder_core::{Journal, Roots, Store};

/// The database file inside the state directory.
pub const DB_FILE: &str = "cylinder.db";

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

fn xdg(var: &str, fallback: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home().map(|h| h.join(fallback)))
        .map(|base| base.join("cylinder"))
}

/// The state directory: `CYLINDER_STATE_DIR`, else `$XDG_STATE_HOME/cylinder`, else
/// `~/.local/state/cylinder`.
#[must_use]
pub fn state_dir() -> Option<PathBuf> {
    std::env::var_os("CYLINDER_STATE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| xdg("XDG_STATE_HOME", ".local/state"))
}

/// The owner config directory: `CYLINDER_CONFIG_DIR`, else `$XDG_CONFIG_HOME/cylinder`, else
/// `~/.config/cylinder`.
#[must_use]
pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("CYLINDER_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| xdg("XDG_CONFIG_HOME", ".config"))
}

/// The fixed roots compensators may derive targets from.
#[must_use]
pub fn roots(dir: &Path) -> Roots {
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    Roots::new().with("workspaces", dir.join("workspaces"))
}

/// Whether the state directory already holds a database.
#[must_use]
pub fn exists(dir: &Path) -> bool {
    dir.join(DB_FILE).exists()
}

/// Opens (creating with mode 0700 if needed) the state directory's journal.
///
/// # Errors
///
/// The directory cannot be created or the database cannot be opened.
pub fn open(dir: &Path) -> Result<Arc<Journal>, String> {
    create_private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let store = Store::open(&dir.join(DB_FILE)).map_err(|e| e.to_string())?;
    Ok(Arc::new(Journal::new(Arc::new(store), roots(dir))))
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}
