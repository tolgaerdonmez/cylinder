//! Secret delivery: hands a grant's `secret:` keys to the command `cy run` starts.
//!
//! Each key goes either into a `0400` file `<owner>/<repo>/<file>/<key>` under a fresh `0700`
//! directory `<workspace>/secrets` (named to the child by [`ENV_DIR`]), or into an environment
//! variable the grant's profile names in `secret_env`. The directory lives while the command runs:
//! [`Dir`] removes it when dropped, `cy run` wipes a stale one first, and the grant's workspace
//! removal takes it with it when the grant ends. On Linux it must be on `tmpfs` or `ramfs`.
//!
//! Values only travel from [`crate::secrets::Value`] into those files and the child's
//! environment; nothing here formats a value into a message.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use crate::fsutil;
use crate::kernel::Capability;
use crate::output::{CyError, CyResult};
use crate::secrets::SecretRef;

/// The secrets directory's name inside a grant workspace.
pub const DIR: &str = "secrets";
/// The variable naming the secrets directory in the child's environment.
pub const ENV_DIR: &str = "CYLINDER_SECRETS_DIR";
/// Variable names a secret may not take: cylinder sets them or the job relies on them.
pub const RESERVED: &[&str] = &[
    "PATH",
    "HOME",
    "SHELL",
    "TMPDIR",
    "USER",
    "LOGNAME",
    "IFS",
    "ENV",
    "BASH_ENV",
    "GITHUB_TOKEN",
];
/// Prefixes a secret variable may not start with (cylinder's own, git's and gh's configuration,
/// and the dynamic loaders').
pub const RESERVED_PREFIXES: &[&str] = &["CYLINDER_", "GIT_", "GH_", "LD_", "DYLD_"];

fn shown(s: &str) -> String {
    s.chars()
        .take(80)
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// Checks a `secret_env` variable name: `[A-Z_][A-Z0-9_]*`, at most 128 characters, not reserved.
///
/// # Errors
///
/// What is wrong with the name.
pub fn check_env_name(name: &str) -> Result<(), String> {
    let shaped = (1..=128).contains(&name.len())
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_uppercase() || b == b'_')
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    if !shaped {
        return Err(format!(
            "`{}` is not a variable name: expected [A-Z_][A-Z0-9_]*, at most 128 characters",
            shown(name)
        ));
    }
    if RESERVED.contains(&name) || RESERVED_PREFIXES.iter().any(|p| name.starts_with(p)) {
        return Err(format!(
            "`{name}` is reserved: cylinder sets it or the job relies on it"
        ));
    }
    Ok(())
}

/// Checks a profile's `secret_env` against the request's canonical capabilities: every name is a
/// valid, unreserved variable and every key is a granted `secret:` capability's resource.
///
/// # Errors
///
/// The first bad entry, described.
pub fn check_env(env: &BTreeMap<String, String>, capabilities: &[String]) -> Result<(), String> {
    let granted: Vec<String> = capabilities
        .iter()
        .filter_map(|c| Capability::parse(c).ok())
        .filter(|c| c.provider() == "secret" && c.access() == "read")
        .map(|c| c.resource().to_owned())
        .collect();
    for (name, key) in env {
        check_env_name(name).map_err(|e| format!("secret_env: {e}"))?;
        if !granted.iter().any(|g| g == key) {
            return Err(format!(
                "secret_env: `{name}` names `{}`, which the request does not grant (expected \
                 the resource of one of its `secret:<owner>/<repo>/<file>/<key>#read` capabilities)",
                shown(key)
            ));
        }
    }
    Ok(())
}

/// The secret keys among `capabilities`, each with its capability.
///
/// # Errors
///
/// A malformed `secret:` capability.
pub fn refs(capabilities: &[Capability]) -> CyResult<Vec<(Capability, SecretRef)>> {
    let mut out = Vec::new();
    for c in capabilities {
        if let Some(r) =
            SecretRef::from_capability(c).map_err(|e| CyError::new("run.secrets", e))?
        {
            out.push((c.clone(), r));
        }
    }
    Ok(out)
}

/// The resource of a secret key, `<owner>/<repo>/<file>/<key>`: what `secret_env` names.
#[must_use]
pub fn resource(r: &SecretRef) -> String {
    format!("{}/{}", r.project.as_str(), r.name())
}

fn io(path: &Path) -> impl Fn(std::io::Error) -> CyError + '_ {
    move |e| CyError::new("run.secrets_io", format!("{}: {e}", path.display()))
}

/// Removes `<workspace>/secrets` and everything in it, if it exists.
///
/// # Errors
///
/// It exists and cannot be removed.
pub fn wipe(workspace: &Path) -> CyResult<()> {
    let path = workspace.join(DIR);
    match std::fs::remove_dir_all(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io(&path)(e)),
    }
}

/// A grant's secrets directory for one run; removed, with every file in it, when dropped.
#[derive(Debug)]
pub struct Dir {
    path: PathBuf,
}

impl Dir {
    /// Creates a fresh `0700` `<workspace>/secrets`, removing a stale one first. On Linux the
    /// directory must be on `tmpfs` or `ramfs`.
    ///
    /// # Errors
    ///
    /// A filesystem error, or (Linux) a directory on another filesystem.
    pub fn create(workspace: &Path) -> CyResult<Self> {
        wipe(workspace)?;
        let path = workspace.join(DIR);
        fsutil::private_dir(&path).map_err(io(&path))?;
        let dir = Self { path };
        memory_backed(&dir.path)?;
        Ok(dir)
    }

    /// The directory.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes `value` to a new `0400` file `<owner>/<repo>/<file>/<key>` and returns its path.
    ///
    /// # Errors
    ///
    /// A filesystem error (the file already exists, a parent cannot be created).
    pub fn write(&self, r: &SecretRef, value: &[u8]) -> CyResult<PathBuf> {
        // Every segment was validated (`ProjectId`, `check_file`, `check_key`): no `.`, `..` or
        // empty segment, no separator other than `/`.
        let path = self.path.join(resource(r));
        let mut dir = self.path.clone();
        if let Some(parent) = path.parent() {
            for part in parent.strip_prefix(&self.path).unwrap_or(parent) {
                dir.push(part);
                fsutil::private_dir(&dir).map_err(io(&dir))?;
            }
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o400)
            .open(&path)
            .map_err(io(&path))?;
        file.write_all(value)
            .and_then(|()| file.sync_all())
            .map_err(io(&path))?;
        Ok(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            crate::output::errln(&format!(
                "cy: could not remove the secrets directory {}: {e}",
                self.path.display()
            ));
        }
    }
}

/// Whether a Linux `statfs` filesystem type is `tmpfs` or `ramfs`.
#[must_use]
pub fn is_memory_fs(kind: u32) -> bool {
    const TMPFS: u32 = 0x0102_1994;
    const RAMFS: u32 = 0x8584_58f6;
    kind == TMPFS || kind == RAMFS
}

/// On Linux, refuses a directory that is not memory-backed (`tmpfs` or `ramfs`). macOS has no
/// `tmpfs` for unprivileged users: there the directory stays in the workspace root (`$TMPDIR`),
/// with the platform's advisory separation. The filesystem is read on every platform, so this
/// code is compiled and run everywhere.
fn memory_backed(dir: &Path) -> CyResult<()> {
    let fs = rustix::fs::statfs(dir).map_err(|e| io(dir)(e.into()))?;
    // `f_type` is a signed or unsigned word depending on the platform; the Linux magic numbers
    // fit in 32 bits, so its low 32 bits identify the filesystem.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::unnecessary_cast
    )]
    let kind = fs.f_type as u32;
    if !cfg!(target_os = "linux") || is_memory_fs(kind) {
        return Ok(());
    }
    Err(CyError::new(
        "run.secrets_disk",
        format!(
            "refusing to write secret files to {}: it is not on tmpfs (filesystem type \
             {kind:#x})",
            dir.display()
        ),
    )
    .hint(
        "put workspaces on tmpfs: set XDG_RUNTIME_DIR, CYLINDER_WORKSPACE_DIR or [workspace] root",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_names() {
        for ok in ["OPENAI_API_KEY", "_X", "A1", "SOPS_AGE_KEY"] {
            assert!(check_env_name(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "lower",
            "1ABC",
            "A-B",
            "A B",
            "A=B",
            &"A".repeat(129),
            "PATH",
            "HOME",
            "BASH_ENV",
            "GITHUB_TOKEN",
            "GH_TOKEN",
            "GIT_CONFIG_COUNT",
            "CYLINDER_GRANT",
            "LD_PRELOAD",
            "DYLD_INSERT_LIBRARIES",
        ] {
            assert!(check_env_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn env_must_name_a_granted_key() {
        let caps = vec![
            "secret:acme/app/agent/openai#read".to_owned(),
            "github:acme/app#contents=write".to_owned(),
        ];
        let ok = BTreeMap::from([(
            "OPENAI_API_KEY".to_owned(),
            "acme/app/agent/openai".to_owned(),
        )]);
        assert!(check_env(&ok, &caps).is_ok());
        let other = BTreeMap::from([("KEY".to_owned(), "acme/app/agent/other".to_owned())]);
        assert!(
            check_env(&other, &caps)
                .unwrap_err()
                .contains("does not grant")
        );
        let repo = BTreeMap::from([("KEY".to_owned(), "acme/app".to_owned())]);
        assert!(check_env(&repo, &caps).is_err());
        let reserved = BTreeMap::from([("PATH".to_owned(), "acme/app/agent/openai".to_owned())]);
        assert!(
            check_env(&reserved, &caps)
                .unwrap_err()
                .contains("reserved")
        );
    }

    #[test]
    fn memory_filesystems() {
        assert!(is_memory_fs(0x0102_1994), "tmpfs");
        assert!(is_memory_fs(0x8584_58f6), "ramfs");
        assert!(!is_memory_fs(0xef53), "ext4");
        assert!(!is_memory_fs(0x9123_683e), "btrfs");
    }

    #[test]
    fn files_are_private_and_removed_with_the_dir() {
        use std::os::unix::fs::PermissionsExt as _;
        // Linux refuses secret files off tmpfs; `/dev/shm` is tmpfs there (also in the nix
        // build sandbox, whose build directory is not).
        let shm = Path::new("/dev/shm");
        let ws = if cfg!(target_os = "linux") && shm.is_dir() {
            tempfile::tempdir_in(shm).unwrap()
        } else {
            tempfile::tempdir().unwrap()
        };
        let cap = Capability::parse("secret:acme/app/agent/sub/key#read").unwrap();
        let r = SecretRef::from_capability(&cap).unwrap().unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let path;
        {
            std::fs::create_dir_all(ws.path().join(DIR).join("stale")).unwrap();
            let dir = Dir::create(ws.path()).unwrap();
            assert!(
                !dir.path().join("stale").exists(),
                "a stale directory is wiped"
            );
            path = dir.write(&r, b"value").unwrap();
            assert_eq!(path, ws.path().join("secrets/acme/app/agent/sub/key"));
            assert_eq!(std::fs::read(&path).unwrap(), b"value");
            assert_eq!(mode(&path), 0o400);
            for d in ["secrets", "secrets/acme", "secrets/acme/app/agent/sub"] {
                assert_eq!(mode(&ws.path().join(d)), 0o700, "{d}");
            }
            assert!(dir.write(&r, b"again").is_err(), "files are never replaced");
        }
        assert!(!ws.path().join(DIR).exists());
    }
}
