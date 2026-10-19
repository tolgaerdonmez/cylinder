//! The `ssh-keys` provider: a box's own SSH authentication and signing keys (K-5).
//!
//! Keys are generated on the box (ed25519, in-process), the private halves stay in the key
//! directory with mode 0600 and are never printed or sent. Registering the public halves on the
//! owner's GitHub account is a `strong` action whatever the policy says; it runs through the
//! owner's existing `gh` login, registers each key once and is audited.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use cylinder_core::store::now_ms;
use cylinder_core::{Cause, Service, Store};
use rusqlite::params;
use serde::Serialize;
use serde_json::{Value, json};
use ssh_key::{Algorithm, HashAlg, LineEnding, PrivateKey, PublicKey};

use crate::kernel::{Approval, Kernel, Verdict};

const TABLE: &str = "CREATE TABLE IF NOT EXISTS ssh_key_registration (
    box TEXT NOT NULL,
    purpose TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    github_id INTEGER NOT NULL,
    title TEXT NOT NULL,
    status TEXT NOT NULL,
    factor TEXT NOT NULL,
    registered_at INTEGER NOT NULL,
    PRIMARY KEY (box, purpose)
)";

/// Why an ssh-keys operation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SshError {
    /// A bad argument (exit 2).
    #[error("{0}")]
    Usage(String),
    /// Anything else.
    #[error("{0}")]
    Failed(String),
}

fn failed(e: impl std::fmt::Display) -> SshError {
    SshError::Failed(e.to_string())
}

/// A box name: 1 to 40 of `[a-z0-9-]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxName(String);

impl BoxName {
    /// Parses a box name.
    ///
    /// # Errors
    ///
    /// [`SshError::Usage`] for anything else.
    pub fn parse(s: &str) -> Result<Self, SshError> {
        if (1..=40).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            Ok(Self(s.to_owned()))
        } else {
            Err(SshError::Usage(format!(
                "box name `{}` must be 1 to 40 of [a-z0-9-]",
                s.chars().take(80).collect::<String>()
            )))
        }
    }

    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The registration capability, `ssh-keys:<box>#register`.
    #[must_use]
    pub fn register_capability(&self) -> String {
        format!("ssh-keys:{}#register", self.0)
    }
}

/// What a key is for on GitHub.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Purpose {
    /// An authentication key (`git push`, `ssh`).
    Auth,
    /// A commit signing key.
    Signing,
}

impl Purpose {
    /// Both purposes, in order.
    pub const ALL: [Self; 2] = [Self::Auth, Self::Signing];

    /// `auth` or `signing`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auth => "auth",
            Self::Signing => "signing",
        }
    }

    fn endpoint(self) -> &'static str {
        match self {
            Self::Auth => "user/keys",
            Self::Signing => "user/ssh_signing_keys",
        }
    }
}

/// The verdict registration needs: at least `strong`, stricter if policy says so.
#[must_use]
pub fn register_verdict(decided: Verdict) -> Verdict {
    decided.stricter(Verdict::Strong)
}

/// One key on the box.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeyInfo {
    /// What it is for.
    pub purpose: Purpose,
    /// The private key file.
    pub path: PathBuf,
    /// The public key, OpenSSH format.
    pub public_key: String,
    /// `SHA256:…`.
    pub fingerprint: String,
    /// Whether this run created it.
    pub created: bool,
}

/// One registration outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Registration {
    /// What the key is for.
    pub purpose: Purpose,
    /// `registered` or `already-registered`.
    pub status: &'static str,
    /// The key's id on GitHub.
    pub github_id: u64,
    /// The key's title on GitHub.
    pub title: String,
    /// `SHA256:…`.
    pub fingerprint: String,
}

/// The `ssh-keys` service.
pub trait SshKeys: Send + Sync {
    /// The box name configured for this plugin, if any.
    fn default_box(&self) -> Option<String>;

    /// Generates the box's keys, or reports the existing ones.
    ///
    /// # Errors
    ///
    /// An unreadable or mismatched existing key, or a file system error.
    fn generate(&self, name: &BoxName) -> Result<Vec<KeyInfo>, SshError>;

    /// Registers the box's public keys on the owner's GitHub. Needs a `strong` approval.
    ///
    /// # Errors
    ///
    /// A missing factor, missing keys, a failed `gh` call or a store error.
    fn register(
        &self,
        store: &Store,
        cause: &Cause,
        name: &BoxName,
        approval: &Approval,
    ) -> Result<Vec<Registration>, SshError>;
}

impl Service for dyn SshKeys {
    const NAME: &'static str = "ssh-keys";
}

/// The first-party provider: files in a key directory, registration through `gh api`.
pub struct FileKeys {
    dir: Option<PathBuf>,
    gh: String,
    default_box: Option<String>,
}

fn key_paths(dir: &Path, name: &BoxName, purpose: Purpose) -> (PathBuf, PathBuf) {
    let private = dir.join(format!("cylinder_{}_{}", name.as_str(), purpose.as_str()));
    let mut public = private.clone().into_os_string();
    public.push(".pub");
    (private, PathBuf::from(public))
}

fn create_new(path: &Path, bytes: &[u8], mode: u32) -> Result<(), SshError> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
        .map_err(|e| failed(format!("{}: {e}", path.display())))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| failed(format!("{}: {e}", path.display())))
}

fn info(
    purpose: Purpose,
    path: PathBuf,
    public: &PublicKey,
    created: bool,
) -> Result<KeyInfo, SshError> {
    Ok(KeyInfo {
        purpose,
        path,
        public_key: public.to_openssh().map_err(failed)?,
        fingerprint: public.fingerprint(HashAlg::Sha256).to_string(),
        created,
    })
}

/// The `type base64` part of an OpenSSH public key line.
fn material(line: &str) -> Option<String> {
    let mut parts = line.split_whitespace();
    Some(format!("{} {}", parts.next()?, parts.next()?))
}

impl FileKeys {
    /// Keys in `dir` (`None`: no key directory known, every operation fails), registered through
    /// `gh`, for `default_box` when no box is named.
    #[must_use]
    pub fn new(dir: Option<PathBuf>, gh: String, default_box: Option<String>) -> Self {
        Self {
            dir,
            gh,
            default_box,
        }
    }

    fn dir(&self) -> Result<&Path, SshError> {
        self.dir
            .as_deref()
            .ok_or_else(|| failed("ssh-keys needs `dir` in its config when HOME is not set"))
    }

    fn existing(&self, name: &BoxName, purpose: Purpose) -> Result<Option<KeyInfo>, SshError> {
        let (private, public) = key_paths(self.dir()?, name, purpose);
        if !private.exists() {
            if public.exists() {
                return Err(failed(format!(
                    "{} exists without its private key; move it away first",
                    public.display()
                )));
            }
            return Ok(None);
        }
        let text = std::fs::read_to_string(&private)
            .map_err(|e| failed(format!("{}: {e}", private.display())))?;
        let key = PrivateKey::from_openssh(&text).map_err(|e| {
            failed(format!(
                "{}: not an OpenSSH private key: {e}",
                private.display()
            ))
        })?;
        if key.algorithm() != Algorithm::Ed25519 {
            return Err(failed(format!("{}: not an ed25519 key", private.display())));
        }
        let derived = key.public_key();
        if public.exists() {
            let line = std::fs::read_to_string(&public)
                .map_err(|e| failed(format!("{}: {e}", public.display())))?;
            let stored = PublicKey::from_openssh(line.trim())
                .map_err(|e| failed(format!("{}: {e}", public.display())))?;
            if stored.key_data() != derived.key_data() {
                return Err(failed(format!(
                    "{} does not match {}",
                    public.display(),
                    private.display()
                )));
            }
        } else {
            let line = derived.to_openssh().map_err(failed)?;
            create_new(&public, format!("{line}\n").as_bytes(), 0o644)?;
        }
        info(purpose, private, derived, false).map(Some)
    }

    fn gh(&self, args: &[&str]) -> Result<Vec<u8>, SshError> {
        let output = Command::new(&self.gh)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| failed(format!("cannot run `{}`: {e}", self.gh)))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
            return Err(failed(format!(
                "gh {} failed: {}",
                args.join(" "),
                first.chars().take(300).collect::<String>()
            )));
        }
        Ok(output.stdout)
    }

    /// Every key on the account for `purpose` (`gh api --paginate` may print several arrays).
    fn list(&self, purpose: Purpose) -> Result<Vec<Value>, SshError> {
        let out = self.gh(&["api", "--paginate", purpose.endpoint()])?;
        let mut keys = Vec::new();
        for page in serde_json::Deserializer::from_slice(&out).into_iter::<Value>() {
            match page.map_err(|e| failed(format!("gh printed something that is not JSON: {e}")))? {
                Value::Array(items) => keys.extend(items),
                other => {
                    return Err(failed(format!(
                        "gh api {} returned {} instead of a list",
                        purpose.endpoint(),
                        if other.is_object() {
                            "an object"
                        } else {
                            "a value"
                        }
                    )));
                }
            }
        }
        Ok(keys)
    }

    fn register_one(&self, name: &BoxName, key: &KeyInfo) -> Result<Registration, SshError> {
        let wanted = material(&key.public_key).ok_or_else(|| failed("malformed public key"))?;
        let title = format!("cylinder {} ({})", name.as_str(), key.purpose.as_str());
        let found = self.list(key.purpose)?.into_iter().find(|k| {
            k.get("key")
                .and_then(Value::as_str)
                .and_then(material)
                .is_some_and(|m| m == wanted)
        });
        let (status, entry) = if let Some(entry) = found {
            ("already-registered", entry)
        } else {
            let out = self.gh(&[
                "api",
                "-X",
                "POST",
                key.purpose.endpoint(),
                "-f",
                &format!("title={title}"),
                "-f",
                &format!("key={wanted}"),
            ])?;
            let entry: Value = serde_json::from_slice(&out)
                .map_err(|e| failed(format!("gh printed something that is not JSON: {e}")))?;
            ("registered", entry)
        };
        let github_id = entry
            .get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| failed("GitHub returned a key without an id"))?;
        Ok(Registration {
            purpose: key.purpose,
            status,
            github_id,
            title: entry
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or(&title)
                .to_owned(),
            fingerprint: key.fingerprint.clone(),
        })
    }
}

fn record(
    store: &Store,
    cause: &Cause,
    name: &BoxName,
    factor: &str,
    r: &Registration,
) -> cylinder_core::Result<()> {
    store.write(|tx| {
        tx.conn().execute_batch(TABLE)?;
        tx.conn().execute(
            "INSERT OR REPLACE INTO ssh_key_registration
                 (box, purpose, fingerprint, github_id, title, status, factor, registered_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                name.as_str(),
                r.purpose.as_str(),
                r.fingerprint,
                i64::try_from(r.github_id).unwrap_or(i64::MAX),
                r.title,
                r.status,
                factor,
                now_ms()
            ],
        )?;
        tx.audit(
            cause,
            "ssh-keys.register",
            name.as_str(),
            &json!({
                "purpose": r.purpose.as_str(),
                "fingerprint": r.fingerprint,
                "github_id": r.github_id,
                "status": r.status,
                "factor": factor,
            }),
        )
    })
}

impl SshKeys for FileKeys {
    fn default_box(&self) -> Option<String> {
        self.default_box.clone()
    }

    fn generate(&self, name: &BoxName) -> Result<Vec<KeyInfo>, SshError> {
        let dir = self.dir()?;
        {
            use std::os::unix::fs::DirBuilderExt as _;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|e| failed(format!("{}: {e}", dir.display())))?;
        }
        let mut out = Vec::new();
        for purpose in Purpose::ALL {
            if let Some(existing) = self.existing(name, purpose)? {
                out.push(existing);
                continue;
            }
            let (private, public) = key_paths(dir, name, purpose);
            let mut key =
                PrivateKey::random(&mut rand_core::OsRng, Algorithm::Ed25519).map_err(failed)?;
            key.set_comment(format!("cylinder {} {}", name.as_str(), purpose.as_str()));
            let text = key.to_openssh(LineEnding::LF).map_err(failed)?;
            create_new(&private, text.as_bytes(), 0o600)?;
            let line = key.public_key().to_openssh().map_err(failed)?;
            create_new(&public, format!("{line}\n").as_bytes(), 0o644)?;
            out.push(info(purpose, private, key.public_key(), true)?);
        }
        Ok(out)
    }

    fn register(
        &self,
        store: &Store,
        cause: &Cause,
        name: &BoxName,
        approval: &Approval,
    ) -> Result<Vec<Registration>, SshError> {
        Kernel::check_approval(Verdict::Strong, approval).map_err(failed)?;
        let factor = approval
            .factor
            .as_ref()
            .map(|f| f.factor.clone())
            .unwrap_or_default();
        let mut keys = Vec::new();
        for purpose in Purpose::ALL {
            keys.push(self.existing(name, purpose)?.ok_or_else(|| {
                failed(format!(
                    "box `{}` has no {} key yet; run `cy ssh-keys generate` first",
                    name.as_str(),
                    purpose.as_str()
                ))
            })?);
        }
        let mut out = Vec::new();
        for key in &keys {
            let r = self.register_one(name, key)?;
            record(store, cause, name, &factor, &r).map_err(failed)?;
            out.push(r);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_names() {
        assert!(BoxName::parse("devbox-2").is_ok());
        for bad in ["", "../x", "Mac", "a b", &"x".repeat(41)] {
            assert!(BoxName::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn registration_is_at_least_strong() {
        assert_eq!(register_verdict(Verdict::Auto), Verdict::Strong);
        assert_eq!(register_verdict(Verdict::Word), Verdict::Strong);
        assert_eq!(register_verdict(Verdict::Deny), Verdict::Deny);
    }

    #[test]
    fn material_ignores_comment() {
        assert_eq!(
            material("ssh-ed25519 AAAA x@y").as_deref(),
            Some("ssh-ed25519 AAAA")
        );
        assert_eq!(material("ssh-ed25519").as_deref(), None);
    }
}
