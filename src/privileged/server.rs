//! `cy-priv`: the one privileged entry point (K-3a).
//!
//! It takes no arguments, enters privileged mode with the fixed roots, refuses a state directory
//! that is a symlink, belongs to someone else or is open to group or others, moves into it, reads
//! one request from stdin, checks the caller's role for that op and runs it with the same code
//! the `cy` commands use. The answer is one JSON object on stdout (see [`super::request`]).

use std::fmt::Write as _;
use std::io::Read as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::sync::Arc;

use cylinder_core::Cause;
use rusqlite::params;
use serde_json::{Value, json};

use super::request::{self, Op};
use super::signed::{self, Action, Body, Receive, RotateKey};
use super::{Roots, approvals, caller_uid, user_name};
use crate::app::App;
use crate::cache;
use crate::clock::SystemClock;
use crate::commands;
use crate::fsutil;
use crate::grant::{self, Caller, Choice, Grant, NewGrant, Via, approve, partial, scope};
use crate::host::Host;
use crate::kernel::Requester;
use crate::output::{self, CyError, CyResult, EXIT_USAGE, Outcome, Report};
use crate::project::ProjectId;
use crate::redact;
use crate::secrets::identity;

/// Audit attribution for the privileged interface.
pub const PLUGIN: &str = "cy-priv";

/// What an op answers.
enum Reply {
    /// A report, printed through the redactor.
    Report(Report),
    /// Data that must arrive as it is: a token or secret values the caller may have, or signed
    /// bytes, which the redactor must not touch.
    Exact(Value),
}

/// The `cy-priv` entry point; returns the process exit code.
#[must_use]
pub fn main() -> u8 {
    redact::install_panic_hook();
    redact::disable_core_dumps();
    if std::env::args_os().len() > 1 {
        let e = CyError::new(
            "priv.arguments",
            "cy-priv takes no arguments; it reads one JSON request from stdin",
        )
        .exit(EXIT_USAGE);
        output::outln(&request::error_response(&e).to_string());
        return e.exit;
    }
    let roots = super::enter(Roots::fixed());
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            let e = CyError::internal(e);
            output::outln(&request::error_response(&e).to_string());
            return e.exit;
        }
    };
    match runtime.block_on(serve(roots)) {
        Ok(Reply::Report(report)) => {
            output::outln(&request::report_response(&report).to_string());
            report.outcome.exit()
        }
        Ok(Reply::Exact(data)) => {
            let response = json!({ "ok": true, "outcome": "ok", "data": data, "text": "" });
            output::secret_out(&format!("{response}\n"));
            output::EXIT_OK
        }
        Err(e) => {
            output::outln(&request::error_response(&e).to_string());
            e.exit
        }
    }
}

/// Refuses a state directory that is not a real directory owned by this user and closed to
/// group and others; creates it (`0700`) when it does not exist.
fn check_state(dir: &Path) -> CyResult<()> {
    let refuse = |why: &str| {
        CyError::new(
            "priv.state",
            format!("the state directory {} is refused: {why}", dir.display()),
        )
        .hint("it must be a directory owned by the cylinder user with mode 0700")
    };
    let meta = match std::fs::symlink_metadata(dir) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            fsutil::private_dir(dir).map_err(CyError::internal)?;
            std::fs::symlink_metadata(dir).map_err(CyError::internal)?
        }
        Err(e) => return Err(refuse(&e.to_string())),
    };
    if !meta.file_type().is_dir() {
        return Err(refuse("not a directory (or a symlink)"));
    }
    if meta.uid() != rustix::process::geteuid().as_raw() {
        return Err(refuse("owned by another user"));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(refuse("open to group or others"));
    }
    Ok(())
}

fn read_request() -> CyResult<Vec<u8>> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(u64::try_from(request::MAX_SYNC).unwrap_or(u64::MAX) + 1)
        .read_to_end(&mut bytes)
        .map_err(CyError::internal)?;
    Ok(bytes)
}

async fn serve(roots: &Roots) -> CyResult<Reply> {
    check_state(&roots.state)?;
    std::env::set_current_dir(&roots.state).map_err(CyError::internal)?;
    let op = request::parse(&read_request()?)?;
    let app = App::privileged(roots, Arc::new(SystemClock))?;
    super::set_child_path(
        app.config
            .privileged
            .path
            .as_deref()
            .unwrap_or(super::DEFAULT_PATH),
    );
    let uid = caller_uid();
    // What its role rests on is settled per op.
    let caller = Caller {
        uid,
        user: user_name(&roots.passwd, uid),
        via: Via::Env,
    };
    only_syncs(&app, &caller, &op)?;
    dispatch(&app, &caller, op).await
}

/// How an error names the caller.
fn who(caller: &Caller) -> String {
    caller
        .user
        .clone()
        .unwrap_or_else(|| format!("uid {}", caller.uid))
}

/// Refuses the syncer everything but its two operations.
fn only_syncs(app: &App, caller: &Caller, op: &Op) -> CyResult<()> {
    if app.config.privileged.is_syncer(caller.user.as_deref())
        && !matches!(op, Op::SyncOut { .. } | Op::SyncIn { .. })
    {
        return Err(CyError::new(
            "priv.role",
            format!(
                "{} only syncs approvals, `{}` is refused",
                who(caller),
                op.name()
            ),
        ));
    }
    Ok(())
}

pub(super) fn orchestrator(app: &App, caller: &Caller, op: &str) -> CyResult<()> {
    if app
        .config
        .privileged
        .is_orchestrator(caller.uid, caller.user.as_deref())
    {
        return Ok(());
    }
    Err(CyError::new(
        "priv.role",
        format!(
            "`{op}` is an orchestrator operation and {} is not an orchestrator on this box",
            who(caller)
        ),
    )
    .hint("orchestrators are listed in [priv] orchestrators in /etc/cylinder/cylinder.toml"))
}

/// Refuses whoever may be a job an operation that asks for the owner's passphrase. The owner may
/// have logged in as a user that is no orchestrator (`users` of the NixOS module), so on a box with
/// a worker that is everyone else; without one, jobs have no user of their own, and only
/// orchestrators are let through.
fn no_job(app: &App, caller: &Caller, op: &str) -> CyResult<()> {
    let cfg = &app.config.privileged;
    let name = caller.user.as_deref();
    if cfg.is_orchestrator(caller.uid, name)
        || (cfg.worker().is_some() && name.is_some() && !cfg.is_worker(name))
    {
        return Ok(());
    }
    Err(CyError::new(
        "priv.role",
        format!(
            "`{op}` asks for the owner's passphrase, and jobs may run as {}",
            who(caller)
        ),
    )
    .hint("log in as an orchestrator, or as another user of this box that is not its worker"))
}

/// The grant `id` when `lease` is its lease.
pub(super) fn leased(app: &App, id: &str, lease: &str) -> CyResult<Grant> {
    let journal = app.journal()?;
    let grant = grant::get(&journal, id)?;
    let hash = fsutil::hex(&<sha2::Sha256 as sha2::Digest>::digest(lease.as_bytes()));
    if grant.lease_hash.as_deref() != Some(hash.as_str()) {
        return Err(CyError::new(
            "priv.lease",
            format!("that lease does not belong to grant `{id}`"),
        ));
    }
    Ok(grant)
}

fn orchestrator_or_lease(
    app: &App,
    caller: &Caller,
    op: &str,
    id: &str,
    lease: Option<&str>,
) -> CyResult<()> {
    match lease {
        Some(lease) => leased(app, id, lease).map(drop),
        None => orchestrator(app, caller, op),
    }
}

/// Lets through an orchestrator, the job that holds grant `id`, or, with `parent`, the job that
/// asked for it.
fn orchestrator_or_job(
    app: &App,
    caller: &Caller,
    op: &str,
    id: &str,
    parent: Option<&str>,
    lease: Option<&str>,
) -> CyResult<()> {
    match (parent, lease) {
        (Some(parent), Some(lease)) => approvals::asked_by(app, id, &leased(app, parent, lease)?),
        _ => orchestrator_or_lease(app, caller, op, id, lease),
    }
}

#[allow(clippy::too_many_lines)] // one match: each op, its role check and the code it reuses
async fn dispatch(app: &App, caller: &Caller, op: Op) -> CyResult<Reply> {
    let name = op.name();
    match op {
        Op::Grant {
            subject,
            profile,
            repos,
            harness,
            max_ttl,
            mode,
            what,
            why,
        } => {
            orchestrator(app, caller, name)?;
            crate::cli::maintain(app).await?;
            let new = NewGrant {
                subject,
                profile,
                repos,
                harness,
                max_ttl,
                mode,
                requester: Some((Requester::Orchestrator, None)),
                caller: Some(Caller {
                    via: Via::Orchestrator,
                    ..caller.clone()
                }),
                what,
                why,
                command: Vec::new(),
            };
            grant::request(app, new).await.map(Reply::Report)
        }
        Op::Request {
            parent,
            lease,
            profile,
            repos,
            harness,
            max_ttl,
            mode,
            what,
            why,
            command,
        } => {
            leased(app, &parent, &lease)?;
            crate::cli::maintain(app).await?;
            let asked = approvals::Asked {
                profile,
                repos,
                harness,
                max_ttl,
                mode,
                what,
                why,
                command,
            };
            // Read again: the grant may just have run out.
            let parent = leased(app, &parent, &lease)?;
            approvals::request(app, caller, parent, asked)
                .await
                .map(Reply::Report)
        }
        Op::WaitState {
            grant: id,
            parent,
            lease,
        } => {
            orchestrator_or_job(app, caller, name, &id, parent.as_deref(), lease.as_deref())?;
            if let Some(parent) = &parent {
                // Looking may issue the grant, and nothing is issued for a job that is over.
                let journal = app.journal()?;
                grant::live(&journal, &grant::get(&journal, parent)?, app.clock.now_ms())?;
            }
            grant::wait::look(app, &id)
                .await
                .map(|look| Reply::Report(look.into_report()))
        }
        Op::Deny { grant: id, note } => {
            orchestrator(app, caller, name)?;
            approve::deny_here(app, &id, note.as_deref()).map(Reply::Report)
        }
        Op::SyncOut {
            parent,
            lease,
            wait,
            retry,
        } => {
            let job = parent.as_deref().zip(lease.as_deref());
            let view = approvals::scope(app, caller, name, job)?;
            approvals::sync_out(app, &view, wait.as_ref(), retry).map(Reply::Exact)
        }
        Op::SyncIn {
            parent,
            lease,
            sent,
            answer,
        } => {
            let job = parent.as_deref().zip(lease.as_deref());
            let view = approvals::scope(app, caller, name, job)?;
            approvals::sync_in(app, &view, &sent, answer.as_deref())
                .await
                .map(Reply::Report)
        }
        Op::Resume { grant: id } => {
            orchestrator(app, caller, name)?;
            crate::cli::maintain(app).await?;
            grant::resume(app, &id).await.map(Reply::Report)
        }
        Op::Show {
            grant: id,
            lease,
            parent,
        } => {
            orchestrator_or_job(app, caller, name, &id, parent.as_deref(), lease.as_deref())?;
            let journal = app.journal()?;
            Ok(Reply::Report(grant::result(
                app,
                &grant::get(&journal, &id)?,
            )))
        }
        Op::List {} => {
            orchestrator(app, caller, name)?;
            grant::list_report(app).map(Reply::Report)
        }
        Op::End {
            grant: id,
            lease,
            parent,
        } => {
            orchestrator_or_job(app, caller, name, &id, parent.as_deref(), lease.as_deref())?;
            let host = Host::start(app).await?;
            let out = grant::end(app, &host, &id, "ended by request").await;
            host.stop().await;
            out.map(Reply::Report)
        }
        Op::Run {
            grant: id,
            lease,
            end_on_exit,
            start,
            command,
        } => {
            orchestrator_or_lease(app, caller, name, &id, lease.as_deref())?;
            if start {
                return start_run(app, &id, end_on_exit, &command).map(Reply::Exact);
            }
            run(app, &id, end_on_exit).map(Reply::Report)
        }
        Op::Mint {
            grant: id,
            lease,
            owner,
            repo,
        } => {
            let grant = leased(app, &id, &lease)?;
            mint(app, &grant, &owner, repo.as_deref()).await
        }
        Op::Pushed {
            grant: id,
            lease,
            refs,
        } => {
            let grant = leased(app, &id, &lease)?;
            let journal = app.journal()?;
            grant::live(&journal, &grant, app.clock.now_ms())?;
            let n = grant::record_pushes(&journal, &grant, &refs, app.clock.now_ms())?;
            Ok(Reply::Report(Report::ok(
                json!({ "grant": id, "recorded": n }),
                format!("{n} push(es) recorded"),
            )))
        }
        Op::Decrypt {
            grant: id,
            lease,
            project,
        } => {
            let grant = leased(app, &id, &lease)?;
            decrypt(app, &grant, &project).await
        }
        Op::Approve {
            grant: id,
            reason,
            scope,
            only,
        } => {
            let choice = Choice { scope, only };
            if let Some(reason) = reason {
                orchestrator(app, caller, name)?;
                let evidence = approve::Evidence::Reason(reason);
                return approve::approve_with(app, &id, &evidence, choice).map(Reply::Report);
            }
            no_job(app, caller, name)?;
            approve_strong(app, &id, choice).map(Reply::Report)
        }
        Op::Accept { project } => {
            no_job(app, caller, name)?;
            redact::disable_core_dumps();
            commands::policy::accept(app, &project)
                .await
                .map(Reply::Report)
        }
        Op::Gc {} => {
            let maintenance = crate::cli::maintain(app).await?;
            Ok(Reply::Report(crate::cli::gc(app, maintenance)))
        }
        Op::Doctor { offline } => crate::cli::doctor(app, offline).await.map(Reply::Report),
        Op::Identity {} => {
            let id = identity::box_identity(&app.state_dir, true)
                .map_err(|e| CyError::new("priv.identity", e.to_string()))?;
            Ok(Reply::Report(Report::ok(
                json!({ "recipient": id.recipient() }),
                format!("recipient: {}", id.recipient()),
            )))
        }
        Op::Status {} => crate::github::oauth::status(app).map(Reply::Report),
        Op::Signed { body, signature } => signed(app, &body, &signature).await.map(Reply::Report),
    }
}

/// Creates the run lock of a grant without following links: its directory must be new or a
/// real directory, and the lock file a regular file. Mode `0640`, so the job can open it read
/// only and hold it.
fn run_lock(app: &App, id: &str) -> CyResult<std::path::PathBuf> {
    let dir = app.run_dir(id);
    let root = dir
        .parent()
        .ok_or_else(|| CyError::internal("run directory has no parent"))?;
    workspace_safe_dir(root, &dir)?;
    let lock = dir.join("lock");
    match std::fs::symlink_metadata(&lock) {
        Ok(meta) if meta.file_type().is_file() => {}
        Ok(_) => {
            return Err(CyError::new(
                "priv.symlink",
                format!("{} is not a regular file", lock.display()),
            ));
        }
        Err(_) => {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o640)
                .open(&lock)
                .map_err(|e| CyError::new("priv.io", format!("{}: {e}", lock.display())))?;
        }
    }
    Ok(lock)
}

/// Makes `dir` (one level under `root`) unless it exists as a real directory; `root` itself must
/// be a real directory (created when missing).
fn workspace_safe_dir(root: &Path, dir: &Path) -> CyResult<()> {
    crate::workspace::real_root(root)?;
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_dir() => Ok(()),
        Ok(_) => Err(CyError::new(
            "priv.symlink",
            format!("{} is not a directory", dir.display()),
        )),
        Err(_) => {
            use std::os::unix::fs::DirBuilderExt as _;
            std::fs::DirBuilder::new()
                .mode(0o750)
                .create(dir)
                .map_err(|e| CyError::new("priv.io", format!("{}: {e}", dir.display())))
        }
    }
}

fn run(app: &App, id: &str, end_on_exit: bool) -> CyResult<Report> {
    let journal = app.journal()?;
    let grant = commands::live_grant(app, &journal, id)?;
    scope::unused(&grant)?;
    // Secret delivery writes files the job owns and audits the read; it does not cross cy-priv
    // yet, so a grant with `secret:` keys starts nothing here rather than run without them.
    if !crate::delivery::refs(&grant.request.parsed())?.is_empty() {
        return Err(CyError::new(
            "run.secrets",
            format!("grant `{id}` carries `secret:` keys, which `cy run` cannot deliver through cy-priv yet"),
        )
        .hint("on a box with the privileged interface, request the grant without `secret:` capabilities"));
    }
    let lock = run_lock(app, id)?;
    // Starting a worker is a privileged call: it slides the grant.
    grant::slide(&journal, &grant, app.clock.now_ms())?;
    if end_on_exit {
        grant::mark_end_on_exit(&journal, &grant.id)?;
    }
    let env = commands::run::workspace_env(app, &grant)?;
    let env: serde_json::Map<String, Value> = env
        .into_iter()
        .map(|(k, v)| (k, Value::String(v)))
        .collect();
    Ok(Report::ok(
        json!({
            "grant": id,
            "env": env,
            "bin": app.workspace_dir(id).join("bin"),
            "lock": lock,
            "scope": grant.scope,
        }),
        String::new(),
    ))
}

/// The last step before the caller starts its command: it holds the run lock, whoever it is, and
/// the run of a `once` grant is used. Answers with the command to start, which `cy-priv` records
/// and cannot check.
fn start_run(app: &App, id: &str, end_on_exit: bool, command: &[String]) -> CyResult<Value> {
    let journal = app.journal()?;
    let grant = commands::live_grant(app, &journal, id)?;
    let command = scope::check_run(&grant, command)?;
    if !fsutil::is_locked(&app.run_dir(id).join("lock")).map_err(CyError::internal)? {
        return Err(CyError::new(
            "run.lock",
            format!("nobody holds the run lock of grant `{id}`"),
        )
        .hint("start the command with `cy run`"));
    }
    if end_on_exit {
        grant::mark_end_on_exit(&journal, id)?;
    }
    scope::start_run(&journal, &grant, &command, app.clock.now_ms())?;
    Ok(json!({ "grant": id, "command": command }))
}

async fn mint(app: &App, leased: &Grant, owner: &str, repo: Option<&str>) -> CyResult<Reply> {
    let journal = app.journal()?;
    let now = app.clock.now_ms();
    grant::live(&journal, leased, now)?;
    // The job's own grant, or what the owner approved on top of it until the job ends.
    let grant = &grant::covering(&journal, leased, owner, repo, now)?;
    let covered = match repo {
        Some(repo) => {
            grant.request.covers(repo)
                && repo
                    .split('/')
                    .next()
                    .is_some_and(|o| o.eq_ignore_ascii_case(owner))
        }
        None => grant
            .request
            .owners()
            .iter()
            .any(|o| o.eq_ignore_ascii_case(owner)),
    };
    if !covered {
        return Err(CyError::new(
            "priv.not_covered",
            format!(
                "grant `{}` does not cover {}",
                grant.id,
                repo.unwrap_or(owner)
            ),
        ));
    }
    let entry = cache::token(app, &journal, grant, owner, repo).await?;
    Ok(Reply::Exact(json!({
        "token": entry.token.expose(),
        "username": entry.username,
        "expires_at": entry.expires_at,
        "kind": entry.kind,
    })))
}

async fn decrypt(app: &App, grant: &Grant, project: &str) -> CyResult<Reply> {
    let journal = app.journal()?;
    grant::live(&journal, grant, app.clock.now_ms())?;
    scope::may_mint(app, grant)?;
    let project = ProjectId::parse(project)
        .map_err(|e| CyError::new("priv.bad_request", e).exit(EXIT_USAGE))?;
    let host = Host::start(app).await?;
    let read = match host.secrets() {
        Some(secrets) => secrets
            .read(&project, &grant.request.parsed())
            .await
            .map_err(|e| CyError::new("secret.read", e)),
        None => Err(CyError::new(
            "secret.unavailable",
            "no plugin provides `secrets`",
        )),
    };
    host.stop().await;
    let set = read?;
    let mut values = serde_json::Map::new();
    for name in set.names() {
        let Some((file, key)) = name.rsplit_once('/') else {
            continue;
        };
        if let Some(value) = set.get(file, key) {
            values.insert(name.clone(), Value::String(value.expose().to_owned()));
        }
    }
    Ok(Reply::Exact(json!({
        "project": set.project.to_string(),
        "commit": set.commit,
        "stale": set.stale,
        "serial": set.serial,
        "values": values,
    })))
}

fn approve_strong(app: &App, id: &str, choice: Choice) -> CyResult<Report> {
    let journal = app.journal()?;
    let g = grant::get(&journal, id)?;
    redact::disable_core_dumps();
    // The caller's own words: nobody else's request is shown to it before the passphrase.
    let part = choice.only.as_ref().map_or_else(String::new, |only| {
        let only = crate::presence::reason_text(&only.join(", "), 400);
        format!(" only in part: allow {only}, refuse everything else")
    });
    let Some(passphrase) = approve::read_tty_passphrase(&format!(
        "approve grant {id}{}{part}\ncylinder owner passphrase: ",
        approve::covers(choice.scope)
    ))?
    else {
        return Ok(Report::with(
            Outcome::Pending,
            json!({ "grant": id, "state": "pending", "needs": g.verdict, "reason": "no terminal" }),
            approve::no_terminal(id, g.verdict),
        ));
    };
    let factor = approve::passphrase_factor(app, &passphrase)?;
    // Only now, because this shows what was asked for and anyone may come this far without it.
    let only = choice.only.as_deref();
    let scope = match choice.scope {
        None if g.request.parent.is_some() => Some(approve::ask_scope(
            &g,
            partial::picked(&g, only)?.as_deref(),
        )?),
        named => named,
    };
    let choice = Choice { scope, ..choice };
    approve::approve_with(app, id, &approve::Evidence::Factor(factor), choice)
}

const NONCES: &str = "CREATE TABLE IF NOT EXISTS priv_nonces (
    nonce TEXT PRIMARY KEY,
    issued_at INTEGER NOT NULL
)";

/// Verifies a signed request, claims its nonce (with an audit row, in one transaction) and runs
/// its action.
async fn signed(app: &App, body: &str, signature: &str) -> CyResult<Report> {
    let cfg: crate::secrets::SecretsConfig = app.config.plugin_config(crate::secrets::PLUGIN)?;
    let key = cfg.owner_verifying_key().map_err(|e| {
        CyError::new("priv.no_owner_key", e.to_string()).hint(
            "set owner_key under [plugins.secrets-sops.config] in /etc/cylinder/cylinder.toml",
        )
    })?;
    let box_name = app.config.box_name.clone().ok_or_else(|| {
        CyError::new("config.no_box", "this box has no name")
            .hint("set `box = \"<name>\"` in /etc/cylinder/cylinder.toml")
    })?;
    let now = app.clock.now_ms();
    let body: Body = signed::verify(&key, &box_name, now, body, signature)?;
    let journal = app.journal()?;
    let action = body.action.name();
    journal
        .store()
        .write(|tx| {
            let conn = tx.conn();
            conn.execute_batch(NONCES)?;
            conn.execute(
                "DELETE FROM priv_nonces WHERE issued_at < ?1",
                [now - 2 * signed::MAX_SKEW_MS],
            )?;
            let fresh = conn.execute(
                "INSERT OR IGNORE INTO priv_nonces (nonce, issued_at) VALUES (?1, ?2)",
                params![body.nonce, body.issued_at],
            )?;
            if fresh == 0 {
                return Err(cylinder_core::Error::Journal(
                    "this signed request was already used".to_owned(),
                ));
            }
            tx.audit(
                &Cause::new(PLUGIN),
                "priv.signed",
                &box_name,
                &json!({ "action": action, "issued_at": body.issued_at }),
            )
        })
        .map_err(|e| CyError::new("priv.signature", e.to_string()))?;
    match body.action {
        Action::Receive(receive) => self::receive(app, &box_name, *receive),
        Action::RotateKey(rotate) => rotate_key(app, &box_name, *rotate).await,
        Action::Panic { reason } => panic(app, &reason).await,
        Action::Approvals { roster } => approvals::enable(app, &box_name, roster.as_ref()),
    }
}

fn audit(app: &App, action: &str, subject: &str, data: &Value) -> CyResult<()> {
    app.journal()?
        .store()
        .write(|tx| tx.audit(&Cause::new(PLUGIN), action, subject, data))?;
    Ok(())
}

#[allow(clippy::needless_pass_by_value)] // the received material is dropped (zeroed) here
fn receive(app: &App, box_name: &str, receive: Receive) -> CyResult<Report> {
    let recipient = identity::box_identity(&app.state_dir, true)
        .map_err(|e| CyError::new("priv.identity", e.to_string()))?
        .recipient()
        .to_owned();
    let store = app.rootstore();
    if let Some(record) = &receive.app {
        if record.box_name != box_name {
            return Err(CyError::new(
                "github.wrong_box",
                format!(
                    "the App is for box `{}`, this is `{box_name}`",
                    record.box_name
                ),
            ));
        }
        crate::rootstore::check_key(&record.key_pem)?;
        if let Some(existing) = store.app()?
            && existing.app_id != record.app_id
            && !receive.replace
        {
            return Err(CyError::new(
                "github.import",
                format!(
                    "box `{box_name}` already has App `{}` ({})",
                    existing.slug, existing.app_id
                ),
            )
            .hint("send it again with replace to swap Apps"));
        }
    }
    if let Some(hash) = &receive.passphrase_hash {
        crate::rootstore::check_passphrase_hash(hash)?;
    }
    if let Some(record) = &receive.app {
        store.put_app(record)?;
    }
    if let Some(token) = &receive.user_token {
        store.put_user(token)?;
    }
    if let Some(hash) = &receive.passphrase_hash {
        store.put_passphrase_hash(hash)?;
    }
    let app_info = store.app()?;
    audit(
        app,
        "box.receive",
        box_name,
        &json!({
            "app_id": receive.app.as_ref().map(|a| a.app_id),
            "user_token": receive.user_token.is_some(),
            "passphrase": receive.passphrase_hash.is_some(),
        }),
    )?;
    let mut text = format!("box `{box_name}`: recipient {recipient}");
    if let Some(a) = &receive.app {
        let _ = write!(text, "\nstored App `{}` ({})", a.slug, a.app_id);
    }
    if receive.user_token.is_some() {
        text.push_str("\nstored the user token");
    }
    if receive.passphrase_hash.is_some() {
        text.push_str("\nstored the owner passphrase hash");
    }
    Ok(Report::ok(
        json!({
            "box": box_name,
            "recipient": recipient,
            "app": app_info,
            "user_token": store.user()?.is_some(),
        }),
        text,
    ))
}

async fn rotate_key(app: &App, box_name: &str, rotate: RotateKey) -> CyResult<Report> {
    let store = app.rootstore();
    let current = store.app_for(box_name)?;
    if current.app_id != rotate.app_id {
        return Err(CyError::new(
            "github.wrong_app",
            format!(
                "box `{box_name}` has App {}, not {}",
                current.app_id, rotate.app_id
            ),
        ));
    }
    crate::rootstore::check_key(&rotate.key_pem)?;
    let cfg = app.github_config()?;
    let api = crate::github::api::Api::new(&cfg.api_url, &cfg.web_url);
    crate::github::oauth::key_accepted(
        &api,
        &current.client_id,
        current.app_id,
        &current.slug,
        &rotate.key_pem,
        app.clock.now_ms().div_euclid(1000),
    )
    .await?;
    let previous = store.replace_key(box_name, rotate.key_pem, app.clock.now_ms())?;
    audit(
        app,
        "github.rotate",
        box_name,
        &json!({ "app_id": current.app_id, "previous_stored_at": previous }),
    )?;
    Ok(Report::ok(
        json!({
            "box": box_name,
            "app_id": current.app_id,
            "slug": current.slug,
            "html_url": current.html_url,
            "rotated": true,
            "previous_stored_at": previous,
        }),
        format!(
            "box `{box_name}` now signs with the new key of App `{}`",
            current.slug
        ),
    ))
}

async fn panic(app: &App, reason: &str) -> CyResult<Report> {
    let Some(journal) = app.existing_journal()? else {
        return Ok(Report::ok(
            json!({ "ended": [], "failed": [] }),
            "no grants",
        ));
    };
    let host = Host::start(app).await?;
    let mut ended = Vec::new();
    let mut failed = Vec::new();
    for g in grant::list(&journal)? {
        if !matches!(
            g.state,
            grant::State::Active | grant::State::Pending | grant::State::Approved
        ) {
            continue;
        }
        match grant::end(app, &host, &g.id, reason).await {
            Ok(_) => ended.push(g.id),
            Err(e) => failed.push(json!({ "grant": g.id, "error": e.message })),
        }
    }
    host.stop().await;
    audit(
        app,
        "box.panic",
        &app.config.box_name.clone().unwrap_or_default(),
        &json!({ "reason": reason, "ended": ended, "failed": failed }),
    )?;
    let outcome = if failed.is_empty() {
        Outcome::Ok
    } else {
        Outcome::Problems
    };
    let text = format!(
        "{} grant(s) ended{}",
        ended.len(),
        if failed.is_empty() {
            String::new()
        } else {
            format!(", {} could not be ended (cy gc retries)", failed.len())
        }
    );
    Ok(Report::with(
        outcome,
        json!({ "ended": ended, "failed": failed }),
        text,
    ))
}
