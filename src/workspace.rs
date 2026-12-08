//! Grant workspaces (W-1, W-2) and the `workspace-fs` plugin that undoes them.
//!
//! A workspace is a `0700` directory named after the grant:
//!
//! ```text
//! <root>/<grant>/
//!   env        sh-sourceable: paths and settings only, never a secret value
//!   bin/gh     the gh shim (execs `cy gh-shim`)
//!   hooks/*    one wrapper per git hook: cylinder's step, then the repository's own hook
//!   lease      this job's lease token (a job identifies itself with it)
//! ```
//!
//! Git is configured only through `GIT_CONFIG_*` entries, so no repository file is written.

use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use cylinder_core::{BoxError, Ctx, EffectKind, Inject, Journal, Name, Plugin};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::app::App;
use crate::fsutil;
use crate::output::{CyError, CyResult};
use crate::plugins::native::NoConfig;

/// The journaled removal of a grant's workspace, token cache and run lock.
pub struct GrantFiles;

/// The removal's payload: nothing; the target is the fiber record's grant name under fixed roots.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoPayload {}

impl EffectKind for GrantFiles {
    const KIND: &'static str = "cylinder.grant-files";
    const VERSION: u32 = 1;
    type Payload = NoPayload;
    type Handle = NoPayload;
}

/// What the plugin injects.
#[derive(Inject)]
pub struct WorkspaceDeps {
    journal: Arc<Journal>,
}

/// The `workspace-fs` plugin: registers the compensator that removes grant files.
pub struct WorkspacePlugin;

impl Plugin for WorkspacePlugin {
    const NAME: &'static str = "workspace-fs";
    type Config = NoConfig;
    type Deps = WorkspaceDeps;

    fn apply(
        ctx: Ctx,
        _config: NoConfig,
        deps: WorkspaceDeps,
    ) -> impl std::future::Future<Output = Result<(), BoxError>> + Send {
        deps.journal
            .compensator::<GrantFiles, _, _>(&ctx, |c| async move {
                let grant = c
                    .fiber
                    .record
                    .get("grant")
                    .and_then(serde_json::Value::as_str)
                    .ok_or("grant record has no grant id")?;
                let name = Name::new(grant)?;
                for role in ["workspaces", "tokens", "run"] {
                    let path = c.roots.join(role, &name)?;
                    match std::fs::remove_dir_all(&path) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => return Err(format!("{}: {e}", path.display()).into()),
                    }
                }
                Ok(())
            });
        std::future::ready(Ok(()))
    }
}

/// Everything a workspace is built from.
#[derive(Debug, Clone)]
pub struct Spec {
    /// The grant id.
    pub grant: String,
    /// The job (grant subject).
    pub job: String,
    /// The agent harness.
    pub harness: String,
    /// The box.
    pub box_name: String,
    /// The developer's name.
    pub name: String,
    /// The developer's email.
    pub email: String,
    /// The agent signing key, if any.
    pub signing_key: Option<PathBuf>,
    /// The git host URL (`https://github.com`).
    pub git_url: String,
    /// The git host name (`github.com`).
    pub git_host: String,
}

impl Spec {
    /// The `Agent:` attribution value: `<job> (<harness>, <box>)`.
    #[must_use]
    pub fn agent(&self) -> String {
        format!("{} ({}, {})", self.job, self.harness, self.box_name)
    }
}

/// Single-quotes `s` for sh.
#[must_use]
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The stable path workspaces run `cy` by: `[workspace] cy`, else (under `cy-priv`) the system
/// profile's `cy`, else the first `cy` on `PATH` (outside `/nix/store`) that resolves to this
/// binary, else this binary.
#[must_use]
pub fn stable_cy(app: &App) -> PathBuf {
    if let Some(cy) = &app.config.workspace.cy {
        return cy.clone();
    }
    if crate::privileged::active().is_some() {
        return PathBuf::from(crate::privileged::STABLE_CY);
    }
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("cy"));
    let real = std::fs::canonicalize(&exe).unwrap_or_else(|_| exe.clone());
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .map(|d| d.join("cy"))
        .find(|c| !c.starts_with("/nix/store") && std::fs::canonicalize(c).is_ok_and(|r| r == real))
        .unwrap_or(exe)
}

/// Git hook names a workspace wraps (`fsmonitor-watchman` is left out: it is not a hook git runs
/// unless configured).
pub const HOOKS: &[&str] = &[
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-auto-gc",
    "post-rewrite",
    "post-index-change",
    "reference-transaction",
    "sendemail-validate",
    "push-to-checkout",
];

const CHAIN: &str = r#"own=$(cd "$(dirname "$0")" && pwd -P)
repo_hooks=$(env -u GIT_CONFIG_COUNT git rev-parse --git-path hooks 2>/dev/null) || repo_hooks=
run_repo_hook() {
  [ -n "$repo_hooks" ] && [ -x "$repo_hooks/$hook" ] || return 0
  [ "$(cd "$repo_hooks" 2>/dev/null && pwd -P)" = "$own" ] && return 0
  "$repo_hooks/$hook" "$@"
}
"#;

fn hook_script(name: &str, spec: &Spec, cy: &Path) -> String {
    let mut s = format!(
        "#!/bin/sh\n# cylinder workspace hook for grant {}: cylinder's step, then the repository's own hook.\nhook={name}\n{CHAIN}",
        spec.grant
    );
    match name {
        "prepare-commit-msg" => {
            let _ = writeln!(
                s,
                "git interpret-trailers --in-place --if-exists addIfDifferent --trailer {} \"$1\" || exit 1\nrun_repo_hook \"$@\"",
                sh_quote(&format!("Agent: {}", spec.agent()))
            );
        }
        "pre-push" => {
            let _ = writeln!(
                s,
                "input=$(mktemp) || exit 1\ntrap 'rm -f \"$input\"' EXIT\ncat > \"$input\"\n{} git-hook pre-push --grant {} \"$@\" < \"$input\" || exit 1\nrun_repo_hook \"$@\" < \"$input\"",
                sh_quote(&cy.display().to_string()),
                sh_quote(&spec.grant)
            );
        }
        _ => s.push_str("run_repo_hook \"$@\"\n"),
    }
    s
}

fn git_config(spec: &Spec, dir: &Path, cy: &Path) -> Vec<(String, String)> {
    let helper = format!(
        "!{} git-credential --grant {}",
        sh_quote(&cy.display().to_string()),
        spec.grant
    );
    let mut entries = vec![
        // Reset inherited helpers (keychain, gh, 1Password), then cylinder's, for this host only.
        ("credential.helper".to_owned(), String::new()),
        (format!("credential.{}.helper", spec.git_url), helper),
        (
            format!("credential.{}.useHttpPath", spec.git_url),
            "true".to_owned(),
        ),
        (
            format!("url.{}/.insteadOf", spec.git_url),
            format!("git@{}:", spec.git_host),
        ),
        (
            format!("url.{}/.insteadOf", spec.git_url),
            format!("ssh://git@{}/", spec.git_host),
        ),
        (
            "user.name".to_owned(),
            format!("{} (agent: {})", spec.name, spec.job),
        ),
        ("user.email".to_owned(), spec.email.clone()),
        (
            "core.hooksPath".to_owned(),
            dir.join("hooks").display().to_string(),
        ),
    ];
    match &spec.signing_key {
        Some(key) => entries.extend([
            ("gpg.format".to_owned(), "ssh".to_owned()),
            ("gpg.ssh.program".to_owned(), "ssh-keygen".to_owned()),
            ("user.signingkey".to_owned(), key.display().to_string()),
            ("commit.gpgsign".to_owned(), "true".to_owned()),
            ("tag.gpgsign".to_owned(), "true".to_owned()),
        ]),
        // Never fall through to a password-manager signer the owner configured globally.
        None => entries.extend([
            ("commit.gpgsign".to_owned(), "false".to_owned()),
            ("tag.gpgsign".to_owned(), "false".to_owned()),
        ]),
    }
    entries
}

/// The workspace environment (without `PATH`): paths and settings only.
#[must_use]
pub fn env(app: &App, spec: &Spec, cy: &Path) -> Vec<(String, String)> {
    let dir = app.workspace_dir(&spec.grant);
    let mut env = vec![
        ("CYLINDER_GRANT".to_owned(), spec.grant.clone()),
        ("CYLINDER_WORKSPACE".to_owned(), dir.display().to_string()),
    ];
    // On a privileged box the job's `cy` finds `cy-priv` through /etc/cylinder; it has no use
    // for (and no access to) the state directory.
    if !app.is_privileged() {
        env.extend([
            (
                "CYLINDER_STATE_DIR".to_owned(),
                app.state_dir.display().to_string(),
            ),
            (
                "CYLINDER_CONFIG_DIR".to_owned(),
                app.config.dir.display().to_string(),
            ),
        ]);
    }
    env.extend([
        (
            "CYLINDER_LEASE_FILE".to_owned(),
            dir.join("lease").display().to_string(),
        ),
        ("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned()),
        ("GH_PROMPT_DISABLED".to_owned(), "1".to_owned()),
        ("GH_NO_UPDATE_NOTIFIER".to_owned(), "1".to_owned()),
    ]);
    let config = git_config(spec, &dir, cy);
    env.push(("GIT_CONFIG_COUNT".to_owned(), config.len().to_string()));
    for (i, (k, v)) in config.into_iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{i}"), k));
        env.push((format!("GIT_CONFIG_VALUE_{i}"), v));
    }
    env
}

/// File modes of a workspace: private to the owner, or (on a privileged box) readable by the
/// agents group and writable only by `cylinder`.
#[derive(Debug, Clone, Copy)]
struct Modes {
    dir: u32,
    file: u32,
    exec: u32,
}

impl Modes {
    fn of(app: &App) -> Self {
        if app.is_privileged() {
            Self {
                dir: 0o750,
                file: 0o640,
                exec: 0o750,
            }
        } else {
            Self {
                dir: 0o700,
                file: 0o600,
                exec: 0o700,
            }
        }
    }
}

fn write_mode(path: &Path, text: &str, mode: u32) -> std::io::Result<()> {
    fsutil::write_atomic(path, text.as_bytes(), mode)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// Requires `root` to be a real directory (not a symlink), creating it (`0750`) when missing.
///
/// # Errors
///
/// `priv.symlink` when it is anything but a directory, or a filesystem error.
pub fn real_root(root: &Path) -> CyResult<()> {
    let io = |e: std::io::Error| CyError::new("workspace.io", format!("{}: {e}", root.display()));
    match std::fs::symlink_metadata(root) {
        Ok(meta) if meta.file_type().is_dir() => Ok(()),
        Ok(_) => Err(CyError::new(
            "priv.symlink",
            format!(
                "{} is not a directory (a symlink is refused)",
                root.display()
            ),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            use std::os::unix::fs::DirBuilderExt as _;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o750)
                .create(root)
                .map_err(io)?;
            real_root(root)
        }
        Err(e) => Err(io(e)),
    }
}

/// Creates the new directory `dir` with `mode` (never an existing one, never through a link).
/// Keeps the setgid bit a directory inherited from a setgid root, so what is created in it
/// belongs to the agents group too.
fn new_dir(dir: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
    std::fs::DirBuilder::new().mode(mode).create(dir)?;
    let setgid = std::fs::symlink_metadata(dir)?.mode() & 0o2000;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode | setgid))
}

/// Builds the workspace for `spec` with the job's `lease`. Returns its directory.
///
/// On a privileged box the root must be a real directory and the workspace must not exist yet;
/// nothing is created through a symlink.
///
/// # Errors
///
/// A filesystem error.
pub fn create(app: &App, spec: &Spec, lease: &str) -> CyResult<PathBuf> {
    let dir = app.workspace_dir(&spec.grant);
    let cy = stable_cy(app);
    let modes = Modes::of(app);
    let io = |e: std::io::Error| CyError::new("workspace.io", format!("{}: {e}", dir.display()));
    if app.is_privileged() {
        let root = dir
            .parent()
            .ok_or_else(|| CyError::internal("workspace has no root"))?;
        real_root(root)?;
        new_dir(&dir, modes.dir).map_err(io)?;
        new_dir(&dir.join("bin"), modes.dir).map_err(io)?;
        new_dir(&dir.join("hooks"), modes.dir).map_err(io)?;
    } else {
        if let Some(root) = dir.parent() {
            fsutil::private_dir(root).map_err(io)?;
        }
        fsutil::private_dir(&dir).map_err(io)?;
        fsutil::private_dir(&dir.join("bin")).map_err(io)?;
        fsutil::private_dir(&dir.join("hooks")).map_err(io)?;
    }
    let mut text = format!(
        "# cylinder workspace for grant {} - paths and settings only, no secrets.\n",
        spec.grant
    );
    for (k, v) in env(app, spec, &cy) {
        let _ = writeln!(text, "export {k}={}", sh_quote(&v));
    }
    let _ = writeln!(
        text,
        "export PATH={}:\"$PATH\"",
        sh_quote(&dir.join("bin").display().to_string())
    );
    write_mode(&dir.join("env"), &text, modes.file).map_err(io)?;
    write_mode(&dir.join("lease"), lease, modes.file).map_err(io)?;
    write_mode(
        &dir.join("bin").join("gh"),
        &format!(
            "#!/bin/sh\n# cylinder gh shim for grant {}\nexec {} gh-shim --grant {} -- \"$@\"\n",
            spec.grant,
            sh_quote(&cy.display().to_string()),
            sh_quote(&spec.grant)
        ),
        modes.exec,
    )
    .map_err(io)?;
    for name in HOOKS {
        write_mode(
            &dir.join("hooks").join(name),
            &hook_script(name, spec, &cy),
            modes.exec,
        )
        .map_err(io)?;
    }
    Ok(dir)
}
