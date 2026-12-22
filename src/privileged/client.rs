//! The ordinary `cy` on a privileged box: it sends the commands that touch cylinder's state to
//! `cy-priv` and renders the answer.
//!
//! A box is privileged when it runs Linux (or a debug build has the test root) and
//! `/etc/cylinder/cylinder.toml` exists. The client reaches `cy-priv` through `[priv] command`
//! (default `sudo -n -u cylinder /run/current-system/sw/bin/cy-priv`), writes one request to its
//! stdin and reads one answer from its stdout; `cy-priv`'s stderr (and sudo's) reaches the user
//! as it is. A job's lease is read from its workspace.

use std::io::{Read as _, Write as _};
use std::process::{Command, Stdio};

use serde_json::Value;

use super::Roots;
use super::request::{self, Op};
use crate::output::{CyError, CyResult, Report};
use crate::redact::Secret;

/// How the client reaches `cy-priv`.
#[derive(Debug, Clone)]
pub struct Client {
    /// The fixed roots (for the workspaces and the config).
    pub roots: Roots,
    /// The command that runs `cy-priv`.
    pub command: Vec<String>,
}

/// A token `cy-priv` handed out.
pub struct Minted {
    /// The token.
    pub token: Secret,
    /// The username git sends with it.
    pub username: String,
}

/// The error for a command that does not go through `cy-priv` yet.
#[must_use]
pub fn unsupported(what: &str) -> CyError {
    CyError::new(
        "priv.unsupported",
        format!("`{what}` is not available on a box with the privileged interface"),
    )
    .hint(
        "cylinder's state belongs to the cylinder user here; grants, approving, denying, \
         `cy approvals sync`, gc, doctor, box identity, github status and policy accept go through cy-priv",
    )
}

impl Client {
    /// The client when this is a privileged box: Linux (or the debug test root) with
    /// `/etc/cylinder/cylinder.toml`. The `[priv] command` is read by [`Client::with_command`].
    #[must_use]
    pub fn detect() -> Option<Self> {
        if !(cfg!(target_os = "linux") || super::testing()) {
            return None;
        }
        let roots = Roots::fixed();
        roots.config_file().exists().then(|| Self {
            roots,
            command: super::default_command(),
        })
    }

    /// The same client with `command` (from `[priv] command`).
    #[must_use]
    pub fn with_command(mut self, command: Vec<String>) -> Self {
        self.command = command;
        self
    }

    /// Sends `op` to `cy-priv` and returns its raw answer.
    ///
    /// # Errors
    ///
    /// `priv.unreachable` when `cy-priv` cannot be run or answers nothing usable.
    pub fn call(&self, op: &Op) -> CyResult<Value> {
        let (program, args) = self
            .command
            .split_first()
            .ok_or_else(|| CyError::new("priv.unreachable", "[priv] command is empty"))?;
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| {
                CyError::new("priv.unreachable", format!("cannot run {program}: {e}"))
                    .hint("this box's sudo rule for cy-priv comes from cylinder's NixOS module")
            })?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&request::encode(op));
        }
        let mut out = Vec::new();
        if let Some(mut stdout) = child.stdout.take() {
            let _ = stdout.read_to_end(&mut out);
        }
        let status = child.wait().map_err(CyError::internal)?;
        serde_json::from_slice(&out).map_err(|_| {
            CyError::new(
                "priv.unreachable",
                format!("cy-priv gave no answer ({status})"),
            )
            .hint("is this user allowed to run cy-priv through sudo (the module's users)?")
        })
    }

    /// Sends `op` and turns the answer into a report or error.
    ///
    /// # Errors
    ///
    /// The error `cy-priv` answered, or `priv.unreachable`.
    pub fn report(&self, op: &Op) -> CyResult<Report> {
        request::read_response(&self.call(op)?)
    }

    /// The lease of `grant`, from its workspace (readable by the agents group).
    ///
    /// # Errors
    ///
    /// `priv.no_lease` when it cannot be read.
    pub fn lease(&self, grant: &str) -> CyResult<String> {
        request::check_grant(grant)?;
        let path = self.roots.workspaces.join(grant).join("lease");
        std::fs::read_to_string(&path)
            .map(|l| l.trim().to_owned())
            .map_err(|e| {
                CyError::new(
                    "priv.no_lease",
                    format!("cannot read this job's lease {}: {e}", path.display()),
                )
            })
    }

    /// What the job in `own` presents for grant `id`: `(parent, lease)`. Its own grant needs only
    /// the lease; another one is taken for one it asked for.
    ///
    /// # Errors
    ///
    /// `priv.no_lease` when the lease cannot be read.
    pub fn proof(&self, own: Option<&str>, id: &str) -> CyResult<(Option<String>, Option<String>)> {
        let Some(own) = own else {
            return Ok((None, None));
        };
        let lease = self.lease(own)?;
        Ok(((own != id).then(|| own.to_owned()), Some(lease)))
    }

    /// The token for `owner` (and `repo`, when known) under `grant`.
    ///
    /// # Errors
    ///
    /// No lease, or what `cy-priv` refused.
    pub fn mint(&self, grant: &str, owner: &str, repo: Option<&str>) -> CyResult<Minted> {
        let answer = self.call(&Op::Mint {
            grant: grant.to_owned(),
            lease: self.lease(grant)?,
            owner: owner.to_owned(),
            repo: repo.map(str::to_owned),
        })?;
        if answer.get("ok").and_then(Value::as_bool) != Some(true) {
            return Err(request::read_response(&answer).err().unwrap_or_else(|| {
                CyError::new("priv.bad_response", "cy-priv answered something unexpected")
            }));
        }
        let data = &answer["data"];
        let token = data["token"]
            .as_str()
            .filter(|t| !t.is_empty())
            .map(Secret::new)
            .ok_or_else(|| CyError::new("priv.bad_response", "cy-priv answered no token"))?;
        Ok(Minted {
            token,
            username: data["username"]
                .as_str()
                .unwrap_or("x-access-token")
                .to_owned(),
        })
    }

    /// The grant as this job sees it (`cy-priv`'s `show` with the job's lease).
    ///
    /// # Errors
    ///
    /// No lease, or what `cy-priv` refused.
    pub fn show(&self, grant: &str) -> CyResult<Value> {
        let report = self.report(&Op::Show {
            grant: grant.to_owned(),
            lease: Some(self.lease(grant)?),
            parent: None,
        })?;
        Ok(report.json)
    }
}
