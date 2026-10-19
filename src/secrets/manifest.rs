//! The owner-signed manifest: which secret files cylinder trusts, by ciphertext hash.
//!
//! sops and age prove confidentiality, not authorship: anyone can encrypt a new file to a
//! published box recipient. So a file is read only when the manifest the owner signed names it
//! with the SHA-256 of its exact ciphertext.
//!
//! `secrets.manifest` is written deterministically:
//!
//! ```toml
//! version = 1
//! project = "acme/app"
//!
//! [files]
//! "agent" = "sha256:…"
//! ```
//!
//! `secrets.manifest.sig` holds the hex ed25519 signature over
//! `"cylinder-secrets-manifest/1\n"` followed by the manifest's bytes. It is verified with the
//! owner key pinned in each box's owner config, never with a key from the repository.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use super::{Error, Result, check_file, hex, unhex};

/// The signature's domain prefix.
pub const DOMAIN: &[u8] = b"cylinder-secrets-manifest/1\n";

/// A manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manifest {
    /// The project, `owner/repo`.
    pub project: String,
    /// Secret file name → `sha256:<hex>` of its ciphertext.
    pub files: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    version: u32,
    project: String,
    #[serde(default)]
    files: BTreeMap<String, String>,
}

/// `sha256:<hex>` of `bytes`.
#[must_use]
pub fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex(&Sha256::digest(bytes)))
}

fn message(text: &str) -> Vec<u8> {
    let mut m = DOMAIN.to_vec();
    m.extend_from_slice(text.as_bytes());
    m
}

impl Manifest {
    /// An empty manifest for `project`.
    #[must_use]
    pub fn new(project: &str) -> Self {
        Self {
            project: project.to_owned(),
            files: BTreeMap::new(),
        }
    }

    /// The manifest's text. Names and hashes are validated, so nothing needs escaping.
    #[must_use]
    pub fn encode(&self) -> String {
        let mut out = format!(
            "# Secret files the owner signed, by ciphertext hash. Written by cy; do not edit.\n\
             version = 1\nproject = \"{}\"\n\n[files]\n",
            self.project
        );
        for (file, hash) in &self.files {
            let _ = writeln!(out, "\"{file}\" = \"{hash}\"");
        }
        out
    }

    /// Parses a manifest's text without checking any signature.
    ///
    /// # Errors
    ///
    /// Malformed TOML, an unknown version, or an invalid file name or hash.
    pub fn parse(text: &str) -> Result<Self> {
        let file: ManifestFile = toml::from_str(text)
            .map_err(|e| Error::Failed(format!("malformed secrets manifest: {}", e.message())))?;
        if file.version != 1 {
            return Err(Error::Failed(format!(
                "unsupported secrets manifest version {}",
                file.version
            )));
        }
        for (name, hash) in &file.files {
            check_file(name).map_err(|e| Error::Failed(format!("secrets manifest: {e}")))?;
            let ok = hash
                .strip_prefix("sha256:")
                .is_some_and(|h| h.len() == 64 && unhex(h).is_some());
            if !ok {
                return Err(Error::Failed(format!(
                    "secrets manifest: bad hash for `{name}`"
                )));
            }
        }
        Ok(Self {
            project: file.project,
            files: file.files,
        })
    }

    /// The text and its signature line.
    #[must_use]
    pub fn sign(&self, key: &SigningKey) -> (String, String) {
        let text = self.encode();
        let signature = key.sign(&message(&text));
        (text, format!("{}\n", hex(&signature.to_bytes())))
    }

    /// Whether the manifest covers `file` with exactly `ciphertext`.
    #[must_use]
    pub fn covers(&self, file: &str, ciphertext: &[u8]) -> bool {
        self.files.get(file) == Some(&digest(ciphertext))
    }
}

/// Verifies `signature` over `text` with `key` and parses the manifest.
///
/// # Errors
///
/// A malformed or invalid signature, or a malformed manifest.
pub fn verify(text: &str, signature: &str, key: &VerifyingKey) -> Result<Manifest> {
    let bytes: [u8; 64] = unhex(signature.trim())
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| Error::Failed("the secrets manifest signature is malformed".to_owned()))?;
    key.verify_strict(&message(text), &Signature::from_bytes(&bytes))
        .map_err(|_| {
            Error::Failed(
                "the secrets manifest signature is invalid: it was not signed by the owner key \
                 configured on this box"
                    .to_owned(),
            )
        })?;
    Manifest::parse(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(byte: u8) -> SigningKey {
        SigningKey::from_bytes(&[byte; 32])
    }

    #[test]
    fn sign_and_verify() {
        let mut m = Manifest::new("acme/app");
        m.files.insert("agent".to_owned(), digest(b"cipher"));
        m.files.insert("prod/deploy".to_owned(), digest(b"other"));
        let (text, sig) = m.sign(&key(1));
        let parsed = verify(&text, &sig, &key(1).verifying_key()).unwrap();
        assert_eq!(parsed, m);
        assert!(parsed.covers("agent", b"cipher"));
        assert!(!parsed.covers("agent", b"cipher2"));
        assert!(!parsed.covers("missing", b"cipher"));
        assert!(verify(&text, &sig, &key(2).verifying_key()).is_err());
        let tampered = text.replace(&digest(b"cipher"), &digest(b"evil"));
        assert!(verify(&tampered, &sig, &key(1).verifying_key()).is_err());
        assert!(verify(&text, "zz", &key(1).verifying_key()).is_err());
    }

    #[test]
    fn parse_refuses_bad_entries() {
        assert!(Manifest::parse("version = 2\nproject = \"a/b\"\n").is_err());
        assert!(
            Manifest::parse("version = 1\nproject = \"a/b\"\n[files]\n\"../x\" = \"sha256:00\"\n")
                .is_err()
        );
        assert!(
            Manifest::parse("version = 1\nproject = \"a/b\"\n[files]\nx = \"md5:00\"\n").is_err()
        );
        assert!(Manifest::parse("version = 1\nproject = \"a/b\"\nextra = 1\n").is_err());
    }
}
