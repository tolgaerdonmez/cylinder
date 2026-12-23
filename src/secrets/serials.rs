//! The highest secrets-manifest serial this box has accepted, per project: what lets a box refuse
//! an older manifest that the owner really signed (a rollback).
//!
//! Where the record lives:
//!
//! - with a Keychain root (macOS), in the root item (payload version 2), which only this `cy`
//!   can write;
//! - otherwise in `<state>/root/manifest-serials.json` (`0600` in the box's own state directory;
//!   on a Linux privileged box that is the `cylinder` user's).
//!
//! Both are read and the higher value counts, so a box that moves to the Keychain root keeps what
//! it saw. The first serial a box sees for a project is accepted (trust on first use); deleting
//! the record (or the Keychain item) resets the box to first use.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::root::{self, Root, State};
use super::{Error, Result};

/// The record file, relative to the state directory (boxes without a Keychain root).
pub const FILE: &str = "root/manifest-serials.json";
/// The lock every update takes, relative to the state directory.
const LOCK: &str = "root/manifest-serials.lock";

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    projects: BTreeMap<String, u64>,
}

fn failed(path: &Path, e: impl std::fmt::Display) -> Error {
    Error::Failed(format!("{}: {e}", path.display()))
}

/// The file record; empty when there is none. A record that does not parse is an error rather
/// than a silent reset to first use.
fn read_file(state_dir: &Path) -> Result<BTreeMap<String, u64>> {
    let path = state_dir.join(FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(failed(&path, e)),
    };
    let record: Record = serde_json::from_str(&text).map_err(|e| {
        failed(
            &path,
            format!("{e} (delete it to reset this box to first use)"),
        )
    })?;
    if record.version != 1 {
        return Err(failed(
            &path,
            format!("unsupported version {}", record.version),
        ));
    }
    Ok(record.projects)
}

fn write_file(state_dir: &Path, projects: &BTreeMap<String, u64>) -> Result<()> {
    let path = state_dir.join(FILE);
    let record = Record {
        version: 1,
        projects: projects.clone(),
    };
    let text = serde_json::to_string_pretty(&record).map_err(|e| failed(&path, e))?;
    crate::fsutil::write_atomic(&path, text.as_bytes(), 0o600).map_err(|e| failed(&path, e))
}

/// The Keychain root when the box has one; an error when it has one this `cy` cannot read.
fn keychain_root(state_dir: &Path) -> Result<Option<Root>> {
    match root::load(state_dir)? {
        State::File => Ok(None),
        State::Ready(root) => Ok(Some(root)),
        _ => root::require(state_dir).map(Some),
    }
}

/// The highest serial recorded for `project` under any spelling of its name.
fn seen_in(file: &BTreeMap<String, u64>, root: Option<&Root>, project: &str) -> u64 {
    let of = |serials: &BTreeMap<String, u64>| {
        serials
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(project))
            .map(|(_, serial)| *serial)
            .max()
            .unwrap_or(0)
    };
    of(file).max(root.map_or(0, |r| of(&r.serials)))
}

/// The highest serial this box has accepted for `project`; 0 when none.
///
/// # Errors
///
/// The record cannot be read, or the box has a Keychain root this `cy` cannot read.
pub fn highest(state_dir: &Path, project: &str) -> Result<u64> {
    let file = read_file(state_dir)?;
    let root = keychain_root(state_dir)?;
    Ok(seen_in(&file, root.as_ref(), project))
}

/// The refusal of a manifest older than what this box accepted.
#[must_use]
pub fn rollback(project: &str, serial: u64, seen: u64) -> Error {
    let has = if serial == 0 {
        "has no serial (it was signed before serials existed)".to_owned()
    } else {
        format!("has serial {serial}")
    };
    Error::Failed(format!(
        "{project}: rollback refused (secret.rollback): the signed secrets manifest on the \
         default branch {has}, older than serial {seen} this box has already accepted, so an \
         older manifest was put back. To really go back to old values, the owner sets them again \
         (`cy secret set`), which signs a newer serial"
    ))
}

/// Takes the lock every read-modify-write of the Keychain root holds, so a serial and a
/// binding pin saved concurrently cannot overwrite each other.
///
/// # Errors
///
/// The lock file cannot be created or taken.
pub fn lock_root(state_dir: &Path) -> Result<std::fs::File> {
    let lock_path = state_dir.join(LOCK);
    if let Some(dir) = lock_path.parent().filter(|d| !d.exists()) {
        crate::fsutil::private_dir(dir).map_err(|e| failed(dir, e))?;
    }
    crate::fsutil::lock(&lock_path).map_err(|e| failed(&lock_path, e))
}

/// Accepts a verified manifest's `serial` for `project` unless it is older than the highest
/// this box has accepted, and records it when it is higher. Returns the previous highest.
///
/// # Errors
///
/// A rollback ([`rollback`]), or the record cannot be read or written (nothing is accepted
/// then: a box that cannot remember a serial cannot protect it).
pub fn admit(state_dir: &Path, project: &str, serial: u64) -> Result<u64> {
    let _lock = lock_root(state_dir)?;
    let mut file = read_file(state_dir)?;
    let root = keychain_root(state_dir)?;
    let seen = seen_in(&file, root.as_ref(), project);
    if serial < seen {
        return Err(rollback(project, serial, seen));
    }
    match root {
        Some(mut root) => {
            if root.serials.get(project).copied().unwrap_or(0) < serial {
                root.serials.insert(project.to_owned(), serial);
                root.save()?;
            }
        }
        None => {
            if file.get(project).copied().unwrap_or(0) < serial {
                file.insert(project.to_owned(), serial);
                write_file(state_dir, &file)?;
            }
        }
    }
    Ok(seen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_has_one_serial_in_any_case() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        admit(state, "Acme/App", 7).unwrap();
        assert_eq!(highest(state, "acme/app").unwrap(), 7);
        admit(state, "acme/app", 6).unwrap_err();
        assert_eq!(admit(state, "acme/app", 8).unwrap(), 7);
        admit(state, "Acme/App", 7).unwrap_err();
    }

    #[test]
    fn first_use_then_only_forward() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        assert_eq!(highest(state, "acme/app").unwrap(), 0);
        // A manifest without a serial is fine while nothing was seen, and records nothing.
        assert_eq!(admit(state, "acme/app", 0).unwrap(), 0);
        assert!(!state.join(FILE).exists());
        assert_eq!(admit(state, "acme/app", 5).unwrap(), 0);
        assert_eq!(
            admit(state, "acme/app", 5).unwrap(),
            5,
            "the same serial again"
        );
        assert_eq!(admit(state, "acme/app", 7).unwrap(), 5);
        assert_eq!(highest(state, "acme/app").unwrap(), 7);
        for older in [6, 0] {
            let err = admit(state, "acme/app", older).unwrap_err().to_string();
            assert!(err.contains("rollback refused"), "{err}");
            assert!(err.contains("older than serial 7"), "{err}");
        }
        // Projects are separate.
        assert_eq!(admit(state, "acme/other", 1).unwrap(), 0);
        assert_eq!(highest(state, "acme/app").unwrap(), 7);
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(state.join(FILE)).unwrap().permissions(),
        );
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_damaged_record_is_not_a_reset() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        admit(state, "acme/app", 3).unwrap();
        std::fs::write(state.join(FILE), "not json").unwrap();
        assert!(admit(state, "acme/app", 1).is_err());
        assert!(admit(state, "acme/app", 4).is_err());
    }
}
