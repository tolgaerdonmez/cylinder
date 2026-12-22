//! The privileged interface (K-3, K-3a).
//!
//! On a Linux box set up by the NixOS module, root material and cylinder's state belong to the
//! dedicated `cylinder` user. Everything that crosses into that user goes through one entry point,
//! `cy-priv`, which sudo runs without arguments; the request is one JSON document on stdin
//! ([`request`]) and the server ([`server`]) answers with one JSON document on stdout.
//!
//! Under `cy-priv` cylinder reads its config only from `/etc/cylinder`, keeps its state only in
//! `/var/lib/cylinder`, and writes grant workspaces and run locks only under `/run/cylinder`
//! ([`Roots`]). It reads no environment variable but `SUDO_UID`, which sudo itself sets, and its
//! child programs get a cleared environment and a fixed `PATH` ([`harden`]).
//!
//! On such a box the ordinary `cy` is a client ([`client`]): it sends the commands that touch the
//! state to `cy-priv` through `[priv] command`.

pub mod approvals;
pub mod carry;
pub mod client;
pub mod request;
pub mod server;
pub mod signed;
pub mod worker;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;

/// The config directory under `cy-priv`.
pub const ETC: &str = "/etc/cylinder";
/// The state directory under `cy-priv`.
pub const STATE: &str = "/var/lib/cylinder";
/// Where `cy-priv` creates grant workspaces (tmpfs).
pub const WORKSPACES: &str = "/run/cylinder/workspaces";
/// Where `cy-priv` creates the `cy run` locks (tmpfs).
pub const RUN: &str = "/run/cylinder/run";
/// The user database used to name callers.
pub const PASSWD: &str = "/etc/passwd";
/// The stable path of the system's `cy` (survives package upgrades and garbage collection).
pub const STABLE_CY: &str = "/run/current-system/sw/bin/cy";
/// The stable path of the system's `cy-priv`, the only command the sudo rule allows.
pub const STABLE_CY_PRIV: &str = "/run/current-system/sw/bin/cy-priv";
/// The `PATH` child programs get under `cy-priv` unless `[priv] path` says otherwise.
pub const DEFAULT_PATH: &str = "/run/current-system/sw/bin";
/// The environment variable that prefixes every fixed path, in debug builds only (tests).
pub const TEST_ROOT_VAR: &str = "CYLINDER_PRIV_TEST_ROOT";

/// The fixed places `cy-priv` uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    /// The config directory (`/etc/cylinder`).
    pub config: PathBuf,
    /// The state directory (`/var/lib/cylinder`).
    pub state: PathBuf,
    /// The workspace root (`/run/cylinder/workspaces`).
    pub workspaces: PathBuf,
    /// The run-lock root (`/run/cylinder/run`).
    pub run: PathBuf,
    /// The user database (`/etc/passwd`).
    pub passwd: PathBuf,
}

/// The test root, in debug builds only: release builds never read it.
#[cfg(debug_assertions)]
fn test_root() -> Option<PathBuf> {
    std::env::var_os(TEST_ROOT_VAR)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

#[cfg(not(debug_assertions))]
fn test_root() -> Option<PathBuf> {
    None
}

/// Whether this build runs with the test root (debug builds with `CYLINDER_PRIV_TEST_ROOT`).
#[must_use]
pub fn testing() -> bool {
    test_root().is_some()
}

impl Roots {
    /// The fixed roots; in debug builds, prefixed by `CYLINDER_PRIV_TEST_ROOT` when it is set.
    #[must_use]
    pub fn fixed() -> Self {
        let at = |p: &str| match test_root() {
            Some(root) => root.join(p.trim_start_matches('/')),
            None => PathBuf::from(p),
        };
        let passwd = match test_root() {
            Some(root) if root.join("etc/passwd").exists() => root.join("etc/passwd"),
            _ => PathBuf::from(PASSWD),
        };
        Self {
            config: at(ETC),
            state: at(STATE),
            workspaces: at(WORKSPACES),
            run: at(RUN),
            passwd,
        }
    }

    /// The owner config file.
    #[must_use]
    pub fn config_file(&self) -> PathBuf {
        self.config.join(crate::config::CONFIG_FILE)
    }
}

static ACTIVE: OnceLock<Roots> = OnceLock::new();
static CHILD_PATH: OnceLock<String> = OnceLock::new();

/// Enters privileged mode for the rest of this process (`cy-priv` only).
pub fn enter(roots: Roots) -> &'static Roots {
    ACTIVE.get_or_init(|| roots)
}

/// The roots when this process is `cy-priv`.
#[must_use]
pub fn active() -> Option<&'static Roots> {
    ACTIVE.get()
}

/// Sets the `PATH` child programs get (from `[priv] path`); the first call wins.
pub fn set_child_path(path: &str) {
    let _ = CHILD_PATH.set(path.to_owned());
}

/// The `PATH` for child programs: the fixed one under `cy-priv`, else the inherited one.
#[must_use]
pub fn child_path() -> Option<std::ffi::OsString> {
    if active().is_some() {
        return Some(
            CHILD_PATH
                .get()
                .map_or_else(|| DEFAULT_PATH.into(), Into::into),
        );
    }
    std::env::var_os("PATH")
}

/// Hardens a child command under `cy-priv`: a cleared environment with only the fixed `PATH`
/// and a `HOME` inside the state directory, and the state directory as working directory.
/// Outside `cy-priv` it leaves the command as it is.
pub fn harden(cmd: &mut std::process::Command) -> &mut std::process::Command {
    if let Some(roots) = active() {
        cmd.env_clear()
            .env("PATH", child_path().unwrap_or_default())
            .env("HOME", roots.state.join("home"))
            .current_dir(&roots.state);
    }
    cmd
}

/// The default client command: sudo to `cylinder`, the stable `cy-priv`, no arguments.
#[must_use]
pub fn default_command() -> Vec<String> {
    ["sudo", "-n", "-u", "cylinder", STABLE_CY_PRIV]
        .iter()
        .map(|s| (*s).to_owned())
        .collect()
}

/// `[priv]` in `/etc/cylinder/cylinder.toml`.
///
/// ```toml
/// [priv]
/// orchestrators = ["ada"]          # may grant, run, end, approve with a quote and panic
/// path = "/run/current-system/sw/bin" # PATH of sops and git under cy-priv
/// worker = "cylinder-worker"       # jobs run as this user; never an orchestrator
/// worker_path = "/run/wrappers/bin:/run/current-system/sw/bin" # PATH of jobs, after bin/
/// syncer = "cylinder-sync"         # carries approvals to the hub and back; may do nothing else
/// # command = ["sudo", "-n", "-u", "cylinder", "/run/current-system/sw/bin/cy-priv"]
/// # worker_command = ["sudo", "-n", "-u", "cylinder-worker", "--preserve-env=…", "--"]
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivConfig {
    /// How the client reaches `cy-priv` (default [`default_command`]).
    pub command: Option<Vec<String>>,
    /// Users (names, or `uid:<n>`) who may use the orchestrator operations.
    #[serde(default)]
    pub orchestrators: Vec<String>,
    /// The `PATH` of child programs under `cy-priv` (default [`DEFAULT_PATH`]).
    pub path: Option<String>,
    /// The user agent jobs run as: `cy run` by an orchestrator starts the job as this user,
    /// and this user is never an orchestrator.
    pub worker: Option<String>,
    /// The `PATH` of a job started as the worker, after the workspace `bin/` (default: the
    /// caller's).
    pub worker_path: Option<String>,
    /// The user of the sync timer: it may hand the hub what this box signed and bring the answer
    /// back, and nothing else.
    pub syncer: Option<String>,
    /// How `cy run` starts a job as the worker; the command follows it (default
    /// [`worker::default_command`]).
    pub worker_command: Option<Vec<String>>,
}

impl PrivConfig {
    /// The client command.
    #[must_use]
    pub fn command(&self) -> Vec<String> {
        self.command
            .clone()
            .filter(|c| !c.is_empty())
            .unwrap_or_else(default_command)
    }

    /// The worker user, when one is configured.
    #[must_use]
    pub fn worker(&self) -> Option<&str> {
        self.worker.as_deref().filter(|w| !w.is_empty())
    }

    /// Whether the user named `name` is the worker.
    #[must_use]
    pub fn is_worker(&self, name: Option<&str>) -> bool {
        matches!((self.worker(), name), (Some(w), Some(n)) if w == n)
    }

    /// Whether the user named `name` is the syncer.
    #[must_use]
    pub fn is_syncer(&self, name: Option<&str>) -> bool {
        matches!((self.syncer.as_deref(), name), (Some(s), Some(n)) if !s.is_empty() && s == n)
    }

    /// Whether `uid` (named `name` in the user database, if known) is an orchestrator. The
    /// worker and the syncer never are, even when listed.
    #[must_use]
    pub fn is_orchestrator(&self, uid: u32, name: Option<&str>) -> bool {
        if self.is_worker(name) || self.is_syncer(name) {
            return false;
        }
        self.orchestrators
            .iter()
            .any(|entry| match entry.strip_prefix("uid:") {
                Some(n) => n.parse::<u32>().is_ok_and(|n| n == uid),
                None => name.is_some_and(|name| name == entry),
            })
    }
}

/// The calling user: `SUDO_UID` (set by sudo itself, which a caller cannot override without
/// `SETENV`), else the real user id. A user running `cy-priv` directly runs as themselves and
/// cannot open the `cylinder`-owned state.
#[must_use]
pub fn caller_uid() -> u32 {
    std::env::var("SUDO_UID")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| rustix::process::getuid().as_raw())
}

/// The grant this process runs under on a box with the privileged interface: the workspace
/// environment names it, and the caller is not an orchestrator, whose user already settles the
/// role there. `None` for everyone else.
#[must_use]
pub fn job_grant(cfg: &PrivConfig, roots: &Roots) -> Option<String> {
    let uid = rustix::process::getuid().as_raw();
    if cfg.is_orchestrator(uid, user_name(&roots.passwd, uid).as_deref()) {
        return None;
    }
    std::env::var("CYLINDER_GRANT")
        .ok()
        .filter(|g| !g.is_empty())
}

/// The `(name, uid)` entries of the user database at `passwd`.
fn passwd_entries(passwd: &Path) -> Vec<(String, u32)> {
    let Ok(text) = std::fs::read_to_string(passwd) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            let _password = fields.next()?;
            let id: u32 = fields.next()?.parse().ok()?;
            Some((name.to_owned(), id))
        })
        .collect()
}

/// The name of `uid` in the user database at `passwd`.
#[must_use]
pub fn user_name(passwd: &Path, uid: u32) -> Option<String> {
    passwd_entries(passwd)
        .into_iter()
        .find_map(|(name, id)| (id == uid).then_some(name))
}

/// The id of the user `name` in the user database at `passwd`.
#[must_use]
pub fn user_id(passwd: &Path, name: &str) -> Option<u32> {
    passwd_entries(passwd)
        .into_iter()
        .find_map(|(n, id)| (n == name).then_some(id))
}

/// Whether jobs run as a user of their own, for `cy doctor`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Jobs {
    /// `worker-user` or `shared-user`.
    pub kind: &'static str,
    /// The configured worker.
    pub worker: Option<String>,
    /// Why jobs and the orchestrator share a user.
    pub warning: Option<String>,
}

/// How jobs are separated from the orchestrators under `cfg`, with the user database at
/// `passwd`: `worker-user` when the worker exists and is not listed as an orchestrator.
#[must_use]
pub fn jobs(cfg: &PrivConfig, passwd: &Path) -> Jobs {
    let shared = |worker: Option<&str>, warning: String| Jobs {
        kind: "shared-user",
        worker: worker.map(str::to_owned),
        warning: Some(warning),
    };
    let Some(worker) = cfg.worker() else {
        return shared(
            None,
            "jobs and the orchestrator share a user: a job can call orchestrator operations \
             (set [priv] worker; the NixOS module's services.cylinder.worker)"
                .to_owned(),
        );
    };
    let Some(uid) = user_id(passwd, worker) else {
        return shared(
            Some(worker),
            format!("the worker user `{worker}` does not exist: no job can be started as it"),
        );
    };
    let listed = cfg
        .orchestrators
        .iter()
        .any(|entry| match entry.strip_prefix("uid:") {
            Some(n) => n.parse::<u32>().is_ok_and(|n| n == uid),
            None => entry == worker,
        });
    if listed {
        return shared(
            Some(worker),
            format!(
                "the worker `{worker}` is listed in [priv] orchestrators: cy-priv refuses it \
                 orchestrator operations, but take it off the list"
            ),
        );
    }
    Jobs {
        kind: "worker-user",
        worker: Some(worker.to_owned()),
        warning: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orchestrators_by_name_or_uid() {
        let cfg = PrivConfig {
            orchestrators: vec!["ada".to_owned(), "uid:1234".to_owned()],
            ..PrivConfig::default()
        };
        assert!(cfg.is_orchestrator(1000, Some("ada")));
        assert!(cfg.is_orchestrator(1234, None));
        assert!(!cfg.is_orchestrator(1001, Some("agent")));
        assert!(!cfg.is_orchestrator(1001, None));
    }

    #[test]
    fn passwd_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let passwd = dir.path().join("passwd");
        std::fs::write(
            &passwd,
            "root:x:0:0::/root:/bin/sh\nagent:x:1001:100::/home/agent:/bin/sh\n",
        )
        .unwrap();
        assert_eq!(user_name(&passwd, 1001).as_deref(), Some("agent"));
        assert_eq!(user_name(&passwd, 7), None);
    }

    #[test]
    fn the_worker_is_never_an_orchestrator() {
        let cfg = PrivConfig {
            orchestrators: vec!["ada".to_owned(), "w".to_owned(), "uid:1002".to_owned()],
            worker: Some("w".to_owned()),
            ..PrivConfig::default()
        };
        assert!(cfg.is_orchestrator(1000, Some("ada")));
        assert!(!cfg.is_orchestrator(1001, Some("w")), "listed by name");
        assert!(!cfg.is_orchestrator(1002, Some("w")), "listed by uid");
        assert!(cfg.is_orchestrator(1002, None));
        assert!(cfg.is_worker(Some("w")));
        assert!(!cfg.is_worker(Some("ada")));
        assert!(!PrivConfig::default().is_worker(Some("w")));
        let cfg = PrivConfig {
            orchestrators: vec!["s".to_owned()],
            syncer: Some("s".to_owned()),
            ..PrivConfig::default()
        };
        assert!(cfg.is_syncer(Some("s")) && !cfg.is_orchestrator(1003, Some("s")));
        assert!(!PrivConfig::default().is_syncer(None));
    }

    #[test]
    fn jobs_report() {
        let dir = tempfile::tempdir().unwrap();
        let passwd = dir.path().join("passwd");
        std::fs::write(
            &passwd,
            "orch:x:1000:100::/home/orch:/bin/sh\nw:x:1001:1001::/var/lib/w:/bin/sh\n",
        )
        .unwrap();
        let cfg = |worker: Option<&str>, orchestrators: &[&str]| PrivConfig {
            orchestrators: orchestrators.iter().map(|s| (*s).to_owned()).collect(),
            worker: worker.map(str::to_owned),
            ..PrivConfig::default()
        };
        let ok = jobs(&cfg(Some("w"), &["orch"]), &passwd);
        assert_eq!((ok.kind, ok.worker.as_deref()), ("worker-user", Some("w")));
        assert_eq!(ok.warning, None);
        let none = jobs(&cfg(None, &["orch"]), &passwd);
        assert_eq!(none.kind, "shared-user");
        assert!(none.warning.unwrap().contains("share a user"));
        let missing = jobs(&cfg(Some("ghost"), &["orch"]), &passwd);
        assert_eq!(missing.kind, "shared-user");
        assert!(missing.warning.unwrap().contains("does not exist"));
        for listed in [&["orch", "w"][..], &["uid:1001"][..]] {
            let j = jobs(&cfg(Some("w"), listed), &passwd);
            assert_eq!(j.kind, "shared-user", "{listed:?}");
            assert!(j.warning.unwrap().contains("orchestrators"), "{listed:?}");
        }
        assert_eq!(user_id(&passwd, "w"), Some(1001));
        assert_eq!(user_id(&passwd, "nobody"), None);
    }

    #[test]
    fn default_command_is_the_stable_path() {
        let cmd = PrivConfig::default().command();
        assert_eq!(cmd.last().map(String::as_str), Some(STABLE_CY_PRIV));
        assert_eq!(cmd[..4], ["sudo", "-n", "-u", "cylinder"]);
    }
}
