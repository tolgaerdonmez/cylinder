//! Private directories, atomic writes, permission checks and file locks.

use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Creates `dir` (and parents) with mode `0700` where it creates them, and tightens an existing
/// `dir` to `0700`.
///
/// # Errors
///
/// The filesystem error.
pub fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// Random bytes, hex-encoded.
///
/// # Panics
///
/// When the operating system has no randomness source.
#[must_use]
pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("operating system randomness");
    hex(&buf)
}

/// Lowercase hex.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Decodes lowercase or uppercase hex.
#[must_use]
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Writes `data` to `path` with mode `mode` through a temporary file in the same directory that
/// is synced and renamed into place, so readers see either the old or the new content.
///
/// # Errors
///
/// The filesystem error; the temporary file is removed.
pub fn write_atomic(path: &Path, data: &[u8], mode: u32) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.{}.tmp", random_hex(6)));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)?;
        file.write_all(data)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)?;
        if let Ok(d) = File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Why a protected file was refused.
#[derive(Debug, thiserror::Error)]
pub enum ProtectedError {
    /// The file does not exist.
    #[error("{0} does not exist")]
    Missing(PathBuf),
    /// The file is not a regular file owned by this user with mode 0600 or stricter.
    #[error("{path} is not protected: {reason}")]
    Unprotected {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        reason: String,
    },
    /// Reading failed.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// The error.
        source: std::io::Error,
    },
}

/// Reads a file that must be a regular file owned by the current user and not accessible to the
/// group or others. Symlinks are refused.
///
/// # Errors
///
/// [`ProtectedError`].
pub fn read_protected(path: &Path) -> Result<Vec<u8>, ProtectedError> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ProtectedError::Missing(path.to_path_buf()));
        }
        Err(source) => {
            return Err(ProtectedError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let unprotected = |reason: String| ProtectedError::Unprotected {
        path: path.to_path_buf(),
        reason,
    };
    if !meta.file_type().is_file() {
        return Err(unprotected("not a regular file".to_owned()));
    }
    if meta.uid() != rustix::process::getuid().as_raw() {
        return Err(unprotected("owned by another user".to_owned()));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(unprotected(format!(
            "mode {:o} allows group or other access",
            meta.mode() & 0o777
        )));
    }
    std::fs::read(path).map_err(|source| ProtectedError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn open_lock(path: &Path) -> std::io::Result<File> {
    if let Some(dir) = path.parent() {
        private_dir(dir)?;
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
}

/// Takes an exclusive advisory lock on `path` (created if needed), waiting for other holders.
/// The lock is released when the returned file is dropped or the process dies.
///
/// # Errors
///
/// The filesystem error.
pub fn lock(path: &Path) -> std::io::Result<File> {
    let file = open_lock(path)?;
    file.lock()?;
    Ok(file)
}

/// Takes the exclusive lock on `path` if nobody holds it.
///
/// # Errors
///
/// The filesystem error; `Ok(None)` when another process holds the lock.
pub fn try_lock(path: &Path) -> std::io::Result<Option<File>> {
    let file = open_lock(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Takes the exclusive lock on the existing file `path`, opened read only (enough for `flock`):
/// how a job holds a run lock that `cylinder` created and the job cannot write.
///
/// # Errors
///
/// The file is missing or not a regular file; `Ok(None)` when another process holds the lock.
pub fn try_lock_existing(path: &Path) -> std::io::Result<Option<File>> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let file = File::open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Whether another open file holds the exclusive lock on `path`; a missing file is not locked.
/// The probe takes a shared lock, so that several at once do not take each other for the holder.
///
/// # Errors
///
/// The path is not a regular file, or the filesystem error.
pub fn is_locked(path: &Path) -> std::io::Result<bool> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if !meta.file_type().is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    match File::open(path)?.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_and_protected_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        write_atomic(&path, b"one", 0o600).unwrap();
        write_atomic(&path, b"two", 0o600).unwrap();
        assert_eq!(read_protected(&path).unwrap(), b"two");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            read_protected(&path),
            Err(ProtectedError::Unprotected { .. })
        ));
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "no temp file left"
        );
    }

    #[test]
    fn hex_round_trip() {
        assert_eq!(unhex(&hex(&[0, 1, 254, 255])), Some(vec![0, 1, 254, 255]));
        assert_eq!(unhex("abc"), None);
    }

    #[test]
    fn try_lock_sees_a_holder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("l");
        let held = lock(&path).unwrap();
        assert!(try_lock(&path).unwrap().is_none());
        drop(held);
        assert!(try_lock(&path).unwrap().is_some());
    }
}
