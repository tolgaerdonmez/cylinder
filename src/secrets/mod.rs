//! Agent secrets: sops-encrypted files in the project repository, per-box age recipients and an
//! owner-signed manifest.
//!
//! A project keeps under `.cylinder/`:
//!
//! - `recipients.toml`: the project name, the owner's age recipient, named box recipients and,
//!   per secret file, the boxes it is encrypted to ([`recipients`]);
//! - `.sops.yaml`: generated from `recipients.toml`, passed to sops with `--config`;
//! - `secrets/<name>.sops.json`: one sops file per secret file;
//! - `secrets.manifest` and `secrets.manifest.sig`: the files the owner trusts, by ciphertext
//!   hash, signed with the owner's key ([`manifest`]).
//!
//! The owner changes these in a checkout ([`owner`]); jobs read granted keys through the
//! `secrets` service from the resolved default-branch commit ([`service`]). Every sops call goes
//! through [`sops::Sops`], so values only ever travel through pipes.

pub mod identity;
pub mod manifest;
pub mod owner;
pub mod recipients;
pub mod root;
pub mod serials;
pub mod service;
pub mod sops;
pub mod sopsfile;
pub mod value;

use std::fmt::Write as _;

use schemars::JsonSchema;
use serde::Deserialize;

pub use service::{SecretRef, SecretSet, Secrets, SecretsExt, SopsSecrets};
pub use value::Value;

/// The directory holding a project's cylinder files, relative to the repository root.
pub const DIR: &str = ".cylinder";
/// The recipients file, relative to the repository root.
pub const RECIPIENTS_FILE: &str = ".cylinder/recipients.toml";
/// The generated sops configuration, relative to the repository root.
pub const SOPS_CONFIG_FILE: &str = ".cylinder/.sops.yaml";
/// The owner-signed manifest, relative to the repository root.
pub const MANIFEST_FILE: &str = ".cylinder/secrets.manifest";
/// The manifest's signature, relative to the repository root.
pub const SIGNATURE_FILE: &str = ".cylinder/secrets.manifest.sig";

/// The path of secret file `name`, relative to the repository root.
#[must_use]
pub fn secret_path(name: &str) -> String {
    format!("{DIR}/{}", relative_path(name))
}

/// The path of secret file `name`, relative to `.cylinder/` (what `.sops.yaml` rules match).
#[must_use]
pub fn relative_path(name: &str) -> String {
    format!("secrets/{name}.sops.json")
}

/// Why a secrets operation did not complete.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Invalid input: a bad name, recipient or argument (exit 2).
    #[error("{0}")]
    Usage(String),
    /// Waits for the owner: no terminal for the passphrase (exit 3).
    #[error("{0}")]
    Pending(String),
    /// Anything else (exit 1).
    #[error("{0}")]
    Failed(String),
}

impl Error {
    /// The process exit code for this error.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Usage(_) => 2,
            Self::Pending(_) => 3,
            Self::Failed(_) => 1,
        }
    }
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

/// A secrets result.
pub type Result<T> = std::result::Result<T, Error>;

fn usage(message: String) -> Error {
    Error::Usage(message)
}

fn shown(name: &str) -> String {
    name.chars()
        .take(80)
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

fn segment(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && s.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

/// Checks a secret file name: up to 8 `/`-separated segments of `[a-z0-9._-]`, each starting
/// with a letter or digit.
///
/// # Errors
///
/// [`Error::Usage`] naming the problem.
pub fn check_file(name: &str) -> Result<()> {
    let parts: Vec<&str> = name.split('/').collect();
    if parts.len() <= 8 && parts.iter().all(|p| segment(p)) {
        Ok(())
    } else {
        Err(usage(format!(
            "invalid secret file `{}`: expected [a-z0-9._-] segments separated by `/`, each \
             starting with a letter or digit",
            shown(name)
        )))
    }
}

/// Checks a key name: 1 to 128 of `[A-Za-z0-9._-]`, starting with a letter, digit or `_`, and not
/// `sops` (sops's own metadata key).
///
/// # Errors
///
/// [`Error::Usage`] naming the problem.
pub fn check_key(name: &str) -> Result<()> {
    let ok = (1..=128).contains(&name.len())
        && name != "sops"
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(usage(format!(
            "invalid key `{}`: expected 1 to 128 of [A-Za-z0-9._-], not `sops`",
            shown(name)
        )))
    }
}

/// Checks a box name: 1 to 64 of `[a-z0-9-]`, not starting with `-`.
///
/// # Errors
///
/// [`Error::Usage`] naming the problem.
pub fn check_box(name: &str) -> Result<()> {
    let ok = (1..=64).contains(&name.len())
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(usage(format!(
            "invalid box `{}`: expected 1 to 64 of [a-z0-9-]",
            shown(name)
        )))
    }
}

/// Whether a secret file is a production file, which only the owner may decrypt.
#[must_use]
pub fn is_prod(file: &str) -> bool {
    file.split('/').next() == Some("prod")
}

/// Lowercase hex of `bytes`.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Decodes lowercase or uppercase hex.
#[must_use]
pub fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

/// How this box decrypts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum IdentityMode {
    /// An age identity cylinder generated for the user running `cy` (the default).
    #[default]
    Generated,
    /// The machine's SSH host key; allowed only when `cy` runs as root.
    SshHostKey,
}

/// The `secrets-sops` settings, read from `[plugins.secrets-sops.config]` in the owner config.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretsConfig {
    /// The state directory (filled in by the host).
    #[serde(default)]
    pub state_dir: Option<String>,
    /// The sops program (default `sops` from `PATH`).
    #[serde(default)]
    pub sops: Option<String>,
    /// The 1Password CLI (default `op` from `PATH`).
    #[serde(default)]
    pub op: Option<String>,
    /// The `op://` reference of the owner's age identity.
    #[serde(default)]
    pub owner_identity: Option<String>,
    /// The owner's ed25519 public key (64 hex characters) that signs secret manifests.
    #[serde(default)]
    pub owner_key: Option<String>,
    /// How this box decrypts.
    #[serde(default)]
    pub identity: IdentityMode,
}

/// The plugin name the settings live under.
pub const PLUGIN: &str = "secrets-sops";

impl SecretsConfig {
    /// The sops program.
    #[must_use]
    pub fn sops_program(&self) -> &str {
        self.sops.as_deref().unwrap_or("sops")
    }

    /// The 1Password CLI.
    #[must_use]
    pub fn op_program(&self) -> &str {
        self.op.as_deref().unwrap_or("op")
    }

    /// The pinned owner key.
    ///
    /// # Errors
    ///
    /// No key is configured, or it is not a valid ed25519 public key.
    pub fn owner_verifying_key(&self) -> Result<ed25519_dalek::VerifyingKey> {
        let text = self.owner_key.as_deref().ok_or_else(|| {
            Error::Failed(format!(
                "no owner key: set `owner_key` under [plugins.{PLUGIN}.config] in the owner \
                 config (see `cy secret owner-key init`)"
            ))
        })?;
        identity::parse_verifying_key(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for ok in ["agent", "prod/deploy", "a.b_c-d", "x/y/z"] {
            assert!(check_file(ok).is_ok(), "{ok}");
        }
        for bad in [
            "", "../x", "Agent", "a//b", "/a", "a/", ".a", "-a", "a b", "a\"b", "a/../b",
        ] {
            assert!(check_file(bad).is_err(), "{bad}");
        }
        for ok in ["bedesten", "hetzner-read", "API_KEY", "_x", "a.b"] {
            assert!(check_key(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "sops",
            "-a",
            ".a",
            "a\"b",
            "a/b",
            "a b",
            &"k".repeat(129),
        ] {
            assert!(check_key(bad).is_err(), "{bad}");
        }
        assert!(check_box("devbox").is_ok());
        assert!(check_box("Dev").is_err());
        assert!(check_box("-x").is_err());
        assert!(is_prod("prod/deploy"));
        assert!(is_prod("prod"));
        assert!(!is_prod("production/x"));
    }

    #[test]
    fn hex_round_trip() {
        assert_eq!(hex(&[0, 15, 255]), "000fff");
        assert_eq!(unhex("000fFF"), Some(vec![0, 15, 255]));
        assert_eq!(unhex("0"), None);
        assert_eq!(unhex("zz"), None);
    }
}
