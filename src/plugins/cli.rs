//! `cy plugin …` and the commands plugins add to `cy`.
//!
//! Every command returns text or, with `--json`, one JSON object; errors carry a stable code, a
//! message and a hint. Exit codes: 0 ok, 1 error, 2 usage, 3 pending approval, 4 denied.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use clap::Subcommand;
use cylinder_core::Journal;
use cylinder_plugin_host::tree::tree_hash;
use cylinder_plugin_host::{HostOptions, LogFn};
use cylinder_plugin_sdk::manifest::{Manifest, diff};
use serde_json::{Value, json};

use super::trust::{
    self, Candidate, OwnerConfig, TrustError, candidate, open_effects, project_requires,
    stored_manifest,
};
use super::{SECURITY_EVENTS, Session, Stream};
use crate::kernel::{Approval, Kernel, KernelError, Layers, Verdict};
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

/// `cy plugin …`.
#[derive(Debug, Subcommand)]
pub enum PluginCommand {
    /// Install a plugin from a directory: shows its manifest, then pins it (`strong` by default).
    Add {
        /// The plugin directory (with `cylinder-plugin.toml`).
        path: PathBuf,
        /// Install even though it carries no signature.
        #[arg(long)]
        unsigned: bool,
        /// The owner's words approving it, for a `word` verdict.
        #[arg(long)]
        quote: Option<String>,
    },
    /// Re-pin an installed plugin to a new version, showing what its manifest changes.
    Upgrade {
        /// The installed plugin.
        name: String,
        /// The new plugin directory.
        path: PathBuf,
        /// Accept it without a signature.
        #[arg(long)]
        unsigned: bool,
        /// The owner's words approving it, for a `word` verdict.
        #[arg(long)]
        quote: Option<String>,
    },
    /// Stop a plugin from loading (the kill switch).
    Disable {
        /// The plugin.
        name: String,
        /// Disable it although its durable effects are open (`strong`).
        #[arg(long)]
        abandon: bool,
        /// The owner's words approving `--abandon`, for a `word` verdict.
        #[arg(long)]
        quote: Option<String>,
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
        /// The owner's words approving `--abandon`, for a `word` verdict.
        #[arg(long)]
        quote: Option<String>,
    },
    /// List installed plugins.
    List,
    /// Show an installed plugin's pin and manifest.
    Show {
        /// The plugin.
        name: String,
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
pub async fn run(command: PluginCommand, dirs: &Dirs, json: bool) -> u8 {
    match dispatch(command, dirs).await {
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

struct Env {
    config: OwnerConfig,
    kernel: Kernel,
    journal: Arc<Journal>,
}

/// The kernel over the built-in and owner layers (`[kernel]`, `policy.toml` and the
/// `[[label]]`s), as for every other command.
fn owner_kernel(dir: &Path) -> Result<Kernel, CyError> {
    crate::policy::Owner::load(Some(dir))
        .map(|owner| owner.kernel())
        .map_err(|e| CyError::new("config", e.to_string()))
}

fn env(dirs: &Dirs) -> Result<Env, CyError> {
    let config = OwnerConfig::load(&dirs.config)?;
    let kernel = owner_kernel(&dirs.config)?;
    let journal = state::open(&dirs.state).map_err(|e| CyError::new("io", e))?;
    Ok(Env {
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
    kernel: &Kernel,
    journal: Arc<Journal>,
    logs: Option<Arc<Mutex<Vec<String>>>>,
) -> Result<(Session, Vec<(String, String)>), CyError> {
    let (plugins, problems) = trust::installed(&dirs.state, config);
    let log: Option<LogFn> = logs.map(|logs| {
        let f: LogFn = Arc::new(move |plugin: &str, line: &str| {
            logs.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(format!("[{plugin}] {line}"));
        });
        f
    });
    let session = Session::open(journal, kernel, plugins, HostOptions::default(), log)
        .await
        .map_err(|e| CyError::new("io", e))?;
    Ok((session, problems))
}

/// Decides `capability` through the kernel (with installed `policy/decide` listeners) and checks
/// the approval its verdict needs.
async fn approve(
    dirs: &Dirs,
    env: &Env,
    capability: &str,
    what: &str,
    quote: Option<String>,
) -> Result<Verdict, CyError> {
    let (session, _) = session(dirs, &env.config, &env.kernel, env.journal.clone(), None).await?;
    let ready = session.host.prepare(&[SECURITY_EVENTS[0]]).await;
    let decision = match ready {
        Ok(()) => env.kernel.decide(&session.runtime.ctx(), capability).await,
        Err(e) => {
            session.close().await;
            return Err(
                CyError::new("policy-unavailable", format!("{what}: {e}")).exit(EXIT_DENIED)
            );
        }
    };
    session.close().await;
    let approval = Approval {
        factor: None,
        quote,
    };
    match Kernel::check_approval(decision.verdict, &approval) {
        Ok(()) => Ok(decision.verdict),
        Err(KernelError::Denied) => Err(CyError::new(
            "denied",
            format!(
                "{what} is denied{}",
                decision
                    .reason
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default()
            ),
        )
        .exit(EXIT_DENIED)),
        Err(KernelError::MissingQuote) => Err(CyError::new(
            "approval-pending",
            format!("{what} needs the owner's word (`word`)"),
        )
        .hint("relay the owner's words with `--quote \"...\"`")
        .exit(EXIT_PENDING)),
        Err(KernelError::MissingFactor) => Err(CyError::new(
            "approval-pending",
            format!("{what} needs the owner's `strong` approval"),
        )
        .hint(format!(
            "an owner factor is needed and none is configured here; the owner may set \
             `{capability}` in {}",
            dirs.config.join(trust::POLICY_FILE).display()
        ))
        .exit(EXIT_PENDING)),
    }
}

fn manifest_report(report: &mut Report, m: &Manifest) {
    for (key, value) in m.summary() {
        report.line(format!("{key}: {value}"));
    }
    report.set("manifest", serde_json::to_value(m).unwrap_or(Value::Null));
}

fn install_capability(name: &str) -> String {
    format!("cylinder:plugins/{name}#install")
}

fn abandon_capability(name: &str) -> String {
    format!("cylinder:plugins/{name}#abandon")
}

#[allow(clippy::too_many_lines)]
async fn dispatch(command: PluginCommand, dirs: &Dirs) -> Result<Option<Report>, CyError> {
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
            path,
            unsigned,
            quote,
            ..
        } => {
            let mut env = env(dirs)?;
            let cand = candidate(&path, &env.config.publishers(), unsigned)?;
            let mut report = Report::default();
            manifest_report(&mut report, &cand.manifest);
            let name = cand.manifest.name.clone();
            if env.config.pin(&name).is_some() {
                return Err(CyError::from(TrustError::AlreadyInstalled(name)).detail(report));
            }
            let verdict = approve(
                dirs,
                &env,
                &install_capability(&name),
                &format!("installing plugin `{name}`"),
                quote,
            )
            .await
            .map_err(|e| e.detail(report.clone()))?;
            let pin = trust::pin(
                &dirs.state,
                &mut env.config,
                &env.journal,
                &cand,
                "plugin.install",
            )?;
            report.line(format!(
                "installed {} {} ({}, {}, approved as {verdict})",
                pin.name,
                pin.version,
                pin.hash,
                signed_text(&cand)
            ));
            report.set("pin", serde_json::to_value(&pin).unwrap_or(Value::Null));
            Ok(Some(report))
        }
        PluginCommand::Upgrade {
            name,
            path,
            unsigned,
            quote,
            ..
        } => {
            let mut env = env(dirs)?;
            let old = env
                .config
                .pin(&name)
                .ok_or_else(|| TrustError::NotInstalled(name.clone()))?;
            let cand = candidate(&path, &env.config.publishers(), unsigned)?;
            if cand.manifest.name != name {
                return Err(CyError::new(
                    "plugin-invalid",
                    format!(
                        "the new manifest is named `{}`, not `{name}`",
                        cand.manifest.name
                    ),
                ));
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
                report.line(format!("  {} {}: {}", c.change, c.field, c.value));
            }
            report.set(
                "changes",
                serde_json::to_value(&changes).unwrap_or(Value::Null),
            );
            approve(
                dirs,
                &env,
                &install_capability(&name),
                &format!("upgrading plugin `{name}`"),
                quote,
            )
            .await
            .map_err(|e| e.detail(report.clone()))?;
            let pin = trust::pin(
                &dirs.state,
                &mut env.config,
                &env.journal,
                &cand,
                "plugin.upgrade",
            )?;
            report.line(format!(
                "pinned {} {} ({})",
                pin.name, pin.version, pin.hash
            ));
            report.set("pin", serde_json::to_value(&pin).unwrap_or(Value::Null));
            Ok(Some(report))
        }
        PluginCommand::Disable {
            name,
            abandon,
            quote,
            ..
        } => {
            let mut env = env(dirs)?;
            check_effects(dirs, &env, &name, abandon, quote, "disabling").await?;
            trust::audit(
                &env.journal,
                "plugin.disable",
                &name,
                &json!({ "abandon": abandon }),
            )?;
            env.config.set_enabled(&name, false);
            env.config.save()?;
            let mut report = Report::default();
            report.line(format!(
                "disabled {name}; it will not load from the next run on"
            ));
            report.set("disabled", json!(name));
            Ok(Some(report))
        }
        PluginCommand::Remove {
            name,
            abandon,
            quote,
            ..
        } => {
            let mut env = env(dirs)?;
            let pin = check_effects(dirs, &env, &name, abandon, quote, "removing").await?;
            trust::audit(
                &env.journal,
                "plugin.remove",
                &name,
                &json!({ "abandon": abandon }),
            )?;
            env.config.remove(&name);
            env.config.save()?;
            if is_unused(&env.config, &pin.hash) {
                trust::delete_stored(&dirs.state, &pin.hash);
            }
            let mut report = Report::default();
            report.line(format!("removed {name}"));
            report.set("removed", json!(name));
            Ok(Some(report))
        }
        PluginCommand::Enable { name, .. } => {
            let mut env = env(dirs)?;
            env.config
                .pin(&name)
                .ok_or_else(|| TrustError::NotInstalled(name.clone()))?;
            trust::audit(&env.journal, "plugin.enable", &name, &json!({}))?;
            env.config.set_enabled(&name, true);
            env.config.save()?;
            let mut report = Report::default();
            report.line(format!("enabled {name}"));
            report.set("enabled", json!(name));
            Ok(Some(report))
        }
        PluginCommand::List => {
            let env = env(dirs)?;
            let mut report = Report::default();
            let pins = env.config.pins();
            if pins.is_empty() {
                report.line("no plugins installed");
            }
            for pin in pins.values() {
                report.line(format!(
                    "{} {} {} {}{}",
                    pin.name,
                    pin.version,
                    if pin.enabled { "enabled" } else { "disabled" },
                    if pin.signed { "signed" } else { "unsigned" },
                    pin.publisher
                        .as_deref()
                        .map(|p| format!(" by {p}"))
                        .unwrap_or_default()
                ));
            }
            report.set(
                "plugins",
                serde_json::to_value(pins.values().collect::<Vec<_>>()).unwrap_or(Value::Null),
            );
            Ok(Some(report))
        }
        PluginCommand::Show { name, .. } => {
            let env = env(dirs)?;
            let pin = env
                .config
                .pin(&name)
                .ok_or_else(|| TrustError::NotInstalled(name.clone()))?;
            let mut report = Report::default();
            report.line(format!("source: {}", pin.source));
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
        PluginCommand::Doctor => doctor(dirs),
    }
}

fn signed_text(c: &Candidate) -> String {
    c.publisher
        .as_deref()
        .map_or_else(|| "unsigned".to_owned(), |p| format!("signed by {p}"))
}

fn doctor(dirs: &Dirs) -> Result<Option<Report>, CyError> {
    let env = env(dirs)?;
    let mut report = Report::default();
    let mut plugins = Vec::new();
    let mut healthy = true;
    for pin in env.config.pins().values() {
        let status = match stored_manifest(&dirs.state, pin) {
            Err(e) => {
                healthy = false;
                format!("problem: {e}")
            }
            Ok((_, dir)) => match tree_hash(&dir) {
                Ok(h) if h == pin.hash => "ok".to_owned(),
                Ok(h) => {
                    healthy = false;
                    format!(
                        "problem: stored tree is {h}, pinned {}; it will not run",
                        pin.hash
                    )
                }
                Err(e) => {
                    healthy = false;
                    format!("problem: {e}")
                }
            },
        };
        report.line(format!(
            "plugin {} {} ({}): {status}",
            pin.name,
            pin.version,
            if pin.enabled { "enabled" } else { "disabled" }
        ));
        plugins.push(json!({ "name": pin.name, "enabled": pin.enabled, "status": status }));
    }
    report.set("plugins", json!(plugins));
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut missing = Vec::new();
    if let Some((file, requires)) = project_requires(&cwd) {
        let pins = env.config.pins();
        for name in requires {
            if !pins.contains_key(&name) {
                report.line(format!(
                    "this project ({}) wants plugin {name} - install it with `cy plugin add <path>`",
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

/// Refuses while the plugin's durable effects are open, unless `--abandon` is approved.
async fn check_effects(
    dirs: &Dirs,
    env: &Env,
    name: &str,
    abandon: bool,
    quote: Option<String>,
    what: &str,
) -> Result<trust::Pin, CyError> {
    let pin = env
        .config
        .pin(name)
        .ok_or_else(|| TrustError::NotInstalled(name.to_owned()))?;
    let open = match stored_manifest(&dirs.state, &pin) {
        Ok((manifest, _)) => open_effects(&env.journal, &manifest)?,
        // Without a trustworthy manifest its kinds are unknown; take the pin's name prefix.
        Err(_) => env
            .journal
            .live_by_kind()
            .map_err(|e| CyError::new("io", e.to_string()))?
            .into_iter()
            .filter(|(k, _)| k.starts_with(&format!("{name}.")))
            .collect(),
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
    approve(
        dirs,
        env,
        &abandon_capability(name),
        &format!("{what} plugin `{name}` with open durable effects"),
        quote,
    )
    .await?;
    Ok(pin)
}

fn is_unused(config: &OwnerConfig, hash: &str) -> bool {
    !config.pins().values().any(|p| p.hash == hash)
}

/// Runs a command a plugin added: `cy <command> <args>…`. Its output passes through
/// `render/output`; if that fails, nothing of it is printed.
pub async fn run_external(args: &[String], dirs: &Dirs) -> u8 {
    match external(args, dirs).await {
        Ok(code) => code,
        Err(e) => {
            print_error(&e, false);
            e.exit
        }
    }
}

async fn external(args: &[String], dirs: &Dirs) -> Result<u8, CyError> {
    let Some((name, rest)) = args.split_first() else {
        return Err(CyError::new("usage", "no command given").exit(EXIT_USAGE));
    };
    let env = env(dirs)?;
    let logs = Arc::new(Mutex::new(Vec::new()));
    let (session, problems) = session(
        dirs,
        &env.config,
        &env.kernel,
        env.journal.clone(),
        Some(logs.clone()),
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
/// An invalid owner config or policy.
pub async fn kernel_session(
    config_dir: Option<&Path>,
    state_dir: &Path,
    journal: Arc<Journal>,
) -> Result<Session, CyError> {
    let Some(config_dir) = config_dir else {
        let kernel = Kernel::new(crate::kernel::KernelConfig::default(), Layers::default());
        return Session::open(journal, &kernel, Vec::new(), HostOptions::default(), None)
            .await
            .map_err(|e| CyError::new("io", e));
    };
    let dirs = Dirs {
        state: state_dir.to_path_buf(),
        config: config_dir.to_path_buf(),
    };
    let config = OwnerConfig::load(config_dir)?;
    let kernel = owner_kernel(config_dir)?;
    Ok(session(&dirs, &config, &kernel, journal, None).await?.0)
}
