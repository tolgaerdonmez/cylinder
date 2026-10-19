//! `cy run --grant <id> [--end-on-exit] -- <cmd>` (L-7, W-2).
//!
//! Runs the command with the grant's workspace environment (paths and settings, no secrets) and
//! waits for it - an event, not a poll. With `--end-on-exit` the wrapper holds the grant's run
//! lock while the command runs and ends the grant as soon as the command exits, however it
//! exits. If the wrapper itself is killed, the kernel drops the lock with it and the next
//! non-hot `cy` call (or the boot-time `cy gc`) ends the grant.

use std::os::unix::process::ExitStatusExt as _;

use crate::app::App;
use crate::fsutil;
use crate::grant::{self, Grant};
use crate::host::Host;
use crate::output::{self, CyError, CyResult};
use crate::workspace;

/// The environment `cy run` gives its child, on top of the inherited one.
///
/// # Errors
///
/// The identity or GitHub config cannot be read.
pub fn child_env(app: &App, grant: &Grant) -> CyResult<Vec<(String, String)>> {
    let (name, email) = app.config.identity()?;
    let cfg = app.github_config()?;
    let spec = workspace::Spec {
        grant: grant.id.clone(),
        job: grant.subject.clone(),
        harness: grant.request.harness.clone(),
        box_name: grant.request.box_name.clone(),
        name,
        email,
        signing_key: app.config.identity.signing_key.clone(),
        git_url: cfg.git_url(),
        git_host: cfg.git_host(),
    };
    let cy = workspace::stable_cy(app);
    let mut env = workspace::env(app, &spec, &cy);
    let bin = app.workspace_dir(&grant.id).join("bin");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let joined = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path)))
        .map_err(CyError::internal)?;
    env.push(("PATH".to_owned(), joined.to_string_lossy().into_owned()));
    Ok(env)
}

/// Runs the command; returns its exit code (128 + signal when it was killed).
///
/// # Errors
///
/// An inactive grant, a busy run lock, or a command that cannot start.
pub async fn run(app: &App, grant_id: &str, end_on_exit: bool, argv: &[String]) -> CyResult<u8> {
    let (program, rest) = argv
        .split_first()
        .ok_or_else(|| CyError::new("run.no_command", "nothing to run").exit(output::EXIT_USAGE))?;
    let journal = app.journal()?;
    let grant = super::live_grant(app, &journal, grant_id)?;
    let lock_path = app.run_dir(&grant.id).join("lock");
    let lock = fsutil::try_lock(&lock_path).map_err(CyError::internal)?;
    let Some(lock) = lock else {
        return Err(CyError::new(
            "run.busy",
            format!("another `cy run` holds grant `{grant_id}`"),
        ));
    };
    // Starting a worker is a privileged call: it slides the grant.
    grant::slide(&journal, &grant, app.clock.now_ms())?;
    if end_on_exit {
        grant::mark_end_on_exit(&journal, &grant.id)?;
    }
    let env = child_env(app, &grant)?;
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(rest)
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .envs(env);
    let mut child = cmd
        .spawn()
        .map_err(|e| CyError::new("run.spawn", format!("{program}: {e}")))?;
    let pid = child.id();
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .map_err(CyError::internal)?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(CyError::internal)?;
    let mut hangup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
        .map_err(CyError::internal)?;
    let forward = |signal: rustix::process::Signal| {
        if let Some(pid) = pid
            .and_then(|p| i32::try_from(p).ok())
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process(pid, signal);
        }
    };
    let status = loop {
        tokio::select! {
            status = child.wait() => break status.map_err(CyError::internal)?,
            // The terminal delivers SIGINT to the worker too; the wrapper just keeps waiting.
            _ = interrupt.recv() => {}
            _ = terminate.recv() => forward(rustix::process::Signal::TERM),
            _ = hangup.recv() => forward(rustix::process::Signal::HUP),
        }
    };
    let code = status
        .code()
        .map(|c| u8::try_from(c).unwrap_or(1))
        .or_else(|| status.signal().map(|s| u8::try_from(128 + s).unwrap_or(1)))
        .unwrap_or(1);
    if end_on_exit {
        let host = Host::start(app).await?;
        let ended = grant::end(app, &host, &grant.id, "worker exited").await;
        host.stop().await;
        drop(lock);
        if let Err(e) = ended {
            output::errln(&format!(
                "cy: ending grant {grant_id} failed: {}",
                e.message
            ));
        }
    }
    Ok(code)
}
