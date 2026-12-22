//! `cy plugin …` and the commands plugins add to `cy`.
//!
//! Every command returns text or, with `--json`, one JSON object; errors carry a stable code, a
//! message and a hint. Exit codes: 0 ok, 1 error, 2 usage, 3 pending approval, 4 denied.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use clap::Subcommand;
use cylinder_core::Journal;
use cylinder_plugin_host::tree::{file_hash, tree_hash};
use cylinder_plugin_host::{HostOptions, Interpreter, LogFn, interpreter};
use cylinder_plugin_sdk::manifest::{Kind, Lowest, MANIFEST_FILE, Manifest, diff};
use serde_json::{Value, json};

use super::approvals::{self, Approval as Approved};
use super::index;
use super::sources::{self, Fetcher, Hosts, Source, SourceError, Staged};
use super::trust::{
    self, Candidate, OwnerConfig, Pin, TrustError, candidate, open_effects, project_requires,
    stored_manifest,
};
use super::{Session, Stream, guards, kinds, secrets};
use crate::app::App;
use crate::grant::approve::{self, OwnerAnswer};
use crate::grant::{DecidedBy, requester_from_env};
use crate::kernel::prompt::one_line;
use crate::kernel::{Approval, Decision, Kernel, KernelError, Requester, Verdict};
use crate::presence::reason_text;
use crate::state;

/// Exit code: success.
pub const EXIT_OK: u8 = 0;
/// Exit code: an error.
pub const EXIT_ERROR: u8 = 1;
/// Exit code: a usage error.
pub const EXIT_USAGE: u8 = 2;
/// Exit code: pending approval.
pub const EXIT_PENDING: u8 = 3;
/// Exit code: denied.
pub const EXIT_DENIED: u8 = 4;

/// The directories `cy` works in.
#[derive(Debug, Clone)]
pub struct Dirs {
    /// The state directory.
    pub state: PathBuf,
    /// The owner config directory.
    pub config: PathBuf,
}

impl Dirs {
    /// The directories of `app`.
    #[must_use]
    pub fn of(app: &App) -> Self {
        Self {
            state: app.state_dir.clone(),
            config: app.config.dir.clone(),
        }
    }
}

/// `cy plugin …`.
#[derive(Debug, Subcommand)]
pub enum PluginCommand {
    /// Install a plugin: shows its manifest, then pins it (`strong` by default).
    Add {
        /// A directory, `github:owner/repo[/subdir][@tag]`, an https `.tar.gz`/`.tgz`/`.zip`,
        /// `npm:<package>[@version]`, `pypi:<package>[==version]` or an index name
        /// (`[<index>/]<name>[@version]`).
        source: String,
        /// Install even though it carries no signature.
        #[arg(long)]
        unsigned: bool,
        /// Why you approve it, for a `word` verdict.
        #[arg(long, alias = "quote")]
        reason: Option<String>,
    },
    /// Re-pin an installed plugin to a new version, showing what its manifest changes.
    Upgrade {
        /// The installed plugin.
        name: String,
        /// Where the new version comes from (any `add` source); without one, the newest index
        /// entry for the plugin, else its pinned source.
        source: Option<String>,
        /// Accept it without a signature.
        #[arg(long)]
        unsigned: bool,
        /// Why you approve it, for a `word` verdict.
        #[arg(long, alias = "quote")]
        reason: Option<String>,
    },
    /// Stop a plugin from loading (the kill switch). It starts no plugin and does not need its
    /// files. For a plugin that guards requests it is the owner's to confirm (`strong`).
    Disable {
        /// The plugin.
        name: String,
        /// Disable it although its durable effects are open (`strong`).
        #[arg(long)]
        abandon: bool,
        /// Why you approve it, for a `word` verdict.
        #[arg(long, alias = "quote")]
        reason: Option<String>,
    },
    /// Let a disabled plugin load again.
    Enable {
        /// The plugin.
        name: String,
    },
    /// Unpin a plugin and delete its stored copy.
    Remove {
        /// The plugin.
        name: String,
        /// Remove it although its durable effects are open (`strong`).
        #[arg(long)]
        abandon: bool,
        /// Why you approve it, for a `word` verdict.
        #[arg(long, alias = "quote")]
        reason: Option<String>,
    },
    /// List installed plugins.
    List,
    /// Show an installed plugin's pin and manifest.
    Show {
        /// The plugin.
        name: String,
    },
    /// Install every pinned plugin of the owner config on this machine, verified against its
    /// pin; pins this machine has not approved need one install decision.
    Sync {
        /// Why you approve the new pins, for a `word` verdict.
        #[arg(long, alias = "quote")]
        reason: Option<String>,
    },
    /// Manage plugin indexes.
    Index {
        #[command(subcommand)]
        command: IndexCommand,
    },
    /// Search the indexes' plugins by name or description.
    Search {
        /// What to look for (every plugin when absent).
        term: Option<String>,
    },
    /// Print the plugin protocol's JSON Schema.
    Schema,
    /// Print a plugin directory's tree hash (what a publisher signs).
    Hash {
        /// The plugin directory.
        path: PathBuf,
    },
    /// Check installed plugins and what the current project requests.
    Doctor,
}

/// `cy plugin index …`.
#[derive(Debug, Subcommand)]
pub enum IndexCommand {
    /// Record an index: a directory, `github:` repository or archive with `cylinder-index.toml`.
    Add {
        /// The index's name.
        name: String,
        /// Where it is.
        source: String,
    },
    /// Forget an index.
    Remove {
        /// The index's name.
        name: String,
    },
    /// List the indexes.
    List,
}

/// A structured error.
#[derive(Debug, Clone)]
pub struct CyError {
    /// A stable code.
    pub code: String,
    /// What went wrong.
    pub message: String,
    /// What to do.
    pub hint: Option<String>,
    /// The exit code.
    pub exit: u8,
    /// Output shown before the error (such as the manifest of a pending install).
    pub detail: Option<Box<Report>>,
}

impl CyError {
    fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            hint: None,
            exit: EXIT_ERROR,
            detail: None,
        }
    }

    fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    fn exit(mut self, exit: u8) -> Self {
        self.exit = exit;
        self
    }

    fn detail(mut self, detail: Report) -> Self {
        self.detail = Some(Box::new(detail));
        self
    }
}

impl From<SourceError> for CyError {
    fn from(e: SourceError) -> Self {
        Self::new("plugin-source", e.0)
    }
}

impl From<crate::output::CyError> for CyError {
    fn from(e: crate::output::CyError) -> Self {
        Self {
            code: e.code.to_owned(),
            message: e.message,
            hint: e.hint,
            exit: e.exit,
            detail: None,
        }
    }
}

impl From<TrustError> for CyError {
    fn from(e: TrustError) -> Self {
        let mut out = Self::new(e.code(), e.to_string());
        out.hint = e.hint();
        out
    }
}

/// A command's output: text, and the same as JSON.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Lines of text.
    pub text: Vec<String>,
    /// The JSON form.
    pub json: serde_json::Map<String, Value>,
}

impl Report {
    fn line(&mut self, line: impl Into<String>) {
        self.text.push(line.into());
    }

    fn set(&mut self, key: &str, value: Value) {
        self.json.insert(key.to_owned(), value);
    }
}

fn print_report(report: &Report, json: bool) {
    if json {
        println!("{}", Value::Object(report.json.clone()));
    } else {
        for line in &report.text {
            println!("{line}");
        }
    }
}

fn print_error(e: &CyError, json: bool) {
    if json {
        let mut out = e
            .detail
            .as_ref()
            .map(|d| d.json.clone())
            .unwrap_or_default();
        out.insert(
            "error".to_owned(),
            json!({ "code": e.code, "message": e.message, "hint": e.hint }),
        );
        println!("{}", Value::Object(out));
    } else {
        if let Some(detail) = &e.detail {
            print_report(detail, false);
        }
        eprintln!("error: {}", e.message);
        if let Some(hint) = &e.hint {
            eprintln!("hint: {hint}");
        }
    }
}

/// Runs `cy plugin <command>`; returns the exit code.
pub async fn run(command: PluginCommand, app: &App, json: bool) -> u8 {
    match dispatch(command, app, &Dirs::of(app)).await {
        Ok(Some(report)) => {
            print_report(&report, json);
            EXIT_OK
        }
        Ok(None) => EXIT_OK,
        Err(e) => {
            print_error(&e, json);
            e.exit
        }
    }
}

struct Env<'a> {
    app: &'a App,
    config: OwnerConfig,
    kernel: Kernel,
    journal: Arc<Journal>,
}

/// The owner config, the journal, and the kernel for whoever runs this command.
fn env<'a>(app: &'a App, dirs: &Dirs) -> Result<Env<'a>, CyError> {
    let config = OwnerConfig::load(&dirs.config)?;
    let kernel = app.config.owner.kernel(requester_from_env().0);
    let journal = state::open(&dirs.state).map_err(|e| CyError::new("io", e))?;
    Ok(Env {
        app,
        config,
        kernel,
        journal,
    })
}

/// Opens a session with every enabled installed plugin; plugin logs are collected in `logs`.
///
/// # Errors
///
/// The state cannot be opened.
pub async fn session(
    dirs: &Dirs,
    config: &OwnerConfig,
    journal: Arc<Journal>,
    logs: Option<Arc<Mutex<Vec<String>>>>,
    options: HostOptions,
) -> Result<(Session, Vec<(String, String)>), CyError> {
    let approved = approvals::all(journal.store())?;
    let (plugins, problems) = trust::installed(&dirs.state, config, &approved);
    let log: Option<LogFn> = logs.map(|logs| {
        let f: LogFn = Arc::new(move |plugin: &str, line: &str| {
            logs.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(format!("[{plugin}] {line}"));
        });
        f
    });
    let secrets = secrets::reader(&dirs.config, &dirs.state);
    let session = Session::open(journal, plugins, options, log, Some(secrets))
        .await
        .map_err(|e| CyError::new("io", e))?;
    Ok((session, problems))
}

/// Something `cy plugin` does that has to be decided.
struct Act {
    /// The capability it is decided as.
    capability: String,
    /// For messages: "installing plugin `x`".
    what: String,
    /// For the owner's prompt, after "cy is trying to".
    prompt: String,
}

/// Who approved an [`Act`], for the audit log.
struct Granted {
    verdict: Verdict,
    by: DecidedBy,
    factor: Option<String>,
    reason: Option<String>,
}

impl Granted {
    /// `data` with who decided.
    fn audit(&self, mut data: Value) -> Value {
        data["verdict"] = json!(self.verdict);
        data["decided_by"] = json!(self.by);
        data["factor"] = json!(self.factor);
        data["reason"] = json!(self.reason);
        data
    }
}

/// Checks the approval `decision` about `act` needs. `strong` is confirmed by the owner here, unless
/// a job runs this or a reason was given: that is an orchestrator's approval in its own name, which
/// `strong` does not take.
fn check(
    env: &Env,
    decision: &Decision,
    act: &Act,
    reason: Option<String>,
) -> Result<Granted, CyError> {
    let what = &act.what;
    let orchestrator = requester_from_env().0 == Requester::Orchestrator;
    let gave_reason = reason.is_some();
    let approval = Approval {
        factor: None,
        reason: reason.filter(|_| orchestrator),
    };
    let pending = |needs: &str| {
        CyError::new("approval-pending", format!("{what} needs {needs}")).exit(EXIT_PENDING)
    };
    match Kernel::check_approval(decision.verdict, &approval) {
        Ok(()) => Ok(Granted {
            verdict: decision.verdict,
            by: if decision.verdict == Verdict::Auto {
                DecidedBy::Policy
            } else {
                DecidedBy::Orchestrator
            },
            factor: None,
            reason: approval.reason,
        }),
        Err(KernelError::Denied) => Err(CyError::new(
            "denied",
            format!(
                "{what} is denied{}",
                decision
                    .reason
                    .as_ref()
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default()
            ),
        )
        .exit(EXIT_DENIED)),
        Err(KernelError::MissingReason) => {
            Err(pending("an orchestrator's approval (`word`)")
                .hint("say why with `--reason \"...\"`"))
        }
        Err(KernelError::MissingFactor) => {
            let strong = || pending("the owner's `strong` approval");
            if !orchestrator {
                return Err(strong().hint("a job cannot ask the owner for this"));
            }
            if gave_reason {
                return Err(strong().hint(
                    "a reason does not approve it: the owner runs it without `--reason` and confirms",
                ));
            }
            match approve::owner_factor(env.app, &act.prompt)? {
                OwnerAnswer::Factor(factor) => Ok(Granted {
                    verdict: decision.verdict,
                    by: if factor.factor == approve::PRESENCE_FACTOR {
                        DecidedBy::LocalPresence
                    } else {
                        DecidedBy::LocalPassphrase
                    },
                    factor: Some(factor.factor),
                    reason: None,
                }),
                answer => {
                    crate::approval::waiting(env.app, what, Some(&act.capability));
                    Err(strong().hint(format!(
                        "{}, or set `{}` in {}",
                        answer.hint(
                            "the owner runs it at a terminal and confirms with the owner passphrase \
                             (`cy passphrase set` once)"
                        ),
                        act.capability,
                        env.app.config.dir.join(trust::POLICY_FILE).display()
                    )))
                }
            }
        }
    }
}

/// Decides `act` by the rules and checks the approval that needs. No plugin is asked.
fn approve(env: &Env, act: &Act, reason: Option<String>) -> Result<Granted, CyError> {
    check(env, &env.kernel.decide(&act.capability), act, reason)
}

/// Turning off the plugin `name`, which has a guard; `how` is "disabling" or "removing".
fn guard_off(name: &str, how: &str) -> Act {
    Act {
        capability: format!("cylinder:plugins/{name}#disable"),
        what: format!("{how} plugin `{name}`, which guards every request on this box,"),
        prompt: format!(
            "turn off the plugin {name}, so that it no longer guards the requests on this box"
        ),
    }
}

fn install(name: &str, version: &str, verb: &str, doing: &str) -> Act {
    Act {
        capability: install_capability(name),
        what: format!("{doing} plugin `{name}`"),
        prompt: format!("{verb} the plugin {name} {}", reason_text(version, 40)),
    }
}

fn fetcher(config: &OwnerConfig) -> Result<Fetcher, CyError> {
    Ok(Fetcher::new(Hosts::from_table(config.sources().as_ref())?)?)
}

/// Fetches `source` (resolving an index name) and checks the plugin in it. The staging copy
/// lives as long as the returned [`Staged`].
async fn obtain(
    env: &Env<'_>,
    fetcher: &Fetcher,
    source: &str,
    unsigned: bool,
) -> Result<(Staged, Candidate), CyError> {
    let (source, expected) = match Source::parse(source)? {
        Source::Index {
            index,
            name,
            version,
        } => {
            let indexes = index::load_all(fetcher, &env.config).await?;
            let found = index::resolve(&indexes, index.as_deref(), &name, version.as_deref())?;
            (
                Source::parse(&found.version.source)?,
                Some(found.version.hash),
            )
        }
        other => (other, None),
    };
    let staged = fetcher.fetch(&source).await?;
    let root = sources::plugin_root(&staged, &source)?;
    let mut cand = candidate(&root, &env.config.publishers(), unsigned)?;
    trust::check_manifest(&cand.manifest)?;
    if let Some(expected) = expected
        && cand.hash != expected
    {
        return Err(TrustError::HashMismatch {
            name: cand.manifest.name,
            expected,
            found: cand.hash,
        }
        .into());
    }
    cand.source = source.to_string();
    cand.resolved.clone_from(&staged.resolved);
    Ok((staged, cand))
}

/// The interpreter a process plugin's command runs under on this machine.
async fn interpreter_of(manifest: &Manifest) -> Result<Option<Interpreter>, CyError> {
    if manifest.kind == Kind::Script {
        return Ok(None);
    }
    let path = std::env::var_os("PATH");
    interpreter::resolve(&manifest.command, path.as_deref())
        .await
        .map_err(|e| {
            CyError::new(
                "plugin-interpreter",
                format!(
                    "plugin `{}` runs `{}`: {e}",
                    manifest.name,
                    manifest.command.first().map_or("", String::as_str)
                ),
            )
        })
}

fn interpreter_text(i: Option<&Interpreter>) -> String {
    i.map_or_else(
        || "none (runs from the plugin)".to_owned(),
        |i| {
            format!(
                "{}{}",
                i.path.display(),
                i.version
                    .as_deref()
                    .map(|v| format!(" ({v})"))
                    .unwrap_or_default()
            )
        },
    )
}

fn source_report(report: &mut Report, cand: &Candidate, interp: Option<&Interpreter>) {
    report.line(format!("source: {}", cand.source));
    if let Some(r) = &cand.resolved {
        report.line(format!("resolved: {r}"));
    }
    report.line(format!("hash: {}", cand.hash));
    report.line(format!("interpreter: {}", interpreter_text(interp)));
    report.set("source", json!(cand.source));
    report.set("resolved", json!(cand.resolved));
    report.set("interpreter", json!(interp));
}

fn manifest_report(report: &mut Report, m: &Manifest) {
    // The author wrote it, so it is one line each and cannot steer the terminal.
    for (key, value) in m.summary() {
        report.line(format!("{key}: {}", one_line(&value)));
    }
    report.set("manifest", serde_json::to_value(m).unwrap_or(Value::Null));
}

/// The rules that would decide the kinds of `m` as the plugin has them, as text for the owner. None of
/// it is applied: without a rule each of them is the owner's to decide.
fn suggested_rules(report: &mut Report, m: &Manifest) {
    let mut text = String::new();
    for (kind, p) in &m.providers {
        for (access, a) in &p.access {
            let _ = write!(
                text,
                "[[rule]]\ncapability = \"{kind}:*#{access}\"\nverdict = \"{}\"\n",
                a.lowest.map_or("strong", Lowest::as_str)
            );
        }
    }
    if text.is_empty() {
        return;
    }
    report.line(
        "every request for its kinds is the owner's to decide, unless a rule of yours says else; \
         nothing was added. For your policy.toml:",
    );
    report.line(text.trim_end());
    report.set("suggested_rules", json!(text));
}

/// Expires the requests that were made for another version of the plugin than the tree `hash`, and
/// says how many grants that touches.
fn plugin_changed(
    env: &Env,
    report: &mut Report,
    name: &str,
    hash: Option<&str>,
) -> Result<(), CyError> {
    let (expired, active) =
        crate::grant::plugin_changed(&env.journal, name, hash, env.app.clock.now_ms())
            .map_err(|e| CyError::new("io", e.message))?;
    if !expired.is_empty() {
        report.line(format!(
            "{} waiting request(s) with its kinds expired; whoever asked has to ask again",
            expired.len()
        ));
    }
    if !active.is_empty() {
        report.line(format!(
            "{} active grant(s) hold its kinds: their next `cy run` is refused until they are asked \
             for again",
            active.len()
        ));
    }
    if hash.is_none() || !expired.is_empty() || !active.is_empty() {
        report.set("expired_requests", json!(expired));
        report.set("affected_grants", json!(active));
    }
    Ok(())
}

/// What the checks of one manifest cannot see: another installed plugin has one of its kinds.
fn check_kinds(dirs: &Dirs, config: &OwnerConfig, manifest: &Manifest) -> Result<(), TrustError> {
    match kinds::claimed(&dirs.state, config, manifest) {
        None => Ok(()),
        Some(why) => Err(TrustError::KindTaken {
            name: manifest.name.clone(),
            why,
        }),
    }
}

fn install_capability(name: &str) -> String {
    format!("cylinder:plugins/{name}#install")
}

fn abandon_capability(name: &str) -> String {
    format!("cylinder:plugins/{name}#abandon")
}

#[expect(clippy::too_many_lines, reason = "one match over every plugin command")]
async fn dispatch(
    command: PluginCommand,
    app: &App,
    dirs: &Dirs,
) -> Result<Option<Report>, CyError> {
    match command {
        PluginCommand::Schema => {
            println!(
                "{}",
                serde_json::to_string_pretty(&cylinder_plugin_sdk::schema::schema())
                    .unwrap_or_default()
            );
            Ok(None)
        }
        PluginCommand::Hash { path } => {
            let hash = tree_hash(&path).map_err(|e| CyError::new("io", e.to_string()))?;
            println!("{hash}");
            Ok(None)
        }
        PluginCommand::Add {
            source,
            unsigned,
            reason,
            ..
        } => {
            let mut env = env(app, dirs)?;
            let fetcher = fetcher(&env.config)?;
            let (_staged, cand) = obtain(&env, &fetcher, &source, unsigned).await?;
            let mut report = Report::default();
            manifest_report(&mut report, &cand.manifest);
            let name = cand.manifest.name.clone();
            if env.config.pin(&name).is_some() {
                return Err(CyError::from(TrustError::AlreadyInstalled(name)).detail(report));
            }
            check_kinds(dirs, &env.config, &cand.manifest)
                .map_err(|e| CyError::from(e).detail(report.clone()))?;
            let interp = interpreter_of(&cand.manifest)
                .await
                .map_err(|e| e.detail(report.clone()))?;
            source_report(&mut report, &cand, interp.as_ref());
            let act = install(&name, &cand.manifest.version, "install", "installing");
            let verdict = approve(&env, &act, reason)
                .map_err(|e| e.detail(report.clone()))?
                .verdict;
            let pin = trust::pin(
                &dirs.state,
                &mut env.config,
                &env.journal,
                &cand,
                "plugin.install",
                &verdict.to_string(),
                interp.as_ref(),
            )?;
            report.line(format!(
                "installed {} {} ({}, {}, approved as {verdict})",
                pin.name,
                pin.version,
                pin.hash,
                signed_text(&cand)
            ));
            if pin.guard {
                report.line(format!(
                    "from now on it is asked about every new request; the owner turns it off with \
                     `{}`",
                    guards::turn_off(&name)
                ));
            }
            suggested_rules(&mut report, &cand.manifest);
            report.set("pin", serde_json::to_value(&pin).unwrap_or(Value::Null));
            Ok(Some(report))
        }
        PluginCommand::Upgrade {
            name,
            source,
            unsigned,
            reason,
            ..
        } => {
            let mut env = env(app, dirs)?;
            let old = env
                .config
                .pin(&name)
                .ok_or_else(|| TrustError::NotInstalled(name.clone()))?;
            let fetcher = fetcher(&env.config)?;
            let source = match source {
                Some(s) => s,
                None => upgrade_source(&env, &fetcher, &old).await?,
            };
            let (_staged, cand) = obtain(&env, &fetcher, &source, unsigned).await?;
            if cand.manifest.name != name {
                return Err(CyError::new(
                    "plugin-invalid",
                    format!(
                        "the new manifest is named `{}`, not `{name}`",
                        cand.manifest.name
                    ),
                ));
            }
            check_kinds(dirs, &env.config, &cand.manifest)?;
            let left = cand.manifest.kinds();
            let dropped: Vec<String> = effects_by_name(&env, &name)?
                .into_iter()
                .filter(|(kind, _)| !left.contains_key(kind))
                .map(|(kind, n)| format!("{kind} ({n} open)"))
                .collect();
            if !dropped.is_empty() {
                return Err(TrustError::KindDropped {
                    name,
                    kinds: dropped.join(", "),
                }
                .into());
            }
            let mut report = Report::default();
            let changes = match stored_manifest(&dirs.state, &old) {
                Ok((old_manifest, _)) => diff(&old_manifest, &cand.manifest),
                Err(e) => {
                    report.line(format!("note: {e}"));
                    Vec::new()
                }
            };
            report.line(format!(
                "upgrade {name}: {} -> {}",
                old.version, cand.manifest.version
            ));
            if changes.is_empty() {
                report.line("manifest: unchanged");
            }
            for c in &changes {
                report.line(format!(
                    "  {} {}: {}",
                    c.change,
                    c.field,
                    one_line(&c.value)
                ));
            }
            report.set(
                "changes",
                serde_json::to_value(&changes).unwrap_or(Value::Null),
            );
            let interp = interpreter_of(&cand.manifest)
                .await
                .map_err(|e| e.detail(report.clone()))?;
            source_report(&mut report, &cand, interp.as_ref());
            let mut act = install(&name, &cand.manifest.version, "upgrade", "upgrading");
            let mut decision = env.kernel.decide(&act.capability);
            if old.guard && cand.manifest.guard.is_none() {
                // A version without the guard turns it off just as well.
                act = guard_off(&name, "upgrading away the guard of");
                decision = decision.stricter(env.kernel.decide(&act.capability));
            }
            let verdict = check(&env, &decision, &act, reason)
                .map_err(|e| e.detail(report.clone()))?
                .verdict;
            let pin = trust::pin(
                &dirs.state,
                &mut env.config,
                &env.journal,
                &cand,
                "plugin.upgrade",
                &verdict.to_string(),
                interp.as_ref(),
            )?;
            report.line(format!(
                "pinned {} {} ({})",
                pin.name, pin.version, pin.hash
            ));
            plugin_changed(&env, &mut report, &name, Some(&pin.hash))?;
            report.set("pin", serde_json::to_value(&pin).unwrap_or(Value::Null));
            Ok(Some(report))
        }
        PluginCommand::Disable {
            name,
            abandon,
            reason,
            ..
        } => disable(app, dirs, &name, abandon, reason).map(Some),
        PluginCommand::Remove {
            name,
            abandon,
            reason,
            ..
        } => {
            let mut env = env(app, dirs)?;
            let pin = check_effects(dirs, &env, &name, abandon, reason.clone(), "removing")?;
            let mut data = json!({ "abandon": abandon, "guard": pin.guard });
            if pin.guard {
                data = approve(&env, &guard_off(&name, "removing"), reason)?.audit(data);
            }
            approvals::forget(&env.journal, &name, "plugin.remove", &data)?;
            env.config.remove(&name);
            env.config.save()?;
            if is_unused(&env.config, &pin.hash) {
                trust::delete_stored(&dirs.state, &pin.hash);
            }
            let mut report = Report::default();
            report.line(format!("removed {name}"));
            plugin_changed(&env, &mut report, &name, None)?;
            report.set("removed", json!(name));
            Ok(Some(report))
        }
        PluginCommand::Enable { name, .. } => {
            let mut env = env(app, dirs)?;
            let pin = env
                .config
                .pin(&name)
                .ok_or_else(|| TrustError::NotInstalled(name.clone()))?;
            let manifest = stored_manifest(&dirs.state, &pin)?.0;
            trust::check_manifest(&manifest)?;
            check_kinds(dirs, &env.config, &manifest)?;
            trust::audit(&env.journal, "plugin.enable", &name, &json!({}))?;
            env.config.enable(&name);
            env.config.save()?;
            let mut report = Report::default();
            report.line(format!("enabled {name}"));
            report.set("enabled", json!(name));
            Ok(Some(report))
        }
        PluginCommand::List => {
            let env = env(app, dirs)?;
            let mut report = Report::default();
            let pins = env.config.pins();
            if pins.is_empty() {
                report.line("no plugins installed");
            }
            for pin in pins.values() {
                report.line(format!(
                    "{} {} {} {}{}{}",
                    pin.name,
                    pin.version,
                    if pin.enabled { "enabled" } else { "disabled" },
                    if pin.signed { "signed" } else { "unsigned" },
                    pin.publisher
                        .as_deref()
                        .map(|p| format!(" by {p}"))
                        .unwrap_or_default(),
                    if pin.guard { ", guards requests" } else { "" }
                ));
            }
            report.set(
                "plugins",
                serde_json::to_value(pins.values().collect::<Vec<_>>()).unwrap_or(Value::Null),
            );
            Ok(Some(report))
        }
        PluginCommand::Show { name, .. } => {
            let env = env(app, dirs)?;
            let pin = env
                .config
                .pin(&name)
                .ok_or_else(|| TrustError::NotInstalled(name.clone()))?;
            let mut report = Report::default();
            report.line(format!("source: {}", pin.source));
            if let Some(resolved) = &pin.resolved {
                report.line(format!("resolved: {resolved}"));
            }
            report.line(format!("hash: {}", pin.hash));
            report.line(format!(
                "status: {}",
                if pin.enabled { "enabled" } else { "disabled" }
            ));
            report.set("pin", serde_json::to_value(&pin).unwrap_or(Value::Null));
            let (manifest, _) = stored_manifest(&dirs.state, &pin)?;
            manifest_report(&mut report, &manifest);
            Ok(Some(report))
        }
        PluginCommand::Doctor => doctor(app, dirs).await,
        PluginCommand::Sync { reason, .. } => sync(app, dirs, reason).await,
        PluginCommand::Index { command } => index_command(app, dirs, command).await,
        PluginCommand::Search { term, .. } => {
            let env = env(app, dirs)?;
            let fetcher = fetcher(&env.config)?;
            let indexes = index::load_all(&fetcher, &env.config).await?;
            let found = index::search(&indexes, term.as_deref());
            let mut report = Report::default();
            if indexes.is_empty() {
                report.line("no indexes; add one with `cy plugin index add <name> <source>`");
            } else if found.is_empty() {
                report.line("no plugins found");
            }
            for f in &found {
                report.line(format!(
                    "{} {} ({}){}",
                    f.name,
                    f.version.version,
                    f.index,
                    if f.description.is_empty() {
                        String::new()
                    } else {
                        format!(" - {}", f.description)
                    }
                ));
            }
            report.set("plugins", json!(found));
            Ok(Some(report))
        }
    }
}

/// Where `cy plugin upgrade <name>` without a source takes the new version from: the one index
/// listing the plugin, else its pinned source.
async fn upgrade_source(env: &Env<'_>, fetcher: &Fetcher, old: &Pin) -> Result<String, CyError> {
    let indexes = index::load_all(fetcher, &env.config).await?;
    let listing: Vec<&index::Index> = indexes
        .iter()
        .filter(|i| i.file.plugins.contains_key(&old.name))
        .collect();
    match listing.as_slice() {
        [] => Ok(old.source.clone()),
        [one] => Ok(format!("{}/{}", one.name, old.name)),
        _ => Err(CyError::new(
            "plugin-source",
            format!(
                "several indexes list `{}`; give the source to upgrade from",
                old.name
            ),
        )),
    }
}

async fn index_command(
    app: &App,
    dirs: &Dirs,
    command: IndexCommand,
) -> Result<Option<Report>, CyError> {
    let mut env = env(app, dirs)?;
    let mut report = Report::default();
    match command {
        IndexCommand::Add { name, source, .. } => {
            if !cylinder_plugin_sdk::manifest::is_plugin_name(&name) {
                return Err(CyError::new(
                    "usage",
                    format!("index name `{name}` must be [a-z0-9-]+"),
                )
                .exit(EXIT_USAGE));
            }
            let fetcher = fetcher(&env.config)?;
            let loaded = index::load(&fetcher, &name, &source).await?;
            trust::audit(
                &env.journal,
                "plugin.index.add",
                &name,
                &json!({ "source": source }),
            )?;
            env.config.set_index(&name, &source)?;
            env.config.save()?;
            report.line(format!(
                "added index {name} ({source}, {} plugin(s))",
                loaded.file.plugins.len()
            ));
            report.set("index", json!({ "name": name, "source": source }));
        }
        IndexCommand::Remove { name, .. } => {
            if !env.config.indexes().contains_key(&name) {
                return Err(CyError::new(
                    "plugin-index-unknown",
                    format!("there is no index `{name}`"),
                ));
            }
            trust::audit(&env.journal, "plugin.index.remove", &name, &json!({}))?;
            env.config.remove_index(&name);
            env.config.save()?;
            report.line(format!("removed index {name}"));
            report.set("removed", json!(name));
        }
        IndexCommand::List => {
            let indexes = env.config.indexes();
            if indexes.is_empty() {
                report.line("no indexes");
            }
            for (name, source) in &indexes {
                report.line(format!("{name} {source}"));
            }
            report.set(
                "indexes",
                json!(
                    indexes
                        .iter()
                        .map(|(n, s)| json!({ "name": n, "source": s }))
                        .collect::<Vec<_>>()
                ),
            );
        }
    }
    Ok(Some(report))
}

/// A pin checked for `sync`: its tree is in the store (`root` is `None`) or freshly fetched into
/// `root`, and it matches the pin.
struct SyncItem {
    pin: Pin,
    _staged: Option<Staged>,
    root: Option<PathBuf>,
    interpreter: Option<Interpreter>,
}

/// Fetches (unless stored) and verifies `pin` against its tree hash, manifest hash and
/// signature.
async fn verify_pin(
    dirs: &Dirs,
    fetcher: &Fetcher,
    publishers: &BTreeMap<String, String>,
    pin: Pin,
) -> Result<SyncItem, CyError> {
    let stored = trust::stored(&dirs.state, &pin.hash);
    let present =
        stored.join(MANIFEST_FILE).is_file() && tree_hash(&stored).is_ok_and(|h| h == pin.hash);
    let (staged, root) = if present {
        (None, None)
    } else {
        let source = Source::parse(&pin.source)?;
        let staged = match &pin.resolved {
            Some(resolved) => fetcher.fetch_resolved(resolved, &source).await?,
            None => fetcher.fetch(&source).await?,
        };
        let root = sources::plugin_root(&staged, &source)?;
        let found = tree_hash(&root).map_err(|e| CyError::new("io", e.to_string()))?;
        if found != pin.hash {
            return Err(TrustError::HashMismatch {
                name: pin.name.clone(),
                expected: pin.hash.clone(),
                found,
            }
            .into());
        }
        (Some(staged), Some(root))
    };
    let dir = root.clone().unwrap_or(stored);
    let manifest_hash =
        file_hash(&dir.join(MANIFEST_FILE)).map_err(|e| CyError::new("io", e.to_string()))?;
    if manifest_hash != pin.manifest {
        return Err(TrustError::Invalid(format!(
            "plugin `{}`: its manifest is {manifest_hash}, but {} is pinned",
            pin.name, pin.manifest
        ))
        .into());
    }
    let manifest = Manifest::read(&dir).map_err(|e| TrustError::Invalid(e.to_string()))?;
    if manifest.name != pin.name {
        return Err(TrustError::Invalid(format!(
            "plugin `{}`: the fetched manifest is named `{}`",
            pin.name, manifest.name
        ))
        .into());
    }
    trust::check_manifest(&manifest)?;
    if manifest.guard.is_some() && !pin.guard {
        return Err(TrustError::Invalid(format!(
            "plugin `{}` guards requests, but its pin does not say `guard = true`",
            pin.name
        ))
        .into());
    }
    if pin.signed {
        let publisher = trust::verify_signature(&pin.name, &dir, &pin.hash, publishers)?;
        if publisher != pin.publisher {
            return Err(TrustError::BadSignature {
                name: pin.name.clone(),
                reason: format!(
                    "pinned as signed by {}, found {}",
                    pin.publisher.as_deref().unwrap_or("?"),
                    publisher.as_deref().unwrap_or("no signature")
                ),
            }
            .into());
        }
    }
    let interpreter = interpreter_of(&manifest).await?;
    Ok(SyncItem {
        pin,
        _staged: staged,
        root,
        interpreter,
    })
}

/// `cy plugin sync`: installs every pin of the owner config on this machine.
#[expect(
    clippy::too_many_lines,
    reason = "one linear flow over every pin, with one report at the end"
)]
async fn sync(app: &App, dirs: &Dirs, reason: Option<String>) -> Result<Option<Report>, CyError> {
    let env = env(app, dirs)?;
    let fetcher = fetcher(&env.config)?;
    let publishers = env.config.publishers();
    let approved = approvals::all(env.journal.store())?;
    let mut report = Report::default();
    let mut results = Vec::new();
    let mut needs = Vec::new();
    let mut exit = 0u8;
    let note = |exit: &mut u8, code: u8| {
        // The worst outcome decides: failed (1) over denied (4) over pending (3).
        let rank = |c: u8| match c {
            EXIT_ERROR => 3,
            EXIT_DENIED => 2,
            EXIT_PENDING => 1,
            _ => 0,
        };
        if rank(code) > rank(*exit) {
            *exit = code;
        }
    };
    for pin in env.config.pins().into_values() {
        let name = pin.name.clone();
        match verify_pin(dirs, &fetcher, &publishers, pin).await {
            Err(e) => {
                note(&mut exit, EXIT_ERROR);
                results.push((name, "failed".to_owned(), e.message));
            }
            Ok(item) => {
                let here = approved.get(&item.pin.name).is_some_and(|a: &Approved| {
                    a.hash == item.pin.hash && a.interpreter == item.interpreter
                });
                if !here {
                    needs.push(item);
                    continue;
                }
                let status = match &item.root {
                    None => "present",
                    Some(root) => {
                        trust::copy_into_store(&dirs.state, root)?;
                        "installed"
                    }
                };
                results.push((name, status.to_owned(), "approved earlier".to_owned()));
            }
        }
    }
    if !needs.is_empty() {
        let mut approve_now = Vec::new();
        for item in needs {
            let decision = env.kernel.decide(&install_capability(&item.pin.name));
            if decision.verdict == Verdict::Deny {
                note(&mut exit, EXIT_DENIED);
                let reason = decision.reason.unwrap_or_else(|| "denied".to_owned());
                results.push((item.pin.name.clone(), "denied".to_owned(), reason));
            } else {
                approve_now.push((item, decision));
            }
        }
        let strictest = approve_now
            .iter()
            .map(|(_, d)| d)
            .max_by_key(|d| d.verdict)
            .cloned();
        if let Some(decision) = strictest {
            let names: Vec<&str> = approve_now
                .iter()
                .map(|(i, _)| i.pin.name.as_str())
                .collect();
            let names = names.join(", ");
            let act = Act {
                capability: install_capability(&approve_now[0].0.pin.name),
                what: format!("installing plugin(s) {names}"),
                prompt: format!("install the plugins {}", reason_text(&names, 200)),
            };
            match check(&env, &decision, &act, reason) {
                Ok(Granted { verdict, .. }) => {
                    for (item, _) in &approve_now {
                        if let Some(root) = &item.root {
                            trust::copy_into_store(&dirs.state, root)?;
                        }
                        approvals::record(
                            &env.journal,
                            &approvals::approval(
                                &item.pin.name,
                                &item.pin.hash,
                                item.interpreter.clone(),
                                &verdict.to_string(),
                            ),
                            "plugin.sync",
                            &json!({
                                "version": item.pin.version,
                                "hash": item.pin.hash,
                                "source": item.pin.source,
                                "interpreter": item.interpreter,
                                "verdict": verdict.to_string(),
                            }),
                        )?;
                        plugin_changed(&env, &mut report, &item.pin.name, Some(&item.pin.hash))?;
                        results.push((
                            item.pin.name.clone(),
                            "installed".to_owned(),
                            format!("approved as {verdict}"),
                        ));
                    }
                }
                Err(e) => {
                    note(&mut exit, e.exit);
                    if let Some(hint) = &e.hint {
                        report.line(format!("hint: {hint}"));
                    }
                    for (item, _) in &approve_now {
                        results.push((
                            item.pin.name.clone(),
                            "needs approval".to_owned(),
                            e.message.clone(),
                        ));
                    }
                }
            }
        }
    }
    results.sort();
    if results.is_empty() {
        report.line("no plugins pinned");
    }
    for (name, status, detail) in &results {
        report.line(format!("{name}: {status} ({detail})"));
    }
    report.set(
        "plugins",
        json!(
            results
                .iter()
                .map(|(n, s, d)| json!({ "name": n, "status": s, "detail": d }))
                .collect::<Vec<_>>()
        ),
    );
    if exit == 0 {
        Ok(Some(report))
    } else {
        let code = match exit {
            EXIT_PENDING => "approval-pending",
            EXIT_DENIED => "denied",
            _ => "plugin-sync-failed",
        };
        Err(CyError::new(code, "not every pinned plugin was installed")
            .exit(exit)
            .detail(report))
    }
}

fn signed_text(c: &Candidate) -> String {
    c.publisher
        .as_deref()
        .map_or_else(|| "unsigned".to_owned(), |p| format!("signed by {p}"))
}

async fn doctor(app: &App, dirs: &Dirs) -> Result<Option<Report>, CyError> {
    let env = env(app, dirs)?;
    let approved = approvals::all(env.journal.store())?;
    let mut report = Report::default();
    let mut plugins = Vec::new();
    let mut healthy = true;
    let mut gives = false;
    for pin in env.config.pins().values() {
        let status = match plugin_status(dirs, pin, approved.get(&pin.name)).await {
            Ok(()) => "ok".to_owned(),
            Err(problem) => {
                healthy = false;
                format!("problem: {problem}")
            }
        };
        gives |= pin.enabled
            && stored_manifest(&dirs.state, pin)
                .is_ok_and(|(m, _)| m.guard.is_some() || !m.providers.is_empty());
        report.line(format!(
            "plugin {} {} ({}): {status}",
            pin.name,
            pin.version,
            if pin.enabled { "enabled" } else { "disabled" }
        ));
        if pin.guard && pin.enabled && status != "ok" {
            report.line(format!(
                "  it guards requests, so every new one is refused until it works or the owner runs\n  \
                 {}",
                guards::turn_off(&pin.name)
            ));
        }
        plugins.push(json!({ "name": pin.name, "enabled": pin.enabled, "status": status }));
    }
    report.set("plugins", json!(plugins));
    let warnings: Vec<&str> = (gives && !app.is_privileged())
        .then_some(kinds::ADVISORY)
        .into_iter()
        .collect();
    for w in &warnings {
        report.line(format!("warning: {w}"));
    }
    report.set("warnings", json!(warnings));
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut missing = Vec::new();
    if let Some((file, requires)) = project_requires(&cwd) {
        let pins = env.config.pins();
        for name in requires {
            if !pins.contains_key(&name) {
                report.line(format!(
                    "this project ({}) wants plugin {name} - install it with `cy plugin add \
                     <source>`",
                    file.display()
                ));
                missing.push(name);
            }
        }
    }
    report.set("project_requires_missing", json!(missing));
    report.set("healthy", json!(healthy));
    report.line(if healthy { "ok" } else { "problems found" });
    if healthy {
        Ok(Some(report))
    } else {
        Err(CyError::new("plugin-problems", "installed plugins have problems").detail(report))
    }
}

/// What keeps `pin` from running here: its stored tree, its approval or its interpreter.
async fn plugin_status(dirs: &Dirs, pin: &Pin, approval: Option<&Approved>) -> Result<(), String> {
    let (manifest, dir) = stored_manifest(&dirs.state, pin).map_err(|e| e.to_string())?;
    trust::check_manifest(&manifest).map_err(|e| e.to_string())?;
    match tree_hash(&dir) {
        Ok(h) if h == pin.hash => {}
        Ok(h) => {
            return Err(format!(
                "stored tree is {h}, pinned {}; it will not run",
                pin.hash
            ));
        }
        Err(e) => return Err(e.to_string()),
    }
    if let Some(problem) = trust::unapproved(pin, approval) {
        return Err(problem);
    }
    if let Some(pinned) = approval.and_then(|a| a.interpreter.as_ref()) {
        let found = if pinned.path.is_file() {
            match &pinned.version {
                Some(_) => interpreter::version(&pinned.path).await.ok(),
                None => None,
            }
        } else {
            return Err(format!(
                "its interpreter {} is gone; re-approve it with `cy plugin sync`",
                pinned.path.display()
            ));
        };
        if pinned.version.is_some() && found != pinned.version {
            return Err(format!(
                "its interpreter {} now reports {}, approved {}; re-approve it with \
                 `cy plugin sync`",
                pinned.path.display(),
                found.as_deref().unwrap_or("no version"),
                pinned.version.as_deref().unwrap_or_default()
            ));
        }
    }
    Ok(())
}

/// `cy plugin disable`. It reads the owner config and the journal and starts, reads and waits for no
/// plugin, so it works with every plugin broken and its files gone. Open effects are no reason to
/// refuse it: the plugin judges and hands out nothing from then on, and keeps its take-back steps.
fn disable(
    app: &App,
    dirs: &Dirs,
    name: &str,
    abandon: bool,
    reason: Option<String>,
) -> Result<Report, CyError> {
    let mut env = env(app, dirs)?;
    let pin = env
        .config
        .pin(name)
        .ok_or_else(|| TrustError::NotInstalled(name.to_owned()))?;
    let mut data = json!({ "abandon": abandon, "guard": pin.guard });
    let open = !effects_by_name(&env, name)?.is_empty();
    if open && abandon {
        check_effects(dirs, &env, name, abandon, reason.clone(), "disabling")?;
    }
    let take_back = open && !abandon;
    data["take_back"] = json!(take_back);
    if pin.guard {
        data = approve(&env, &guard_off(name, "disabling"), reason)?.audit(data);
    }
    trust::audit(&env.journal, "plugin.disable", name, &data)?;
    env.config.disable(name, take_back);
    env.config.save()?;
    let mut report = Report::default();
    report.line(format!(
        "disabled {name}; it will not load from the next run on"
    ));
    if take_back {
        report.line(
            "it still has open effects: only its steps to undo them stay, until the grants that \
             own them end",
        );
    }
    plugin_changed(&env, &mut report, name, None)?;
    report.set("disabled", json!(name));
    report.set("take_back", json!(take_back));
    Ok(report)
}

/// The open effects of the plugin `name`, told by the names of their kinds, which start with it.
fn effects_by_name(env: &Env<'_>, name: &str) -> Result<Vec<(String, usize)>, CyError> {
    Ok(env
        .journal
        .live_by_kind()
        .map_err(|e| CyError::new("io", e.to_string()))?
        .into_iter()
        .filter(|(k, _)| k.starts_with(&format!("{name}.")))
        .collect())
}

/// Refuses while the plugin's durable effects are open, unless `--abandon` is approved.
fn check_effects(
    dirs: &Dirs,
    env: &Env<'_>,
    name: &str,
    abandon: bool,
    reason: Option<String>,
    what: &str,
) -> Result<trust::Pin, CyError> {
    let pin = env
        .config
        .pin(name)
        .ok_or_else(|| TrustError::NotInstalled(name.to_owned()))?;
    let open = match stored_manifest(&dirs.state, &pin) {
        Ok((manifest, _)) => open_effects(&env.journal, &manifest)?,
        // Without a trustworthy manifest its kinds are unknown; take the pin's name prefix.
        Err(_) => effects_by_name(env, name)?,
    };
    if open.is_empty() {
        return Ok(pin);
    }
    if !abandon {
        return Err(TrustError::OpenEffects {
            name: name.to_owned(),
            count: open.iter().map(|(_, n)| n).sum(),
            kinds: open
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        }
        .into());
    }
    let act = Act {
        capability: abandon_capability(name),
        what: format!("{what} plugin `{name}` with open durable effects"),
        prompt: format!(
            "give up the open effects of the plugin {name}, which then stay as they are"
        ),
    };
    approve(env, &act, reason)?;
    Ok(pin)
}

fn is_unused(config: &OwnerConfig, hash: &str) -> bool {
    !config.pins().values().any(|p| p.hash == hash)
}

/// Runs a command a plugin added: `cy <command> <args>…`. Its output passes through
/// `render/output`; if that fails, nothing of it is printed.
pub async fn run_external(args: &[String], app: &App) -> u8 {
    match external(args, app, &Dirs::of(app)).await {
        Ok(code) => code,
        Err(e) => {
            print_error(&e, false);
            e.exit
        }
    }
}

async fn external(args: &[String], app: &App, dirs: &Dirs) -> Result<u8, CyError> {
    let Some((name, rest)) = args.split_first() else {
        return Err(CyError::new("usage", "no command given").exit(EXIT_USAGE));
    };
    let env = env(app, dirs)?;
    let logs = Arc::new(Mutex::new(Vec::new()));
    let (session, problems) = session(
        dirs,
        &env.config,
        env.journal.clone(),
        Some(logs.clone()),
        HostOptions::default(),
    )
    .await?;
    if !session.host.commands().iter().any(|(c, _, _)| c == name) {
        session.close().await;
        let mut e = CyError::new("unknown-command", format!("unknown command `{name}`"))
            .hint("run `cy --help`, or `cy plugin list` for installed plugins")
            .exit(EXIT_USAGE);
        if !problems.is_empty() {
            e.hint = Some(
                problems
                    .iter()
                    .map(|(p, m)| format!("plugin `{p}` did not load: {m}"))
                    .collect::<Vec<_>>()
                    .join("; "),
            );
        }
        return Err(e);
    }
    let out = match session.host.run_command(name, rest.to_vec()).await {
        Ok(out) => out,
        Err(e) => {
            session.close().await;
            return Err(CyError::new(e.code(), e.to_string()));
        }
    };
    let stdout = session.render(Stream::Stdout, out.output).await;
    let log_text = logs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .join("\n");
    let stderr = if log_text.is_empty() {
        Ok(String::new())
    } else {
        session.render(Stream::Stderr, log_text).await
    };
    session.close().await;
    match (stdout, stderr) {
        (Ok(stdout), Ok(stderr)) => {
            print!("{stdout}");
            if !stderr.is_empty() {
                eprintln!("{stderr}");
            }
            Ok(u8::try_from(out.exit.clamp(0, 255)).unwrap_or(EXIT_ERROR))
        }
        (Err(w), _) | (_, Err(w)) => Err(CyError::new("output-withheld", w.to_string())),
    }
}

/// Opens a session with the installed plugins for kernel commands (`cy gc`, `cy doctor`), so
/// their compensators are registered. Without an owner config directory no plugin loads.
///
/// # Errors
///
/// An invalid owner config.
pub async fn kernel_session(
    config_dir: Option<&Path>,
    state_dir: &Path,
    journal: Arc<Journal>,
) -> Result<Session, CyError> {
    let Some(config_dir) = config_dir else {
        return Session::open(journal, Vec::new(), HostOptions::default(), None, None)
            .await
            .map_err(|e| CyError::new("io", e));
    };
    let dirs = Dirs {
        state: state_dir.to_path_buf(),
        config: config_dir.to_path_buf(),
    };
    let config = OwnerConfig::load(config_dir)?;
    // What runs here are take-back steps: they get nothing of the environment of whoever happens to
    // run a `cy` command.
    Ok(session(&dirs, &config, journal, None, kinds::options())
        .await?
        .0)
}
