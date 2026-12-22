//! Remote boxes over SSH (B-1 to B-3, H-2, H-5, H-6): the `boxes-ssh` plugin and the box registry
//! on the owner's machine.
//!
//! The plugin provides the `boxes` service: it runs the configured `ssh` program in batch mode
//! with the box's host and the box's `cy-priv` command (by default the box's sudo rule), and
//! writes one request to its stdin. Requests that change a box are signed with the owner signing
//! key ([`crate::privileged::signed`]), so the App key, the user token and the passphrase hash
//! pass once through SSH stdin and are written only into the box's root store.
//!
//! The registry (`boxes` table) remembers each remote box's host, age recipient and the public
//! description of its GitHub App - never a key or token.

use std::io::{Read as _, Write as _};
use std::process::{Command, Stdio};
use std::sync::Arc;

use cylinder_core::{BoxError, Cause, Ctx, Journal, Plugin, Service as _};
use ed25519_dalek::SigningKey;
use rusqlite::{OptionalExtension as _, params};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::app::App;
use crate::host::Host;
use crate::output::{CyError, CyResult, Report};
use crate::privileged::request::{self, Op};
use crate::privileged::signed::{self, Action};
use crate::rootstore::AppInfo;
use crate::secrets::identity::{self, PassphraseInput};

/// The plugin name (and audit attribution).
pub const PLUGIN: &str = "boxes-ssh";

fn default_ssh() -> String {
    "ssh".to_owned()
}

fn default_remote() -> Vec<String> {
    crate::privileged::default_command()
}

fn default_timeout() -> u32 {
    10
}

/// `[plugins.boxes-ssh.config]`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoxesConfig {
    /// The ssh program, run with the owner's own environment (their SSH agent).
    #[serde(default = "default_ssh")]
    pub ssh: String,
    /// The command run on the box: its sudo rule for `cy-priv`.
    #[serde(default = "default_remote")]
    pub remote: Vec<String>,
    /// `ConnectTimeout` in seconds.
    #[serde(default = "default_timeout")]
    pub connect_timeout_secs: u32,
}

impl Default for BoxesConfig {
    fn default() -> Self {
        Self {
            ssh: default_ssh(),
            remote: default_remote(),
            connect_timeout_secs: default_timeout(),
        }
    }
}

/// The `boxes` service: one request to a box's `cy-priv` over SSH stdin.
#[derive(Debug, Clone)]
pub struct BoxesSsh {
    cfg: BoxesConfig,
}

impl cylinder_core::Service for BoxesSsh {
    const NAME: &'static str = "boxes";
}

/// Refuses a host that ssh could read as an option or that carries odd characters.
fn check_host(host: &str) -> CyResult<()> {
    let ok = !host.is_empty()
        && host.len() <= 253
        && !host.starts_with('-')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'@' | b':'));
    if ok {
        Ok(())
    } else {
        Err(CyError::new(
            "boxes.bad_host",
            format!("`{host}` is not an SSH host name"),
        ))
    }
}

impl BoxesSsh {
    /// Sends `op` to the box at `host` and returns its answer.
    ///
    /// # Errors
    ///
    /// `boxes.unreachable` when ssh or `cy-priv` gives no answer; the box's own error otherwise.
    pub fn call(&self, host: &str, op: &Op) -> CyResult<Report> {
        check_host(host)?;
        let mut child = Command::new(&self.cfg.ssh)
            .args([
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                &format!("ConnectTimeout={}", self.cfg.connect_timeout_secs),
                host,
                "--",
            ])
            .args(&self.cfg.remote)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                CyError::new(
                    "boxes.unreachable",
                    format!("cannot run {}: {e}", self.cfg.ssh),
                )
            })?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&request::encode(op));
        }
        let mut out = Vec::new();
        if let Some(mut stdout) = child.stdout.take() {
            let _ = stdout.read_to_end(&mut out);
        }
        let mut err = String::new();
        if let Some(mut stderr) = child.stderr.take() {
            let _ = stderr.read_to_string(&mut err);
        }
        let status = child.wait().map_err(CyError::internal)?;
        if let Ok(answer) = serde_json::from_slice::<serde_json::Value>(&out) {
            return request::read_response(&answer);
        }
        let why = err
            .lines()
            .find(|l| !l.trim().is_empty())
            .map_or_else(|| status.to_string(), |l| l.trim().to_owned());
        Err(CyError::new(
            "boxes.unreachable",
            format!("could not reach box `{host}`: {why}"),
        )
        .hint("check `ssh <host>` and that the box runs cylinder's NixOS module"))
    }
}

/// The `boxes-ssh` plugin.
pub struct BoxesPlugin;

impl Plugin for BoxesPlugin {
    const NAME: &'static str = PLUGIN;
    type Config = BoxesConfig;
    type Deps = ();

    fn provides() -> &'static [&'static str] {
        &["boxes"]
    }

    fn apply(
        ctx: Ctx,
        config: BoxesConfig,
        (): (),
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        let result = ctx
            .provide(&BoxesSsh::key(), Arc::new(BoxesSsh { cfg: config }))
            .map_err(Into::into);
        std::future::ready(result)
    }
}

const TABLE: &str = "CREATE TABLE IF NOT EXISTS boxes (
    name TEXT PRIMARY KEY,
    host TEXT NOT NULL,
    recipient TEXT,
    app TEXT,
    added_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
)";

/// A remote box as the owner's machine remembers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// The box name.
    pub name: String,
    /// Its SSH host.
    pub host: String,
    /// Its age recipient.
    pub recipient: Option<String>,
    /// Its GitHub App (public description only).
    pub app: Option<AppInfo>,
}

/// The registry entry for `name`.
///
/// # Errors
///
/// A database error.
pub fn get(journal: &Journal, name: &str) -> CyResult<Option<Entry>> {
    let row = journal.store().read(|conn| {
        let exists: bool = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'boxes'",
                [],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if !exists {
            return Ok(None);
        }
        Ok(conn
            .query_row(
                "SELECT host, recipient, app FROM boxes WHERE name = ?1",
                [name],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?)
    })?;
    Ok(row.map(|(host, recipient, app)| Entry {
        name: name.to_owned(),
        host,
        recipient,
        app: app.and_then(|a| serde_json::from_str(&a).ok()),
    }))
}

/// Stores `entry` (inserting or updating) with an audit row `action`.
///
/// # Errors
///
/// A database error.
pub fn put(journal: &Journal, entry: &Entry, action: &str, now: i64) -> CyResult<()> {
    let app = entry
        .app
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(CyError::internal)?;
    journal.store().write(|tx| {
        let conn = tx.conn();
        conn.execute_batch(TABLE)?;
        conn.execute(
            "INSERT INTO boxes (name, host, recipient, app, added_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT (name) DO UPDATE SET host = ?2, recipient = ?3, app = ?4, updated_at = ?5",
            params![entry.name, entry.host, entry.recipient, app, now],
        )?;
        tx.audit(
            &Cause::new(PLUGIN),
            action,
            &entry.name,
            &json!({ "host": entry.host, "recipient": entry.recipient, "app": entry.app }),
        )
    })?;
    Ok(())
}

/// Forgets `name`, with an audit row.
///
/// # Errors
///
/// A database error.
pub fn forget(journal: &Journal, name: &str, data: &serde_json::Value) -> CyResult<()> {
    journal.store().write(|tx| {
        let conn = tx.conn();
        conn.execute_batch(TABLE)?;
        conn.execute("DELETE FROM boxes WHERE name = ?1", [name])?;
        tx.audit(&Cause::new(PLUGIN), "box.remove", name, data)
    })?;
    Ok(())
}

/// The owner signing key: from the Keychain root after the owner confirmed `purpose` in person
/// when this machine keeps it there, else unsealed with the owner's passphrase (from
/// `passphrase_file`, else the terminal).
///
/// # Errors
///
/// No key on this machine, no passphrase, a wrong one, or the owner did not confirm.
pub fn owner_key(
    app: &App,
    passphrase_file: Option<std::path::PathBuf>,
    purpose: &str,
) -> CyResult<SigningKey> {
    if crate::secrets::root::owner_in_keychain(&app.state_dir).map_err(secret_error)? {
        if passphrase_file.is_some() {
            return Err(secret_error(crate::secrets::Error::Usage(
                "this machine keeps the owner key in the Keychain and confirms it with Touch ID \
                 or the account password; drop --passphrase-file"
                    .to_owned(),
            )));
        }
        return crate::secrets::root::owner_signing_confirmed(
            &app.state_dir,
            app.presence.as_ref(),
            purpose,
        )
        .map_err(secret_error);
    }
    let input = PassphraseInput {
        file: passphrase_file,
    };
    let passphrase = input
        .read("Owner passphrase (signs the request to the box)", false)
        .map_err(secret_error)?;
    identity::unseal_owner_key(&app.state_dir, &passphrase).map_err(secret_error)
}

/// A secrets-path error as a command error.
#[must_use]
#[expect(
    clippy::needless_pass_by_value,
    reason = "used as `map_err(secret_error)`"
)]
pub fn secret_error(e: crate::secrets::Error) -> CyError {
    let exit = e.exit_code();
    CyError::new("secret.error", e.to_string()).exit(exit)
}

/// The `boxes` service of a running host.
///
/// # Errors
///
/// The plugin is disabled.
pub fn service(host: &Host) -> CyResult<Arc<BoxesSsh>> {
    host.ctx().service::<BoxesSsh>().ok_or_else(|| {
        CyError::new(
            "boxes.unavailable",
            "no `boxes` service: boxes-ssh is disabled",
        )
    })
}

/// Signs `action` for `name` and sends it to `host`.
///
/// # Errors
///
/// A transport error or the box's refusal.
pub fn send(
    app: &App,
    boxes: &BoxesSsh,
    key: &SigningKey,
    name: &str,
    host: &str,
    action: Action,
) -> CyResult<Report> {
    let op = signed::sign(key, name, app.clock.now_ms(), action)?;
    boxes.call(host, &op)
}

/// Where `cy github …` for box `name` runs: on the box at `ssh`, else on the registered host of
/// a box that is not this one, else here (`None`).
///
/// # Errors
///
/// A database error.
pub fn remote_host(app: &App, name: &str, ssh: Option<String>) -> CyResult<Option<String>> {
    if let Some(host) = ssh {
        check_host(&host)?;
        return Ok(Some(host));
    }
    if app.config.box_name.as_deref() == Some(name) {
        return Ok(None);
    }
    let Some(journal) = app.existing_journal()? else {
        return Ok(None);
    };
    Ok(get(&journal, name)?.map(|e| e.host))
}
