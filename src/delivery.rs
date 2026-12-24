//! Secret delivery: hands a grant's `secret:` keys to the command `cy run` starts.
//!
//! Each key goes either into a `0400` file `<owner>/<repo>/<file>/<key>` under a fresh `0700`
//! directory `<workspace>/secrets` (named to the child by [`ENV_DIR`]), or into an environment
//! variable the grant's profile names in `secret_env`. The directory lives while the command runs:
//! [`Dir`] removes it when dropped, `cy run` wipes a stale one first, `cy gc` removes every one
//! no live `cy run` holds ([`sweep`]), and the grant's workspace removal takes it with it when
//! the grant ends. On Linux it must be on `tmpfs` or `ramfs`; on macOS it is on disk.
//!
//! Values only travel from [`crate::secrets::Value`] into those files and the child's
//! environment; nothing here formats a value into a message.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use serde::Serialize;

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
        if !granted.iter().any(|g| same_key(g, key)) {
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

/// Whether two resources name the same secret key: the project without regard to case, the file and
/// the key exactly.
#[must_use]
pub fn same_key(a: &str, b: &str) -> bool {
    let parse = |resource: &str| {
        let capability = Capability::parse(&format!("secret:{resource}#read")).ok()?;
        SecretRef::from_capability(&capability).ok()?
    };
    parse(a).is_some_and(|a| Some(a) == parse(b))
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

/// A secrets directory that no live `cy run` holds: the run that delivered it was killed before
/// it could remove it (on macOS, where it is on disk, it stays there until `cy gc`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Leftover {
    /// The grant whose workspace holds it.
    pub grant: String,
    /// The directory.
    pub path: PathBuf,
}

/// A leftover secrets directory `cy gc` could not remove, with the reason.
#[derive(Debug, Clone, Serialize)]
pub struct NotRemoved {
    /// The grant whose workspace holds it.
    pub grant: String,
    /// The directory.
    pub path: PathBuf,
    /// Why it stays.
    pub error: String,
}

/// What [`sweep`] did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Swept {
    /// The leftover directories removed.
    pub removed: Vec<Leftover>,
    /// The ones that stay.
    pub failed: Vec<NotRemoved>,
}

/// What a grant's run lock says about the `cy run` that may hold its secrets directory.
enum Run {
    /// A `cy run` holds the lock: its directory is in use.
    Live,
    /// Nobody holds it; the lock, when it exists, is now held by this process.
    Gone(Option<std::fs::File>),
    /// The lock cannot be probed.
    Unknown(std::io::Error),
}

/// Probes the existing run lock read only, never creating it (as the grant backstop does): a
/// missing lock has no holder. `cy run` takes the lock before it creates the directory.
fn probe(lock: &Path) -> Run {
    match fsutil::try_lock_existing(lock) {
        Ok(Some(held)) => Run::Gone(Some(held)),
        Ok(None) => Run::Live,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Run::Gone(None),
        Err(e) => Run::Unknown(e),
    }
}

/// Every `<root>/<grant>/secrets` that is a directory itself (a link is never followed), sorted.
fn candidates(root: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let grant = entry.file_name().to_str()?.to_owned();
            let path = entry.path().join(DIR);
            std::fs::symlink_metadata(&path)
                .is_ok_and(|m| m.is_dir())
                .then_some((grant, path))
        })
        .collect();
    out.sort();
    out
}

/// The secrets directories under the workspace `root` that no live `cy run` holds: the run lock
/// of each one's grant (in `run_dir(grant)`) is free or missing. A lock that cannot be probed is
/// left out. Never removes anything.
#[must_use]
pub fn leftovers(root: &Path, run_dir: impl Fn(&str) -> PathBuf) -> Vec<Leftover> {
    candidates(root)
        .into_iter()
        .filter(|(grant, _)| matches!(probe(&run_dir(grant).join("lock")), Run::Gone(_)))
        .map(|(grant, path)| Leftover { grant, path })
        .collect()
}

/// Removes the [`leftovers`] under the workspace `root`, each while holding its grant's run lock,
/// so a `cy run` starting meanwhile gets `run.busy` instead of losing its files. A directory a
/// live `cy run` holds is never touched.
#[must_use]
pub fn sweep(root: &Path, run_dir: impl Fn(&str) -> PathBuf) -> Swept {
    let mut out = Swept::default();
    for (grant, path) in candidates(root) {
        let lock = run_dir(&grant).join("lock");
        let _held = match probe(&lock) {
            Run::Live => continue,
            Run::Gone(held) => held,
            Run::Unknown(e) => {
                out.failed.push(NotRemoved {
                    grant,
                    path,
                    error: format!("cannot probe the run lock {}: {e}", lock.display()),
                });
                continue;
            }
        };
        match std::fs::remove_dir_all(&path) {
            Ok(()) => out.removed.push(Leftover { grant, path }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => out.failed.push(NotRemoved {
                grant,
                path,
                error: e.to_string(),
            }),
        }
    }
    out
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

    /// Writes `value` to a new `0400` file `name`, which the manifest of a plugin was checked to have
    /// without a separator.
    ///
    /// # Errors
    ///
    /// `name` is no plain file name, or a filesystem error (the file already exists).
    pub fn write_plain(&self, name: &str, value: &[u8]) -> CyResult<PathBuf> {
        let path = self.path.join(name);
        if !cylinder_plugin_sdk::manifest::is_file_name(name) {
            return Err(CyError::internal("a plugin's file has no plain name"));
        }
        create(&path, value)?;
        Ok(path)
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
        create(&path, value)?;
        Ok(path)
    }
}

fn create(path: &Path, value: &[u8]) -> CyResult<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o400)
        .open(path)
        .map_err(io(path))?;
    file.write_all(value)
        .and_then(|()| file.sync_all())
        .map_err(io(path))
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
        clippy::unnecessary_cast,
        clippy::allow_attributes,
        reason = "which of them fires depends on the platform's type of f_type"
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

    /// A workspace root with secrets directories for grants `live` (its run lock held by
    /// `_live`), `dead` (lock free), `gone` (no lock) and `link` (a link, never followed),
    /// and a workspace without secrets.
    fn workspaces() -> (tempfile::TempDir, tempfile::TempDir, std::fs::File) {
        let root = tempfile::tempdir().unwrap();
        let runs = tempfile::tempdir().unwrap();
        for g in ["live", "dead", "gone"] {
            let key = root.path().join(g).join(DIR).join("acme/app/agent/key");
            std::fs::create_dir_all(key.parent().unwrap()).unwrap();
            std::fs::write(&key, b"value").unwrap();
        }
        std::fs::create_dir_all(root.path().join("plain")).unwrap();
        let elsewhere = root.path().join("dead").join("keep");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::create_dir_all(root.path().join("link")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.path().join("link").join(DIR)).unwrap();
        for g in ["live", "dead", "link"] {
            std::fs::create_dir_all(runs.path().join(g)).unwrap();
            std::fs::write(runs.path().join(g).join("lock"), b"").unwrap();
        }
        let live = fsutil::try_lock_existing(&runs.path().join("live/lock"))
            .unwrap()
            .unwrap();
        (root, runs, live)
    }

    #[test]
    fn leftovers_are_the_dirs_no_live_run_holds() {
        let (root, runs, _live) = workspaces();
        let run_dir = |g: &str| runs.path().join(g);
        let found = leftovers(root.path(), run_dir);
        let grants: Vec<&str> = found.iter().map(|l| l.grant.as_str()).collect();
        assert_eq!(grants, ["dead", "gone"]);
        assert_eq!(found[0].path, root.path().join("dead").join(DIR));
        assert!(
            root.path().join("dead").join(DIR).exists(),
            "listing removes nothing"
        );
    }

    /// The first answer of `ask`, for up to two seconds: a process another test starts at this
    /// moment has a copy of every lock until it execs.
    fn soon<T>(ask: impl Fn() -> Option<T>) -> Option<T> {
        (0..200).find_map(|_| {
            let answer = ask();
            if answer.is_none() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            answer
        })
    }

    #[test]
    fn sweep_removes_only_leftovers() {
        let (root, runs, live) = workspaces();
        let run_dir = |g: &str| runs.path().join(g);
        let swept = sweep(root.path(), run_dir);
        let removed: Vec<&str> = swept.removed.iter().map(|l| l.grant.as_str()).collect();
        assert_eq!(removed, ["dead", "gone"]);
        assert!(swept.failed.is_empty(), "{:?}", swept.failed);
        assert!(!root.path().join("dead").join(DIR).exists());
        assert!(!root.path().join("gone").join(DIR).exists());
        assert!(
            root.path()
                .join("live")
                .join(DIR)
                .join("acme/app/agent/key")
                .exists(),
            "a live run keeps its files"
        );
        assert!(
            root.path().join("dead/keep").exists(),
            "a link is never followed"
        );
        assert!(root.path().join("link").join(DIR).exists());
        assert!(
            soon(|| fsutil::try_lock_existing(&runs.path().join("dead/lock")).unwrap()).is_some(),
            "the lock is released"
        );
        drop(live);
        let again = soon(|| Some(sweep(root.path(), run_dir).removed).filter(|r| !r.is_empty()));
        assert_eq!(again.map(|r| r.len()), Some(1), "the run has exited");
        assert_eq!(leftovers(root.path(), run_dir), Vec::<Leftover>::new());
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
