//! How `cy run` starts a job on a privileged box with a worker user (`[priv] worker`).
//!
//! An orchestrator's `cy run` starts the job as the worker through `[priv] worker_command`
//! (default `sudo -n -u <worker> --preserve-env=<names> --`, allowed by the module's rule that
//! lets orchestrators run commands as the worker). The job gets a rebuilt environment: the
//! workspace environment, its `PATH`, and the caller's terminal and locale variables; nothing
//! else of the orchestrator's environment. The worker's own `cy run` starts the job directly;
//! anyone else is refused before the grant is touched.

use std::ffi::OsString;

use super::{PrivConfig, Roots, user_name};
use crate::output::{CyError, CyResult};

/// How a job is started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// As the caller (no worker configured, or the caller is the worker).
    Direct,
    /// As the worker user.
    Worker {
        /// The worker.
        user: String,
        /// `[priv] worker_command`, when set.
        command: Option<Vec<String>>,
        /// `[priv] worker_path`, when set.
        path: Option<String>,
    },
}

/// The launch for the calling user on a box with `cfg` and the user database in `roots`.
///
/// # Errors
///
/// `run.worker` when a worker is configured and the caller is neither it nor an orchestrator.
pub fn launch(cfg: &PrivConfig, roots: &Roots) -> CyResult<Launch> {
    let uid = rustix::process::getuid().as_raw();
    launch_for(cfg, uid, user_name(&roots.passwd, uid).as_deref())
}

/// The launch for `uid` (named `name`).
///
/// # Errors
///
/// `run.worker` when a worker is configured and the caller is neither it nor an orchestrator.
pub fn launch_for(cfg: &PrivConfig, uid: u32, name: Option<&str>) -> CyResult<Launch> {
    let Some(worker) = cfg.worker() else {
        return Ok(Launch::Direct);
    };
    if cfg.is_worker(name) {
        return Ok(Launch::Direct);
    }
    if !cfg.is_orchestrator(uid, name) {
        let who = name.map_or_else(|| format!("uid {uid}"), str::to_owned);
        return Err(CyError::new(
            "run.worker",
            format!(
                "on this box jobs run as `{worker}` and only an orchestrator starts them; {who} is \
                 neither"
            ),
        )
        .hint("orchestrators are listed in [priv] orchestrators in /etc/cylinder/cylinder.toml"));
    }
    Ok(Launch::Worker {
        user: worker.to_owned(),
        command: cfg.worker_command.clone().filter(|c| !c.is_empty()),
        path: cfg.worker_path.clone().filter(|p| !p.is_empty()),
    })
}

/// Whether a variable of the caller's environment reaches a job started as the worker: the
/// terminal and the locale (and, in debug builds, the test hooks).
#[must_use]
pub fn kept(name: &str) -> bool {
    matches!(name, "TERM" | "COLORTERM" | "LANG" | "LANGUAGE" | "TZ")
        || name.starts_with("LC_")
        || (super::testing() && matches!(name, super::TEST_ROOT_VAR | "SSL_CERT_FILE"))
}

/// The default worker command: sudo to `worker`, keeping exactly `names`.
#[must_use]
pub fn default_command(worker: &str, names: &[String]) -> Vec<String> {
    vec![
        "sudo".to_owned(),
        "-n".to_owned(),
        "-u".to_owned(),
        worker.to_owned(),
        format!("--preserve-env={}", names.join(",")),
        "--".to_owned(),
    ]
}

/// The environment of a job started as the worker: the kept variables of `caller`, then `env`
/// (the workspace environment and `PATH`), sorted by name.
#[must_use]
pub fn job_env(
    caller: impl IntoIterator<Item = (OsString, OsString)>,
    env: &[(String, String)],
) -> Vec<(OsString, OsString)> {
    let mut out: std::collections::BTreeMap<OsString, OsString> = caller
        .into_iter()
        .filter(|(k, _)| k.to_str().is_some_and(kept))
        .collect();
    out.extend(env.iter().map(|(k, v)| (k.into(), v.into())));
    out.into_iter().collect()
}

impl Launch {
    /// The base `PATH` of the job, after the workspace `bin/`: `[priv] worker_path` for a job
    /// started as the worker, else the caller's.
    #[must_use]
    pub fn base_path(&self) -> Option<OsString> {
        match self {
            Self::Worker {
                path: Some(path), ..
            } => Some(path.into()),
            _ => std::env::var_os("PATH"),
        }
    }

    /// The command that starts `program` with `args` and the workspace environment `env`.
    #[must_use]
    pub fn command(
        &self,
        program: &str,
        args: &[String],
        env: &[(String, String)],
    ) -> tokio::process::Command {
        match self {
            Self::Direct => {
                let mut cmd = tokio::process::Command::new(program);
                cmd.args(args)
                    .env_remove("GH_TOKEN")
                    .env_remove("GITHUB_TOKEN")
                    .envs(env.iter().map(|(k, v)| (k, v)));
                cmd
            }
            Self::Worker { user, command, .. } => {
                let env = job_env(std::env::vars_os(), env);
                let prefix = command.clone().unwrap_or_else(|| {
                    let names: Vec<String> = env
                        .iter()
                        .map(|(k, _)| k.to_string_lossy().into_owned())
                        .collect();
                    default_command(user, &names)
                });
                let (first, rest) = prefix
                    .split_first()
                    .map_or(("sudo", &[][..]), |(f, r)| (f.as_str(), r));
                let mut cmd = tokio::process::Command::new(first);
                cmd.args(rest).arg(program).args(args).env_clear().envs(env);
                cmd
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(worker: Option<&str>) -> PrivConfig {
        PrivConfig {
            orchestrators: vec!["orch".to_owned()],
            worker: worker.map(str::to_owned),
            worker_path: Some("/run/wrappers/bin:/run/current-system/sw/bin".to_owned()),
            ..PrivConfig::default()
        }
    }

    #[test]
    fn who_starts_what() {
        assert_eq!(
            launch_for(&cfg(None), 1000, Some("orch")).unwrap(),
            Launch::Direct
        );
        assert_eq!(
            launch_for(&cfg(Some("w")), 1001, Some("w")).unwrap(),
            Launch::Direct
        );
        assert_eq!(
            launch_for(&cfg(Some("w")), 1000, Some("orch")).unwrap(),
            Launch::Worker {
                user: "w".to_owned(),
                command: None,
                path: Some("/run/wrappers/bin:/run/current-system/sw/bin".to_owned()),
            }
        );
        let e = launch_for(&cfg(Some("w")), 1002, Some("eve")).unwrap_err();
        assert_eq!(e.code, "run.worker");
        assert!(e.message.contains("eve"), "{}", e.message);
    }

    #[test]
    fn default_command_preserves_the_job_env() {
        let names = vec!["CYLINDER_GRANT".to_owned(), "PATH".to_owned()];
        assert_eq!(
            default_command("w", &names),
            [
                "sudo",
                "-n",
                "-u",
                "w",
                "--preserve-env=CYLINDER_GRANT,PATH",
                "--"
            ]
        );
    }

    #[test]
    fn job_env_keeps_only_terminal_and_locale() {
        let caller = [
            ("TERM", "xterm"),
            ("LC_ALL", "C.UTF-8"),
            ("GH_TOKEN", "ghp_orchestrator"),
            ("HOME", "/home/orch"),
            ("PATH", "/home/orch/bin"),
            ("SSH_AUTH_SOCK", "/tmp/agent"),
        ]
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let env = job_env(
            caller,
            &[
                ("CYLINDER_GRANT".to_owned(), "g_0123456789abcdef".to_owned()),
                ("PATH".to_owned(), "/ws/bin:/run/wrappers/bin".to_owned()),
            ],
        );
        let names: Vec<_> = env.iter().map(|(k, _)| k.to_str().unwrap()).collect();
        assert_eq!(names, ["CYLINDER_GRANT", "LC_ALL", "PATH", "TERM"]);
        assert!(env.contains(&("PATH".into(), "/ws/bin:/run/wrappers/bin".into())));
    }
}
