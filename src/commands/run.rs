//! `cy run --grant <id> [--end-on-exit] -- <cmd>` (L-7, W-2, secret-delivery).
//!
//! Runs the command with the grant's workspace environment (paths and settings) and waits for
//! it - an event, not a poll. When the grant carries `secret:` keys, they are read through the
//! `secrets` service first and handed to the command as `0400` files under
//! `$CYLINDER_SECRETS_DIR` or as the variables the grant's profile names (see
//! [`crate::delivery`]); the directory is removed as soon as the command exits. With
//! `--end-on-exit` the wrapper holds the grant's run lock while the command runs and ends the
//! grant as soon as the command exits, however it exits. If the wrapper itself is killed, the
//! kernel drops the lock with it and the next non-hot `cy` call (or the boot-time `cy gc`) ends
//! the grant, which removes its workspace and any secrets left in it.
//!
//! On a privileged box with a worker user (`[priv] worker`), an orchestrator's `cy run` starts
//! the command as the worker with a rebuilt environment (see [`crate::privileged::worker`]).

use std::collections::BTreeMap;
use std::os::unix::process::ExitStatusExt as _;

use cylinder_core::{Cause, Journal};
use serde_json::json;

use crate::app::App;
use crate::delivery;
use crate::fsutil;
use crate::grant::{self, Grant, KERNEL, Scope, scope};
use crate::host::Host;
use crate::kernel::Capability;
use crate::output::{self, CyError, CyResult};
use crate::privileged::client::Client;
use crate::privileged::request::Op;
use crate::privileged::worker::{self, Launch};
use crate::project::ProjectId;
use crate::secrets::SecretSet;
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
    with_bin_on(bin, &std::env::var_os("PATH").unwrap_or_default())
}

/// `path` with a workspace's `bin/` first.
///
/// # Errors
///
/// A `PATH` entry that cannot be joined.
pub fn with_bin_on(bin: &std::path::Path, path: &std::ffi::OsStr) -> CyResult<String> {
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

/// Checks the grant, takes its run lock, delivers its secrets, slides it and returns the child's
/// environment (local state).
async fn start_local(
    app: &App,
    grant_id: &str,
    end_on_exit: bool,
    argv: &[String],
) -> CyResult<Started> {
    let journal = app.journal()?;
    let grant = super::live_grant(app, &journal, grant_id)?;
    let command = scope::check_run(&grant, argv)?;
    let lock_path = app.run_dir(&grant.id).join("lock");
    let lock = fsutil::try_lock(&lock_path).map_err(CyError::internal)?;
    let Some(lock) = lock else {
        return Err(busy(grant_id));
    };
    // Before anything changes the grant: a secret that cannot be delivered starts nothing.
    let delivered = deliver(app, &journal, &grant).await?;
    // Starting a worker is a privileged call: it slides the grant.
    grant::slide(&journal, &grant, app.clock.now_ms())?;
    if end_on_exit {
        grant::mark_end_on_exit(&journal, &grant.id)?;
    }
    let env = child_env(app, &grant)?;
    // Last, when nothing of ours can fail any more: this uses the run of a `once` grant.
    scope::start_run(&journal, &grant, &command, app.clock.now_ms())?;
    Ok(Started {
        command,
        env,
        lock,
        delivered,
        ends: end_on_exit || grant.scope == Some(Scope::Once),
    })
}

/// A run that may start its command.
struct Started {
    /// The program and its arguments.
    command: Vec<String>,
    /// The child's environment.
    env: Vec<(String, String)>,
    /// The grant's run lock.
    lock: std::fs::File,
    /// Its secrets.
    delivered: Delivered,
    /// Whether the grant ends when the command exits.
    ends: bool,
}

fn busy(grant_id: &str) -> CyError {
    CyError::new(
        "run.busy",
        format!("another `cy run` holds grant `{grant_id}`"),
    )
}

/// The same through `cy-priv`: it checks the grant, creates the run lock and hands out the
/// environment; the wrapper takes the lock (a read-only open is enough) before `--end-on-exit`
/// or the start of a `once` grant's run is recorded, so the backstop never sees an unheld lock for a live wrapper. `cy-priv` refuses a
/// grant that carries `secret:` keys: secret delivery does not go through it yet. `PATH` is the
/// workspace `bin/` before `launch`'s base path.
fn start_privileged(
    client: &Client,
    grant_id: &str,
    end_on_exit: bool,
    argv: &[String],
    launch: &Launch,
) -> CyResult<Started> {
    let lease = client.lease(grant_id)?;
    let run = |end_on_exit: bool, start: bool, command: &[String]| {
        client.report(&Op::Run {
            grant: grant_id.to_owned(),
            lease: Some(lease.clone()),
            end_on_exit,
            start,
            command: command.to_vec(),
        })
    };
    let started = run(false, false, &[])?;
    let once = started.json["scope"] == json!(Scope::Once);
    if argv.is_empty() && !once {
        return Err(CyError::new("run.no_command", "nothing to run").exit(output::EXIT_USAGE));
    }
    let lock_path = started.json["lock"]
        .as_str()
        .map(std::path::PathBuf::from)
        .ok_or_else(|| CyError::new("priv.bad_response", "cy-priv named no run lock"))?;
    let lock = fsutil::try_lock_existing(&lock_path)
        .map_err(|e| CyError::new("run.lock", format!("{}: {e}", lock_path.display())))?
        .ok_or_else(|| busy(grant_id))?;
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
    let base = launch.base_path().unwrap_or_default();
    env.push(("PATH".to_owned(), with_bin_on(&bin, &base)?));
    // Last, when nothing of ours can fail any more: this uses the run of a `once` grant, which
    // may also name the command.
    let command = if once {
        let answer = run(end_on_exit, true, argv)?;
        serde_json::from_value(answer.json["command"].clone())
            .map_err(|_| CyError::new("priv.bad_response", "cy-priv named no command"))?
    } else {
        if end_on_exit {
            run(true, false, &[])?;
        }
        argv.to_vec()
    };
    Ok(Started {
        command,
        env,
        lock,
        delivered: Delivered::default(),
        ends: end_on_exit || once,
    })
}

/// The grant's secrets for one run: the files' directory (removed when dropped) and the values
/// handed over as variables.
#[derive(Default)]
struct Delivered {
    dir: Option<delivery::Dir>,
    sets: Vec<SecretSet>,
    /// `(variable, index into sets, file, key)`.
    vars: Vec<(String, usize, String, String)>,
}

impl Delivered {
    fn apply(&self, cmd: &mut tokio::process::Command) {
        if let Some(dir) = &self.dir {
            cmd.env(delivery::ENV_DIR, dir.path());
        }
        for (name, set, file, key) in &self.vars {
            if let Some(value) = self.sets[*set].get(file, key) {
                cmd.env(name, value.expose());
            }
        }
    }
}

fn secrets_error(message: String) -> CyError {
    CyError::new("run.secrets", message).hint(
        "`cy secret verify --project <owner/repo>` checks the signed manifest; the command was \
         not started",
    )
}

/// Reads the grant's secret keys and writes the file-delivered ones. Nothing is written unless
/// every key was read.
async fn deliver(app: &App, journal: &Journal, grant: &Grant) -> CyResult<Delivered> {
    let refs = delivery::refs(&grant.request.parsed())?;
    let workspace = app.workspace_dir(&grant.id);
    // A directory left by a killed wrapper never survives into the next run.
    delivery::wipe(&workspace)?;
    if refs.is_empty() {
        return Ok(Delivered::default());
    }
    let mut by_project: BTreeMap<ProjectId, Vec<Capability>> = BTreeMap::new();
    for (cap, r) in &refs {
        by_project
            .entry(r.project.clone())
            .or_default()
            .push(cap.clone());
    }
    let host = Host::start(app).await?;
    let read = async {
        let service = host
            .secrets()
            .ok_or_else(|| secrets_error("no plugin provides `secrets`".to_owned()))?;
        let mut sets = Vec::new();
        for (project, caps) in &by_project {
            let set = service
                .read(project, caps)
                .await
                .map_err(|e| secrets_error(format!("cannot read the grant's secrets: {e}")))?;
            sets.push(set);
        }
        Ok::<_, CyError>(sets)
    }
    .await;
    host.stop().await;
    let mut out = Delivered {
        sets: read?,
        ..Delivered::default()
    };
    // cy reads the project's default branch, not a working copy: when it could not be fetched,
    // the values come from the last fetched commit, which may be out of date. The run goes on
    // (`cy exec` refuses instead), with a warning and `stale` in the audit.
    for set in &out.sets {
        if let Some(stale) = &set.stale {
            output::errln(&stale_warning(set, stale));
        }
    }
    let vars: BTreeMap<&str, &str> = grant
        .request
        .secret_env
        .iter()
        .map(|(name, key)| (key.as_str(), name.as_str()))
        .collect();
    let mut audit = Vec::new();
    for (_, r) in &refs {
        let resource = delivery::resource(r);
        let set = out
            .sets
            .iter()
            .position(|s| s.project == r.project)
            .ok_or_else(|| secrets_error(format!("`{resource}` was not read")))?;
        let commit = out.sets[set].commit.clone();
        let stale = out.sets[set].stale.clone();
        let serial = out.sets[set].serial;
        let value = out.sets[set]
            .get(&r.file, &r.key)
            .ok_or_else(|| secrets_error(format!("`{resource}` was not returned")))?;
        let how = if let Some(name) = vars.get(resource.as_str()) {
            out.vars
                .push(((*name).to_owned(), set, r.file.clone(), r.key.clone()));
            (*name).to_owned()
        } else {
            let dir = match &out.dir {
                Some(dir) => dir,
                None => out.dir.insert(delivery::Dir::create(&workspace)?),
            };
            dir.write(r, value.expose().as_bytes())?;
            "file".to_owned()
        };
        let mut row = json!({ "key": resource, "as": how, "commit": commit, "serial": serial });
        if let Some(stale) = stale {
            row["stale"] = json!(stale);
        }
        audit.push(row);
    }
    journal.store().write(|tx| {
        tx.audit(
            &Cause::new(KERNEL),
            "grant.secrets.delivered",
            &grant.id,
            &json!({ "keys": audit }),
        )
    })?;
    Ok(out)
}

/// The warning `cy run` prints when a project's secrets come from a possibly stale commit.
fn stale_warning(set: &SecretSet, stale: &str) -> String {
    format!(
        "cy: warning: the secrets of {} come from commit {}, which may be out of date: cy \
         reads the project's default branch and could not fetch it ({stale}); a value or binding \
         the owner changed since may be missing. The run goes on; `cy exec` would refuse",
        set.project,
        short(&set.commit)
    )
}

fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}

/// Runs the command; returns its exit code (128 + signal when it was killed). A `once` grant may
/// name the command itself, is used by one run and always ends with it.
///
/// # Errors
///
/// An inactive or used grant, a busy run lock, a granted secret that cannot be read or written, or a
/// command that cannot start.
pub async fn run(app: &App, grant_id: &str, end_on_exit: bool, argv: &[String]) -> CyResult<u8> {
    // On a box with a worker user, who may start the job and as whom is settled before the
    // grant is touched.
    let launch = match app.client() {
        Some(client) => worker::launch(&app.config.privileged, &client.roots)?,
        None => Launch::Direct,
    };
    let Started {
        command,
        env,
        lock,
        mut delivered,
        ends,
    } = match app.client() {
        Some(client) => start_privileged(client, grant_id, end_on_exit, argv, &launch)?,
        None => start_local(app, grant_id, end_on_exit, argv).await?,
    };
    let (program, rest) = command
        .split_first()
        .ok_or_else(|| CyError::internal("a run without a command"))?;
    let mut cmd = launch.command(program, rest, &env);
    delivered.apply(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            if ends {
                end(app, grant_id, lock).await?;
            }
            return Err(CyError::new("run.spawn", format!("{program}: {e}")));
        }
    };
    // The child has its copy; cylinder's values are wiped now (the files stay until it exits).
    drop(cmd);
    delivered.sets.clear();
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
    drop(delivered);
    let code = status
        .code()
        .map(|c| u8::try_from(c).unwrap_or(1))
        .or_else(|| status.signal().map(|s| u8::try_from(128 + s).unwrap_or(1)))
        .unwrap_or(1);
    if ends {
        end(app, grant_id, lock).await?;
    }
    Ok(code)
}

/// Ends the grant after its run and then lets go of its run lock. A failure is printed: the next
/// `cy` command ends it.
async fn end(app: &App, grant_id: &str, lock: std::fs::File) -> CyResult<()> {
    let ended = if let Some(client) = app.client() {
        client
            .lease(grant_id)
            .and_then(|lease| {
                client.report(&Op::End {
                    grant: grant_id.to_owned(),
                    lease: Some(lease),
                    parent: None,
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
    Ok(())
}
