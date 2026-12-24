//! The `cy` command line.
//!
//! Every command returns a [`Report`] or a [`CyError`], printed as text or (`--json`) JSON.
//! Exit codes: 0 ok, 1 error, 2 usage, 3 pending approval, 4 denied. Non-hot commands first run
//! the lifecycle backstop ([`grant::maintain`]); the hot path (`git-credential`, `gh-shim`,
//! `git-hook`, `token`) never does.

use std::fmt::Write as _;
use std::io::Read as _;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use serde_json::json;

use crate::app::App;
use crate::approval::sync::{HubSync, after as sync_after};
use crate::approvals_cli;
use crate::bind_cli;
use crate::commands;
use crate::delivery;
use crate::device_cli;
use crate::github::{Mode, oauth};
use crate::grant::{self, NewGrant, approve};
use crate::host::Host;
use crate::k8s;
use crate::kernel::Requester;
use crate::output::{self, CyError, CyResult, EXIT_PENDING, Outcome, Report};
use crate::plugins;
use crate::privileged::{self, carry::Carry, request::Op};
use crate::redact;
use crate::secret_cli;

/// Scoped keys, secrets and permissions for AI agents.
#[derive(Debug, Parser)]
#[command(name = "cy", version, about)]
pub struct Cli {
    /// Print JSON.
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Undo what crashed or expired: compensate stale intents, finish interrupted disposals,
    /// dispose expired grants and end grants whose `cy run` wrapper died.
    Gc,
    /// Report journal, audit, GitHub, plugin and project policy health, including open effects
    /// nothing can undo.
    Doctor {
        /// Skip the calls to GitHub.
        #[arg(long)]
        offline: bool,
    },
    /// Request a grant, or manage one (`wait`, `resume`, `end`, `list`, `show`).
    Grant(GrantArgs),
    /// Approve a pending grant. An orchestrator approves a `word` grant in its own name with
    /// `--reason`. Without it the owner approves, `word` or `strong`: with Touch ID or the account
    /// password on a Mac whose owner key is in the Keychain, else with the owner passphrase at a
    /// terminal.
    Approve {
        /// The grant.
        id: String,
        /// Why you, the orchestrator, approve this `word` grant: recorded as your decision and
        /// shown to the requester and the owner (at most 200 characters).
        #[arg(long, alias = "quote")]
        reason: Option<String>,
        /// For what a running job asked: `once` (one run) or `job` (until the job ends). Without
        /// it you are asked at a terminal; `once` when there is none.
        #[arg(long, value_parser = parse_scope)]
        scope: Option<grant::Scope>,
        /// Allow only this capability, exactly as the request has it, and refuse the others
        /// (repeatable). `metadata=read` of a repository comes along by itself.
        #[arg(long, value_name = "CAPABILITY")]
        only: Vec<String>,
    },
    /// Deny a pending grant. A job cannot.
    Deny {
        /// The grant.
        id: String,
        /// A note for the requester, shown as `owner says:` (at most 200 characters). Where the
        /// owner is not asked to confirm, it is the orchestrator's reason.
        #[arg(long)]
        note: Option<String>,
        /// Why you, the orchestrator, deny it: recorded as your decision, without asking the owner.
        #[arg(long, conflicts_with = "note")]
        reason: Option<String>,
    },
    /// Remote approvals: let paired devices decide what waits for the owner.
    #[command(subcommand)]
    Approvals(approvals_cli::ApprovalsCommand),
    /// The devices that may approve: pair, list and remove them.
    #[command(subcommand)]
    Device(device_cli::DeviceCommand),
    /// Set the owner passphrase used for `strong` approvals on Linux and remote boxes (reads from
    /// the terminal). A Mac whose owner key is in the Keychain uses Touch ID instead.
    Passphrase {
        #[command(subcommand)]
        action: PassphraseAction,
    },
    /// Run a command with a grant's workspace environment.
    Run {
        /// The grant.
        #[arg(long)]
        grant: String,
        /// End the grant when the command exits.
        #[arg(long)]
        end_on_exit: bool,
        /// The command and its arguments; a grant for one run may already name them.
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// This box's GitHub App and user login.
    Github {
        #[command(subcommand)]
        action: GithubAction,
    },
    /// Inspect, check and accept project policy.
    #[command(subcommand)]
    Policy(PolicyCommand),
    /// This box's identity, and adding or removing boxes as secret recipients.
    #[command(subcommand, name = "box")]
    Box(secret_cli::BoxCommand),
    /// Agent secrets: sops files with per-box recipients and an owner-signed manifest.
    #[command(subcommand)]
    Secret(secret_cli::SecretCommand),
    /// Bind secret keys to one program by its exact cdhash (delivered only by `cy exec`).
    #[command(subcommand)]
    Bind(bind_cli::BindCommand),
    /// Run a bound program: check the running process's cdhash, then hand it its secrets on a
    /// pipe.
    Exec {
        /// The project (`owner/repo`) whose signed manifest holds the binding.
        project: String,
        /// The binding.
        binding: String,
    },
    /// This box's Keychain root: the age identity and owner key, readable only by this `cy`.
    #[command(subcommand)]
    Keychain(bind_cli::KeychainCommand),
    /// Install, upgrade, disable and inspect plugins.
    Plugin {
        #[command(subcommand)]
        command: plugins::cli::PluginCommand,
    },
    /// A command added by a plugin.
    #[command(external_subcommand)]
    External(Vec<String>),
    /// View-only Kubernetes access minted from a credential that can do nothing else.
    #[command(subcommand)]
    K8s(K8sCommand),
    /// This box's own SSH authentication and signing keys.
    #[command(subcommand, name = "ssh-keys")]
    SshKeys(SshKeysCommand),
    /// Git credential helper for a grant's workspace.
    #[command(hide = true)]
    GitCredential {
        /// `get`, `store` or `erase`.
        op: String,
        /// The grant.
        #[arg(long)]
        grant: String,
    },
    /// Workspace git hook step.
    #[command(hide = true)]
    GitHook {
        /// The hook.
        hook: String,
        /// The grant.
        #[arg(long)]
        grant: String,
        /// The hook's arguments.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The workspace gh shim.
    #[command(hide = true)]
    GhShim {
        /// The grant.
        #[arg(long)]
        grant: String,
        /// The gh arguments.
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// A grant's token, for the workspace gh shim only.
    #[command(hide = true)]
    Token {
        /// The grant.
        #[arg(long)]
        grant: String,
        /// The account.
        #[arg(long)]
        owner: String,
        /// Asserts the caller is the shim (checked).
        #[arg(long)]
        for_shim: bool,
    },
}

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
struct GrantArgs {
    #[command(subcommand)]
    action: Option<GrantAction>,
    /// The job the grant is for.
    #[arg(required = true)]
    subject: Option<String>,
    /// The profile to expand (`github-worker`, `github-reader` or one from cylinder.toml).
    #[arg(long, default_value = "github-worker")]
    profile: String,
    /// A repository (`owner/name`); repeat for several.
    #[arg(long = "repo")]
    repos: Vec<String>,
    /// The agent harness named in attribution.
    #[arg(long)]
    harness: Option<String>,
    /// A maximum lifetime (such as `3d`); past the policy maximum it needs an approval.
    #[arg(long)]
    max_ttl: Option<String>,
    /// `user` (dual identity) or `app-bot`.
    #[arg(long, value_parser = parse_mode)]
    mode: Option<Mode>,
    /// What you will do with the access, for the owner (at most 160 characters). Required with
    /// `--why` when the grant needs the owner's approval.
    #[arg(long)]
    what: Option<String>,
    /// Why the task needs this access (at most 400 characters).
    #[arg(long)]
    why: Option<String>,
    /// From inside a grant: the command you need the access for. The owner sees it and can
    /// approve one run of it.
    #[arg(last = true)]
    command: Vec<String>,
}

fn parse_scope(s: &str) -> Result<grant::Scope, String> {
    match s {
        "once" => Ok(grant::Scope::Once),
        "job" => Ok(grant::Scope::Job),
        _ => Err("expected `once` or `job`".to_owned()),
    }
}

fn parse_mode(s: &str) -> Result<Mode, String> {
    match s {
        "user" => Ok(Mode::User),
        "app-bot" => Ok(Mode::AppBot),
        _ => Err("expected `user` or `app-bot`".to_owned()),
    }
}

#[derive(Debug, Subcommand)]
enum GrantAction {
    /// Wait until a pending grant is decided, then issue it. Exits 0 with the grant, 4 when it
    /// was denied and 3 when nobody answered in time.
    Wait {
        /// The grant.
        id: String,
        /// How long to wait, such as `90s` or `10m`.
        #[arg(long, default_value = "10m", value_parser = crate::clock::parse_duration)]
        timeout: i64,
    },
    /// Issue an approved grant.
    Resume {
        /// The grant.
        id: String,
    },
    /// End a grant: revoke its tokens, wipe its workspace, audit its pushes.
    End {
        /// The grant.
        id: String,
    },
    /// List grants.
    List,
    /// Show one grant.
    Show {
        /// The grant.
        id: String,
    },
}

fn requester(s: &str) -> Result<Requester, String> {
    match s {
        "orchestrator" => Ok(Requester::Orchestrator),
        "job" => Ok(Requester::Job),
        _ => Err("expected `orchestrator` or `job`".to_owned()),
    }
}

#[derive(Debug, Subcommand)]
enum PolicyCommand {
    /// Show each project's policy state: accepted, awaiting acceptance, malformed or none.
    Status {
        /// Projects (`owner/repo`); default: every project in the owner config or with an
        /// accepted policy.
        projects: Vec<String>,
        /// Use the last fetched commits instead of fetching.
        #[arg(long)]
        offline: bool,
    },
    /// Decide capabilities (`provider:resource#access`) without granting anything.
    Check {
        /// The capabilities.
        #[arg(required = true)]
        capabilities: Vec<String>,
        /// Decide for this project (`owner/repo`), with its default-branch policy.
        #[arg(long)]
        project: Option<String>,
        /// The requester's reason, shown last in the approval prompt.
        #[arg(long)]
        reason: Option<String>,
        /// Decide for this requester; default: whoever runs the command.
        #[arg(long = "as", value_name = "WHO", value_parser = requester)]
        role: Option<Requester>,
    },
    /// Accept the current default-branch content of a project's policy files, so that rules it no
    /// longer has stop counting. A project's policy only tightens (`strong`: Touch ID
    /// or the account password on a Mac whose owner key is in the Keychain, else the owner's
    /// passphrase at a terminal).
    Accept {
        /// The project (`owner/repo`).
        project: String,
    },
}

#[derive(Debug, Subcommand)]
enum K8sCommand {
    /// Print the RBAC objects to apply once with your own admin access.
    Manifest {
        /// The cluster name used with `cy k8s import`.
        cluster: String,
        /// The namespace for the service accounts.
        #[arg(long, default_value = k8s::DEFAULT_NAMESPACE)]
        namespace: String,
    },
    /// Verify a minter kubeconfig (read from stdin) and store it as the cluster's root material.
    Import {
        /// The cluster name.
        cluster: String,
        /// The namespace the minter and `agent-viewer` live in.
        #[arg(long, default_value = k8s::DEFAULT_NAMESPACE)]
        namespace: String,
    },
    /// Re-check that the stored minter can do nothing but mint view tokens.
    Check {
        /// The cluster name.
        cluster: String,
    },
    /// Mint a short token and write a kubeconfig: view-only (`k8s:<cluster>#view`), or a named
    /// role declared under `[plugins.k8s.config.roles]` (`k8s:<cluster>#<role>`).
    Kubeconfig {
        /// The cluster name.
        cluster: String,
        /// The kubeconfig file to write (mode 0600).
        #[arg(long)]
        out: PathBuf,
        /// A declared role; default `view`.
        #[arg(long)]
        role: Option<String>,
        /// Token lifetime in seconds (600 to 3600; default the maximum).
        #[arg(long)]
        duration_secs: Option<u32>,
    },
}

#[derive(Debug, Subcommand)]
enum SshKeysCommand {
    /// Generate this box's keys, or report the existing ones.
    Generate {
        /// The box name; default the `ssh-keys` plugin's `box` setting, else `box`.
        #[arg(long = "box")]
        name: Option<String>,
    },
    /// Register this box's public keys on the owner's GitHub (`strong`).
    Register {
        /// The box name; default the `ssh-keys` plugin's `box` setting, else `box`.
        #[arg(long = "box")]
        name: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum PassphraseAction {
    /// Set or replace the passphrase.
    Set,
}

#[derive(Debug, Subcommand)]
enum GithubAction {
    /// Store an existing App's credentials in this box's root store.
    Import {
        /// This box's name.
        #[arg(long = "box")]
        box_name: String,
        /// The App metadata JSON (`id`, `slug`, `client_id`, `client_secret`).
        #[arg(long)]
        metadata: PathBuf,
        /// The App private key (PEM).
        #[arg(long)]
        key: PathBuf,
        /// A device-flow user token JSON (`access_token`, `refresh_token`, `expires_in`, …).
        #[arg(long)]
        user_token: Option<PathBuf>,
        /// Replace a different App already stored.
        #[arg(long)]
        force: bool,
    },
    /// Create this box's App with GitHub's manifest flow (prints the URL to open).
    Setup {
        /// This box's name.
        #[arg(long = "box")]
        box_name: String,
        /// Create it under an organization instead of your account.
        #[arg(long)]
        org: Option<String>,
        /// Open the URL in a browser (only when stdin is a terminal).
        #[arg(long)]
        open: bool,
        /// Local port for the setup page (0 picks one).
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Set up the App for the box at this SSH host: the App goes into its root store over
        /// SSH and nothing of it stays here.
        #[arg(long)]
        ssh: Option<String>,
        /// Read the owner passphrase (for `--ssh`) from the first line of this file.
        #[arg(long)]
        passphrase_file: Option<PathBuf>,
    },
    /// Log in once per box with the device flow (user access token for dual identity).
    Login {
        /// This box's name.
        #[arg(long = "box")]
        box_name: String,
        /// Open the verification URL in a browser (only when stdin is a terminal).
        #[arg(long)]
        open: bool,
        /// Replace an existing user token.
        #[arg(long)]
        force: bool,
        /// Log in for the box at this SSH host (default: the registered host of a remote box).
        #[arg(long)]
        ssh: Option<String>,
        /// Read the owner passphrase (for a remote box) from the first line of this file.
        #[arg(long)]
        passphrase_file: Option<PathBuf>,
    },
    /// Install a new private key for a box's App after GitHub accepts it, then remove the key
    /// file; the old key is deleted on the App's page.
    Rotate {
        /// The box.
        #[arg(long = "box")]
        box_name: String,
        /// The new private key (PEM) downloaded from the App's page; removed afterwards.
        #[arg(long)]
        key: PathBuf,
        /// The box's SSH host (default: the registered host of a remote box).
        #[arg(long)]
        ssh: Option<String>,
        /// Read the owner passphrase (for a remote box) from the first line of this file.
        #[arg(long)]
        passphrase_file: Option<PathBuf>,
    },
    /// Show this box's App and user token (never their values).
    Status,
}

fn runtime() -> CyResult<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(CyError::internal)
}

/// The `cy` entry point; returns the process exit code.
///
/// # Panics
///
/// Only in debug builds, on purpose, when `CYLINDER_DEBUG_PANIC_WITH` is set (a test hook).
#[must_use]
#[cfg_attr(
    debug_assertions,
    expect(clippy::panic, reason = "a test hook, compiled out of release builds")
)]
pub fn main() -> u8 {
    redact::install_panic_hook();
    #[cfg(debug_assertions)]
    if let Some(planted) = std::env::var_os("CYLINDER_DEBUG_PANIC_WITH") {
        // Test hook (debug builds only): proves panic output is scrubbed.
        let planted = redact::Secret::new(planted.to_string_lossy().into_owned());
        panic!("debug panic carrying {}", planted.expose());
    }
    let cli = Cli::parse();
    let json = cli.json;
    let Some(command) = cli.command else {
        return output::EXIT_OK;
    };
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return output::render_error(&e, json),
    };
    rt.block_on(dispatch(command, json))
}

#[expect(clippy::too_many_lines, reason = "one match over every command")]
async fn dispatch(command: Command, json: bool) -> u8 {
    let app = match privileged::client::Client::detect() {
        Some(client) => App::for_client(client),
        None => App::from_env(),
    };
    let app = match app {
        Ok(app) => app,
        Err(e) => return output::render_error(&e, json),
    };
    if app.client().is_some() {
        return client_dispatch(&app, command, json).await;
    }
    let result = match command {
        Command::GitCredential { op, grant } => {
            return match commands::credential::run(&app, &op, &grant).await {
                Ok(_) => output::EXIT_OK,
                Err(e) => {
                    output::errln(&format!("cy: {} ({})", e.message, e.code));
                    output::EXIT_ERROR
                }
            };
        }
        Command::GitHook { hook, grant, args } => {
            let _ = args;
            if hook != "pre-push" {
                return output::EXIT_OK;
            }
            let mut input = String::new();
            let _ = std::io::stdin().read_to_string(&mut input);
            return match commands::pre_push(&app, &grant, &input) {
                Ok(_) => output::EXIT_OK,
                Err(e) => {
                    output::errln(&format!("cy: {} ({})", e.message, e.code));
                    output::EXIT_ERROR
                }
            };
        }
        Command::GhShim { grant, args } => {
            return match commands::gh::shim(&app, &grant, &args).await {
                Ok(code) => code,
                Err(e) => output::render_error(&e, false),
            };
        }
        Command::Token {
            grant,
            owner,
            for_shim,
        } => {
            return match commands::gh::token(&app, &grant, &owner, for_shim).await {
                Ok(()) => output::EXIT_OK,
                Err(e) => output::render_error(&e, json),
            };
        }
        Command::Run {
            grant,
            end_on_exit,
            command,
        } => {
            if let Err(e) = maintain_and_sync(&app).await {
                return output::render_error(&e, json);
            }
            return match commands::run::run(&app, &grant, end_on_exit, &command).await {
                Ok(code) => code,
                Err(e) => output::render_error(&e, json),
            };
        }
        Command::Plugin { command } => {
            // Maintenance loads the installed plugins and may have to call one: turning a plugin off
            // must not depend on that.
            let disable = matches!(command, plugins::cli::PluginCommand::Disable { .. });
            if !disable && let Err(e) = maintain_and_sync(&app).await {
                return output::render_error(&e, json);
            }
            redact::disable_core_dumps();
            let code = plugins::cli::run(command, &app, json).await;
            if disable {
                sync_after(&app, false).await;
            }
            return code;
        }
        Command::External(args) => {
            return plugins::cli::run_external(&args, &app).await;
        }
        Command::Approvals(command) => {
            redact::disable_core_dumps();
            approvals_cli::run(&app, command).await
        }
        Command::Device(command) => {
            redact::disable_core_dumps();
            return device_cli::run(&app, command, json).await;
        }
        Command::Box(command) => {
            if let Err(e) = maintain_and_sync(&app).await {
                return output::render_error(&e, json);
            }
            return secret_cli::run_box(&app, command, json).await;
        }
        Command::Secret(command) => {
            if let Err(e) = maintain_and_sync(&app).await {
                return output::render_error(&e, json);
            }
            redact::disable_core_dumps();
            return secret_cli::run_secret(&app, command, json).await;
        }
        Command::Bind(command) => {
            if let Err(e) = maintain_and_sync(&app).await {
                return output::render_error(&e, json);
            }
            redact::disable_core_dumps();
            return bind_cli::run_bind(&app, command, json);
        }
        Command::Keychain(command) => {
            redact::disable_core_dumps();
            return bind_cli::run_keychain(&app, command, json);
        }
        Command::Exec { project, binding } => {
            // A hot path (schedulers call it): no lifecycle backstop.
            redact::disable_core_dumps();
            return bind_cli::run_exec(&app, &project, &binding).await;
        }
        other => {
            // A command that changes a grant tries even a hub that was away while a request waits.
            let about_grants = match &other {
                Command::Grant(args) => !matches!(
                    args.action,
                    Some(GrantAction::List | GrantAction::Show { .. })
                ),
                Command::Approve { .. } | Command::Deny { .. } => true,
                _ => false,
            };
            let result = non_hot(&app, other).await;
            sync_after(&app, about_grants).await;
            result
        }
    };
    match result {
        Ok(report) => output::render(&report, json),
        Err(e) => output::render_error(&e, json),
    }
}

/// Runs a command on a privileged box: the workspace commands handle `cy-priv` themselves, the
/// others become one `cy-priv` request; everything else is refused.
async fn client_dispatch(app: &App, command: Command, json: bool) -> u8 {
    let Some(client) = app.client() else {
        return output::EXIT_ERROR;
    };
    let send = |op: Op| match client.report(&op) {
        Ok(report) => output::render(&report, json),
        Err(e) => output::render_error(&e, json),
    };
    match command {
        Command::GitCredential { op, grant } => {
            match commands::credential::run(app, &op, &grant).await {
                Ok(_) => output::EXIT_OK,
                Err(e) => {
                    output::errln(&format!("cy: {} ({})", e.message, e.code));
                    output::EXIT_ERROR
                }
            }
        }
        Command::GitHook { hook, grant, args } => {
            let _ = args;
            if hook != "pre-push" {
                return output::EXIT_OK;
            }
            let mut input = String::new();
            let _ = std::io::stdin().read_to_string(&mut input);
            match commands::pre_push(app, &grant, &input) {
                Ok(_) => output::EXIT_OK,
                Err(e) => {
                    output::errln(&format!("cy: {} ({})", e.message, e.code));
                    output::EXIT_ERROR
                }
            }
        }
        Command::GhShim { grant, args } => match commands::gh::shim(app, &grant, &args).await {
            Ok(code) => code,
            Err(e) => output::render_error(&e, false),
        },
        Command::Token {
            grant,
            owner,
            for_shim,
        } => match commands::gh::token(app, &grant, &owner, for_shim).await {
            Ok(()) => output::EXIT_OK,
            Err(e) => output::render_error(&e, json),
        },
        Command::Run {
            grant,
            end_on_exit,
            command,
        } => match commands::run::run(app, &grant, end_on_exit, &command).await {
            Ok(code) => code,
            Err(e) => output::render_error(&e, json),
        },
        Command::Gc => send(Op::Gc {}),
        Command::Doctor { offline } => send(Op::Doctor { offline }),
        Command::Grant(_) | Command::Approve { .. } | Command::Deny { .. } => {
            match client_grants(app, client, command).await {
                Ok(report) => output::render(&report, json),
                Err(e) => output::render_error(&e, json),
            }
        }
        Command::Approvals(approvals_cli::ApprovalsCommand::Sync) => {
            match approvals_cli::sync_through(client).await {
                Ok(report) => output::render(&report, json),
                Err(e) => output::render_error(&e, json),
            }
        }
        Command::Policy(PolicyCommand::Accept { project }) => send(Op::Accept { project }),
        Command::Box(secret_cli::BoxCommand::Identity) => send(Op::Identity {}),
        Command::Plugin { .. } => output::render_error(
            &CyError::new(
                "priv.unsupported",
                "this box runs no plugins yet: a plugin here would run as the user whose decisions \
                 it guards or whose credentials it issues",
            )
            .hint("install plugins on a box without cy-priv"),
            json,
        ),
        Command::Github {
            action: GithubAction::Status,
        } => send(Op::Status {}),
        other => {
            let name = format!("{other:?}");
            let name = name
                .split(|c: char| !c.is_ascii_alphanumeric())
                .next()
                .unwrap_or("this command")
                .to_ascii_lowercase();
            output::render_error(
                &privileged::client::unsupported(&format!("cy {name}")),
                json,
            )
        }
    }
}

/// `cy grant`, `cy approve` and `cy deny` on a privileged box. A job presents its lease; for
/// everyone else `cy-priv` goes by the user.
async fn client_grants(
    app: &App,
    client: &privileged::client::Client,
    command: Command,
) -> CyResult<Report> {
    let job = privileged::job_grant(&app.config.privileged, &client.roots);
    let job = job.as_deref();
    let op = match command {
        Command::Approve {
            id,
            reason,
            scope,
            only,
        } => Op::Approve {
            grant: id,
            reason,
            scope,
            only: (!only.is_empty()).then_some(only),
        },
        Command::Deny { id, note, reason } => Op::Deny {
            grant: id,
            note: reason.or(note),
        },
        Command::Grant(args) => match args.action {
            Some(GrantAction::Wait { id, timeout }) => {
                return client_wait(client, job, &id, timeout).await;
            }
            Some(GrantAction::Resume { id }) => Op::Resume { grant: id },
            Some(GrantAction::End { id }) => {
                let (parent, lease) = client.proof(job, &id)?;
                Op::End {
                    grant: id,
                    lease,
                    parent,
                }
            }
            Some(GrantAction::List) => Op::List {},
            Some(GrantAction::Show { id }) => {
                let (parent, lease) = client.proof(job, &id)?;
                Op::Show {
                    grant: id,
                    lease,
                    parent,
                }
            }
            None => match job {
                Some(parent) => Op::Request {
                    parent: parent.to_owned(),
                    lease: client.lease(parent)?,
                    profile: args.profile,
                    repos: args.repos,
                    harness: args.harness,
                    max_ttl: args.max_ttl,
                    mode: args.mode,
                    what: args.what,
                    why: args.why,
                    command: args.command,
                },
                // Refused as everywhere: only a job names a command.
                None if !args.command.is_empty() => {
                    grant::scope::named_command(args.command, None)?;
                    return Err(CyError::internal("a command without a job"));
                }
                None => Op::Grant {
                    subject: args.subject.unwrap_or_default(),
                    profile: args.profile,
                    repos: args.repos,
                    harness: args.harness,
                    max_ttl: args.max_ttl,
                    mode: args.mode,
                    what: args.what,
                    why: args.why,
                },
            },
        },
        _ => return Err(CyError::internal("unreachable command")),
    };
    let report = client.report(&op)?;
    // Hand over a new or decided request at once; the timer takes the rest. A withdrawn grant's
    // answer does not say whether it had a request.
    let news = match &op {
        Op::Show { .. } | Op::List {} => false,
        Op::End { .. } => report.json["ended"] == true,
        _ => report.json["request"].is_string(),
    };
    if news {
        Carry::new(client, job)?.after().await;
    }
    Ok(report)
}

/// `cy grant wait` on a privileged box: `cy-priv` looks, this process waits.
async fn client_wait(
    client: &privileged::client::Client,
    job: Option<&str>,
    id: &str,
    timeout: i64,
) -> CyResult<Report> {
    use grant::wait::{Look, wait_with};
    let (parent, lease) = client.proof(job, id)?;
    let op = match (parent, lease) {
        // Its own grant was decided before the job started.
        (None, Some(lease)) => {
            return client.report(&Op::Show {
                grant: id.to_owned(),
                lease: Some(lease),
                parent: None,
            });
        }
        (parent, lease) => Op::WaitState {
            grant: id.to_owned(),
            parent,
            lease,
        },
    };
    let look = async || {
        let report = client.report(&op)?;
        // `expired` here ran out between two looks at the state; the next one says so.
        Ok(match report.json["state"].as_str() {
            Some("pending" | "expired") => Look::Pending(report),
            _ => Look::Decided(report),
        })
    };
    let hub = Carry::new(client, job)?;
    let report = wait_with(look, timeout, &hub).await?;
    if report.json["request"].is_string() && report.json["state"] != "pending" {
        hub.after().await;
    }
    Ok(report)
}

fn plugin_error(e: plugins::cli::CyError) -> CyError {
    let mut out = CyError::new("plugin.session", e.message).exit(e.exit);
    out.hint = e.hint;
    out
}

/// Opens a session with the installed third-party plugins, so their compensators are registered
/// (their processes start only if a journal row needs them).
async fn plugin_session(
    app: &App,
    journal: std::sync::Arc<cylinder_core::Journal>,
) -> CyResult<plugins::Session> {
    plugins::cli::kernel_session(Some(&app.config.dir), &app.state_dir, journal)
        .await
        .map_err(plugin_error)
}

/// The lifecycle backstop every non-hot command runs first.
///
/// # Errors
///
/// The plugin session, host or journal fails.
pub(crate) async fn maintain(app: &App) -> CyResult<Option<grant::Maintenance>> {
    let Some(journal) = app.existing_journal()? else {
        return Ok(None);
    };
    let session = plugin_session(app, journal).await?;
    let host = match Host::start(app).await {
        Ok(host) => host,
        Err(e) => {
            session.close().await;
            return Err(e);
        }
    };
    let out = grant::maintain(app, &host).await;
    host.stop().await;
    session.close().await;
    out.map(Some)
}

/// [`maintain`], and a sync when there is news for the hub: for commands that do not sync
/// themselves. `cy-priv` runs only [`maintain`]: it never calls the hub.
async fn maintain_and_sync(app: &App) -> CyResult<Option<grant::Maintenance>> {
    let done = maintain(app).await?;
    sync_after(app, false).await;
    Ok(done)
}

async fn non_hot(app: &App, command: Command) -> CyResult<Report> {
    let maintenance = maintain(app).await?;
    match command {
        Command::Gc => Ok(gc(app, maintenance)),
        Command::Doctor { offline } => doctor(app, offline).await,
        Command::Grant(args) => grant_command(app, args).await,
        Command::Approve {
            id,
            reason,
            scope,
            only,
        } => {
            redact::disable_core_dumps();
            let only = (!only.is_empty()).then_some(only);
            approve_command(app, &id, reason, grant::Choice { scope, only })
        }
        Command::Deny { id, note, reason } => {
            redact::disable_core_dumps();
            if let Some(reason) = reason {
                return grant::deny(app, &id, grant::DecidedBy::Orchestrator, Some(&reason));
            }
            approve::deny_here(app, &id, note.as_deref())
        }
        Command::Passphrase {
            action: PassphraseAction::Set,
        } => passphrase_set(app),
        Command::Github { action } => {
            redact::disable_core_dumps();
            github_command(app, action).await
        }
        Command::Policy(PolicyCommand::Status { projects, offline }) => {
            commands::policy::status(app, &projects, offline).await
        }
        Command::Policy(PolicyCommand::Check {
            capabilities,
            project,
            reason,
            role,
        }) => {
            commands::policy::check(
                app,
                &capabilities,
                project.as_deref(),
                reason.as_deref(),
                role,
            )
            .await
        }
        Command::K8s(command) => {
            use commands::k8s::K8sAction;
            let (cluster, action) = match command {
                K8sCommand::Manifest { cluster, namespace } => {
                    (cluster, K8sAction::Manifest { namespace })
                }
                K8sCommand::Import { cluster, namespace } => {
                    (cluster, K8sAction::Import { namespace })
                }
                K8sCommand::Check { cluster } => (cluster, K8sAction::Check),
                K8sCommand::Kubeconfig {
                    cluster,
                    out,
                    role,
                    duration_secs,
                } => (
                    cluster,
                    K8sAction::Kubeconfig {
                        out,
                        role,
                        duration_secs,
                    },
                ),
            };
            redact::disable_core_dumps();
            commands::k8s::k8s(app, &cluster, action).await
        }
        Command::SshKeys(SshKeysCommand::Generate { name }) => {
            commands::k8s::ssh_keys(app, name, false).await
        }
        Command::SshKeys(SshKeysCommand::Register { name }) => {
            redact::disable_core_dumps();
            commands::k8s::ssh_keys(app, name, true).await
        }
        Command::Policy(PolicyCommand::Accept { project }) => {
            redact::disable_core_dumps();
            commands::policy::accept(app, &project).await
        }
        _ => Err(CyError::internal("unreachable command")),
    }
}

async fn grant_command(app: &App, args: GrantArgs) -> CyResult<Report> {
    match args.action {
        Some(GrantAction::Wait { id, timeout }) => {
            grant::wait::wait(app, &id, timeout, &HubSync(app)).await
        }
        Some(GrantAction::Resume { id }) => grant::resume(app, &id).await,
        Some(GrantAction::End { id }) => {
            let host = Host::start(app).await?;
            let out = grant::end(app, &host, &id, "ended by request").await;
            host.stop().await;
            out
        }
        Some(GrantAction::List) => grant::list_report(app),
        Some(GrantAction::Show { id }) => {
            let journal = app.journal()?;
            Ok(grant::result(app, &grant::get(&journal, &id)?))
        }
        None => {
            grant::request(
                app,
                NewGrant {
                    subject: args.subject.unwrap_or_default(),
                    profile: args.profile,
                    repos: args.repos,
                    harness: args.harness,
                    max_ttl: args.max_ttl,
                    mode: args.mode,
                    requester: None,
                    caller: None,
                    what: args.what,
                    why: args.why,
                    command: args.command,
                },
            )
            .await
        }
    }
}

fn approve_command(
    app: &App,
    id: &str,
    reason: Option<String>,
    choice: grant::Choice,
) -> CyResult<Report> {
    let journal = app.journal()?;
    grant::get(&journal, id)?;
    if let Some(reason) = reason {
        return approve::approve_with(app, id, &approve::Evidence::Reason(reason), choice);
    }
    approve::approve_here(app, id, choice)
}

fn passphrase_set(app: &App) -> CyResult<Report> {
    let no_tty = || {
        CyError::new("approval.no_tty", "setting the passphrase needs a terminal")
            .exit(EXIT_PENDING)
    };
    let first = approve::read_tty_passphrase("new owner passphrase: ")?.ok_or_else(no_tty)?;
    let second = approve::read_tty_passphrase("again: ")?.ok_or_else(no_tty)?;
    if first != second {
        return Err(CyError::new("approval.mismatch", "the passphrases differ"));
    }
    if first.expose().chars().count() < 8 {
        return Err(CyError::new("approval.weak", "use at least 8 characters"));
    }
    app.rootstore().set_passphrase(&first)?;
    let note = approve::uses_presence(app)?.then_some(
        "this Mac confirms owner actions with Touch ID or the account password; the passphrase is \
         used only for remote boxes you set up from here",
    );
    app.journal()?.store().write(|tx| {
        tx.audit(
            &cylinder_core::Cause::new(grant::KERNEL),
            "approval.passphrase.set",
            "owner",
            &json!({}),
        )
    })?;
    Ok(Report::ok(
        json!({ "set": true, "note": note }),
        note.map_or_else(
            || "owner passphrase set".to_owned(),
            |n| format!("owner passphrase set\nnote: {n}"),
        ),
    ))
}

/// The remote box `cy github …` works for, with the owner key unsealed, or `None` for this box.
fn remote(
    app: &App,
    box_name: &str,
    ssh: Option<String>,
    passphrase_file: Option<PathBuf>,
) -> CyResult<Option<oauth::Remote>> {
    let Some(host) = crate::boxes::remote_host(app, box_name, ssh)? else {
        return Ok(None);
    };
    let key = crate::boxes::owner_key(
        app,
        passphrase_file,
        &format!("sign a request to box {box_name}"),
    )?;
    Ok(Some(oauth::Remote { host, key }))
}

async fn github_command(app: &App, action: GithubAction) -> CyResult<Report> {
    match action {
        GithubAction::Import {
            box_name,
            metadata,
            key,
            user_token,
            force,
        } => oauth::import(
            app,
            &box_name,
            &metadata,
            &key,
            user_token.as_deref(),
            force,
        ),
        GithubAction::Setup {
            box_name,
            org,
            open,
            port,
            ssh,
            passphrase_file,
        } => {
            let remote = remote(app, &box_name, ssh, passphrase_file)?;
            oauth::setup(app, &box_name, org.as_deref(), open, port, remote).await
        }
        GithubAction::Login {
            box_name,
            open,
            force,
            ssh,
            passphrase_file,
        } => {
            let remote = remote(app, &box_name, ssh, passphrase_file)?;
            oauth::login(app, &box_name, open, force, remote).await
        }
        GithubAction::Rotate {
            box_name,
            key,
            ssh,
            passphrase_file,
        } => {
            let remote = remote(app, &box_name, ssh, passphrase_file)?;
            oauth::rotate(app, &box_name, &key, remote).await
        }
        GithubAction::Status => oauth::status(app),
    }
}

/// The `cy gc` report. Besides the journal's garbage collection, it removes the secrets
/// directories no live `cy run` holds (left by a killed run).
pub(crate) fn gc(app: &App, maintenance: Option<grant::Maintenance>) -> Report {
    let m = maintenance.unwrap_or_default();
    let report = &m.gc;
    let secrets = delivery::sweep(&app.workspace_root(), |g| app.run_dir(g));
    let clean = secrets.failed.is_empty()
        && m.not_taken_back.is_empty()
        && report
            .fibers
            .iter()
            .all(|f| f.missing.is_empty() && f.failed == 0 && f.refused == 0);
    let json = json!({
        "state_dir": app.state_dir,
        "clean": clean,
        "gc": report,
        "reaped": m.reaped,
        "orphaned": m.orphaned,
        "expired": m.expired,
        "secrets": secrets,
        "taken_back": m.taken_back,
        "not_taken_back": m.not_taken_back,
    });
    let mut text = format!(
        "gc: {} expired, {} resumed, {} recovered, {} reaped, {} secrets dir(s) removed",
        report.expired,
        report.resumed,
        report.recovered,
        m.reaped.len(),
        secrets.removed.len()
    );
    if m.taken_back > 0 {
        let _ = write!(text, ", {} access(es) taken back", m.taken_back);
    }
    for left in &m.not_taken_back {
        let _ = write!(text, "\n  {left}");
    }
    for f in &secrets.failed {
        let _ = write!(
            text,
            "\n  {}: secrets dir {} not removed: {}",
            f.grant,
            f.path.display(),
            f.error
        );
    }
    for f in &report.fibers {
        if !f.missing.is_empty() {
            let _ = write!(
                text,
                "\n  {}: left open, no compensator for {}",
                f.fiber,
                f.missing.join(", ")
            );
        }
        if f.failed > 0 {
            let _ = write!(
                text,
                "\n  {}: {} compensation(s) failed; run cy doctor",
                f.fiber, f.failed
            );
        }
        if f.refused > 0 {
            let _ = write!(
                text,
                "\n  {}: {} untrusted row(s) refused",
                f.fiber, f.refused
            );
        }
    }
    Report::with(
        if clean {
            Outcome::Ok
        } else {
            Outcome::Problems
        },
        json,
        text,
    )
}

fn broad_gh_login() -> bool {
    std::process::Command::new("gh")
        .args(["auth", "token"])
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The `cy doctor` report.
///
/// # Errors
///
/// The journal, host or plugin session fails.
pub(crate) async fn doctor(app: &App, offline: bool) -> CyResult<Report> {
    // Without state, boot without a journal so doctor creates none.
    let journal = app.existing_journal()?;
    let host = Host::boot(app, journal.clone()).await?;
    let extra = commands::policy::doctor_extra(app, &host, journal.as_deref()).await;
    let Some(journal) = journal else {
        host.stop().await;
        let fresh = cylinder_core::journal::JournalReport {
            audit_records: Some(0),
            ..Default::default()
        };
        return Ok(doctor_report(app, &fresh, None, &extra));
    };
    let session = match plugin_session(app, journal.clone()).await {
        Ok(session) => session,
        Err(e) => {
            host.stop().await;
            return Err(e);
        }
    };
    let report = journal.report();
    session.close().await;
    let report = report?;
    let github = if offline || app.rootstore().app()?.is_none() {
        None
    } else {
        Some(match host.github() {
            Ok(g) => g
                .health()
                .await
                .unwrap_or_else(|e| json!({ "reachable": false, "error": e.message })),
            Err(e) => json!({ "reachable": false, "error": e.message }),
        })
    };
    host.stop().await;
    Ok(doctor_report(app, &report, github.as_ref(), &extra))
}

#[expect(
    clippy::too_many_lines,
    reason = "one report: JSON and its text rendering side by side"
)]
fn doctor_report(
    app: &App,
    report: &cylinder_core::journal::JournalReport,
    github: Option<&serde_json::Value>,
    extra: &commands::policy::Extra,
) -> Report {
    let keychain = crate::secrets::root::status(&app.state_dir);
    let me = crate::hardening::check();
    // An unhardened cy is a problem on every Mac; the box is unhealthy once it relies on it (a
    // Keychain root exists).
    let exposed = me.hardened == Some(false) && keychain.root != "file";
    let healthy = report.healthy() && extra.healthy() && !exposed;
    let mut warnings: Vec<String> = grant::separation_warning()
        .map(str::to_owned)
        .into_iter()
        .collect();
    if extra.plugins_in_grants && !app.is_privileged() {
        warnings.push(plugins::kinds::ADVISORY.to_owned());
    }
    // `cylinder` has no gh login, and `cy-priv` runs no program from the caller's PATH.
    if !app.is_privileged() && broad_gh_login() {
        warnings.push(
            "the owner's broad gh login answers `gh auth token`: grants are not narrow while it \
             is reachable on this box"
                .to_owned(),
        );
    }
    if let Some(g) = &github
        && g["clock_skew_warning"].as_bool() == Some(true)
    {
        warnings.push(format!(
            "clock skew against GitHub is {} ms",
            g["clock_skew_ms"].as_i64().unwrap_or_default()
        ));
    }
    let separation = if app.is_privileged() {
        "cylinder-user"
    } else {
        keychain.separation()
    };
    // Whether jobs run as a user of their own, separate from the orchestrators.
    let jobs =
        privileged::active().map(|roots| privileged::jobs(&app.config.privileged, &roots.passwd));
    if let Some(w) = jobs.as_ref().and_then(|j| j.warning.clone()) {
        warnings.push(w);
    }
    if let Some(p) = &keychain.problem {
        warnings.push(format!("keychain root: {p}"));
    }
    if me.hardened == Some(false) {
        warnings.push(format!(
            "this cy is not hardened ({}): `cy keychain init|migrate|trust`, `cy bind add|remove` \
             and `cy exec` refuse to run; use a cy built with nix or sign this one with `{}`",
            me.problem.as_deref().unwrap_or("unknown reason"),
            crate::hardening::SIGN_SCRIPT
        ));
    }
    // Secrets directories a killed `cy run` left behind (on macOS they are on disk).
    let leftover_secrets = delivery::leftovers(&app.workspace_root(), |g| app.run_dir(g));
    if !leftover_secrets.is_empty() {
        warnings.push(format!(
            "{} secrets dir(s) left by a `cy run` that did not exit cleanly ({}); run `cy gc` to \
             remove them",
            leftover_secrets.len(),
            leftover_secrets
                .iter()
                .map(|l| l.grant.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    // On a Mac: how owner actions are confirmed, and how to stop needing a passphrase. Never
    // switched here; the owner runs the command.
    let mac = cfg!(target_os = "macos") && !app.is_privileged();
    let owner_hint = (mac && keychain.owner_factor == "passphrase")
        .then(|| match keychain.owner.as_str() {
            "file" => Some(
                "`cy keychain migrate --owner-key` moves the owner key into the Keychain; owner \
                 actions are then confirmed with Touch ID or the account password instead of a \
                 passphrase",
            ),
            "none" if keychain.root == "file" && !keychain.plain_file => Some(
                "`cy keychain init` sets this Mac up with its keys in the Keychain and no \
                 passphrase",
            ),
            _ => None,
        })
        .flatten();
    let app_info = app.rootstore().app().ok().flatten();
    let mut json = json!({
        "state_dir": app.state_dir,
        "healthy": healthy,
        "journal": report,
        "separation": separation,
        "owner_factor": keychain.owner_factor,
        "owner_hint": owner_hint,
        "keychain": keychain,
        "cy": me,
        "github": { "app": app_info, "online": github },
        "warnings": warnings,
        "leftover_secrets": leftover_secrets,
    });
    if let Some(j) = &jobs {
        json["jobs"] = json!(j.kind);
        json["worker"] = json!(j.worker);
    }
    if let (Some(json), serde_json::Value::Object(more)) = (json.as_object_mut(), extra.json()) {
        json.extend(more);
    }
    let counts = |m: &std::collections::BTreeMap<String, usize>| {
        if m.is_empty() {
            "none".to_owned()
        } else {
            m.iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" ")
        }
    };
    let mut text = format!(
        "state: {}\nfibers: {}\neffects: {}\n",
        app.state_dir.display(),
        counts(&report.fibers),
        counts(&report.effects)
    );
    match (&report.audit_break, report.audit_records) {
        (Some(b), _) => {
            let _ = writeln!(text, "audit: {b}");
        }
        (None, Some(n)) => {
            let _ = writeln!(text, "audit: {n} records, chain intact");
        }
        (None, None) => text.push_str("audit: unknown\n"),
    }
    let refs = |title: &str, refs: &[cylinder_core::journal::EffectRef], text: &mut String| {
        for r in refs {
            let detail = r
                .detail
                .as_deref()
                .map_or(String::new(), |d| format!(": {d}"));
            let _ = writeln!(
                text,
                "{title}: effect {} (kind {}, fiber {}, {}){detail}",
                r.id, r.kind, r.fiber, r.state
            );
        }
    };
    refs(
        "missing compensator",
        &report.missing_compensators,
        &mut text,
    );
    refs("refused", &report.refused, &mut text);
    refs("failed", &report.failed, &mut text);
    let _ = writeln!(text, "separation: {separation}");
    match me.hardened {
        Some(true) => {
            let _ = writeln!(
                text,
                "cy: hardened (cdhash {})",
                me.cdhash.as_deref().unwrap_or("unknown")
            );
        }
        Some(false) => {
            let _ = writeln!(
                text,
                "cy: not hardened ({})",
                me.problem.as_deref().unwrap_or("unknown reason")
            );
        }
        None => {}
    }
    if mac {
        let _ = writeln!(
            text,
            "owner: confirmed by {} (owner key: {})",
            keychain.owner_factor, keychain.owner
        );
        if let Some(h) = owner_hint {
            let _ = writeln!(text, "hint: {h}");
        }
    }
    if let Some(j) = &jobs {
        match &j.worker {
            Some(w) => {
                let _ = writeln!(text, "jobs: {} (worker {w})", j.kind);
            }
            None => {
                let _ = writeln!(text, "jobs: {}", j.kind);
            }
        }
    }
    match &app_info {
        Some(a) => {
            let _ = writeln!(
                text,
                "github: App {} ({}) for box `{}`",
                a.slug, a.app_id, a.box_name
            );
        }
        None => text.push_str("github: no App on this box\n"),
    }
    if let Some(g) = &github {
        let _ = writeln!(
            text,
            "github online: status {}, clock skew {} ms, rate limit remaining {}",
            g["status"], g["clock_skew_ms"], g["ratelimit_remaining"]
        );
    }
    extra.write(&mut text);
    for w in &warnings {
        let _ = writeln!(text, "warning: {w}");
    }
    text.push_str(if healthy { "ok" } else { "problems found" });
    Report::with(
        if healthy {
            Outcome::Ok
        } else {
            Outcome::Problems
        },
        json,
        text,
    )
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }
}
