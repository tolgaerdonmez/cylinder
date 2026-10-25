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
use crate::privileged::client::Client;
use crate::privileged::request::Op;
use crate::workspace;

/// The environment `cy run` gives its child, on top of the inherited one.
///
/// # Errors
///
/// The identity or GitHub config cannot be read.
pub fn child_env(app: &App, grant: &Grant) -> CyResult<Vec<(String, String)>> {
    let mut env = workspace_env(app, grant)?;
    let bin = app.workspace_dir(&grant.id).join("bin");
    env.push(("PATH".to_owned(), with_bin(&bin)?));
    Ok(env)
}

/// `PATH` with a workspace's `bin/` first.
///
/// # Errors
///
/// A `PATH` entry that cannot be joined.
pub fn with_bin(bin: &std::path::Path) -> CyResult<String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let joined = std::env::join_paths(
        std::iter::once(bin.to_path_buf()).chain(std::env::split_paths(&path)),
    )
    .map_err(CyError::internal)?;
    Ok(joined.to_string_lossy().into_owned())
}

/// The workspace environment of a grant, without `PATH`.
///
/// # Errors
///
/// The identity or GitHub config cannot be read.
pub fn workspace_env(app: &App, grant: &Grant) -> CyResult<Vec<(String, String)>> {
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
    Ok(workspace::env(app, &spec, &cy))
}

/// Checks the grant, takes its run lock, slides it and returns the child's environment (local
/// state).
fn start_local(
    app: &App,
    grant_id: &str,
    end_on_exit: bool,
) -> CyResult<(Vec<(String, String)>, std::fs::File)> {
    let journal = app.journal()?;
    let grant = super::live_grant(app, &journal, grant_id)?;
    let lock_path = app.run_dir(&grant.id).join("lock");
    let lock = fsutil::try_lock(&lock_path).map_err(CyError::internal)?;
    let Some(lock) = lock else {
        return Err(busy(grant_id));
    };
    // Starting a worker is a privileged call: it slides the grant.
    grant::slide(&journal, &grant, app.clock.now_ms())?;
    if end_on_exit {
        grant::mark_end_on_exit(&journal, &grant.id)?;
    }
    Ok((child_env(app, &grant)?, lock))
}

fn busy(grant_id: &str) -> CyError {
    CyError::new(
        "run.busy",
        format!("another `cy run` holds grant `{grant_id}`"),
    )
}

/// The same through `cy-priv`: it checks the grant, creates the run lock and hands out the
/// environment; the wrapper takes the lock (a read-only open is enough) before `--end-on-exit`
/// is recorded, so the backstop never sees an unheld lock for a live wrapper.
fn start_privileged(
    client: &Client,
    grant_id: &str,
    end_on_exit: bool,
) -> CyResult<(Vec<(String, String)>, std::fs::File)> {
    let lease = client.lease(grant_id)?;
    let run = |end_on_exit: bool| {
        client.report(&Op::Run {
            grant: grant_id.to_owned(),
            lease: Some(lease.clone()),
            end_on_exit,
        })
    };
    let started = run(false)?;
    let lock_path = started.json["lock"]
        .as_str()
        .map(std::path::PathBuf::from)
        .ok_or_else(|| CyError::new("priv.bad_response", "cy-priv named no run lock"))?;
    let lock = fsutil::try_lock_existing(&lock_path)
        .map_err(|e| CyError::new("run.lock", format!("{}: {e}", lock_path.display())))?
        .ok_or_else(|| busy(grant_id))?;
    if end_on_exit {
        run(true)?;
    }
    let mut env: Vec<(String, String)> = started.json["env"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    let bin = started.json["bin"]
        .as_str()
        .map(std::path::PathBuf::from)
        .ok_or_else(|| CyError::new("priv.bad_response", "cy-priv named no workspace"))?;
    env.push(("PATH".to_owned(), with_bin(&bin)?));
    Ok((env, lock))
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
    let (env, lock) = match app.client() {
        Some(client) => start_privileged(client, grant_id, end_on_exit)?,
        None => start_local(app, grant_id, end_on_exit)?,
    };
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
        let ended = if let Some(client) = app.client() {
            client
                .lease(grant_id)
                .and_then(|lease| {
                    client.report(&Op::End {
                        grant: grant_id.to_owned(),
                        lease: Some(lease),
                    })
                })
                .map(drop)
        } else {
            let host = Host::start(app).await?;
            let ended = grant::end(app, &host, grant_id, "worker exited").await;
            host.stop().await;
            ended.map(drop)
        };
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
