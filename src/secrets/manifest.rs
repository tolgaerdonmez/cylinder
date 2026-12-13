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
//! A manifest with program bindings (`cy bind`) is `version = 2` and lists them after the files:
//!
//! ```toml
//! [[binding]]
//! name = "portal-login"
//! program = "/nix/store/…-portal-login-helper/bin/portal-login-helper"
//! cdhash = "1c34cb8a…"
//! identifier = "portal-login-helper"
//! args = ["--fd", "3"]
//! secrets = ["portal-login/password", "portal-login/username"]
//! delivery = "fd3"
//! ```
//!
//! A binding names the only program (by its exact cdhash) that may receive those keys, through
//! `cy exec`; the ordinary grant path refuses them.
//!
//! Every manifest this `cy` signs is `version = 3` and carries a `serial`, one higher than the
//! manifest it replaces, with or without bindings:
//!
//! ```toml
//! version = 3
//! project = "acme/app"
//! serial = 7
//! ```
//!
//! Each box remembers the highest serial it has accepted per project ([`super::serials`]) and
//! refuses an older one, so an older manifest that the owner really signed cannot be put back
//! (rollback). Versions 1 and 2 (no serial) still parse, as serial 0: a box accepts them only
//! until it has seen a serial manifest for that project. An older `cy` refuses version 3
//! instead of ignoring the serial.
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

/// How a bound program receives its secrets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Delivery {
    /// A pipe on file descriptor 3 (stdin stays the caller's).
    #[default]
    Fd3,
    /// A pipe on stdin.
    Stdin,
}

impl Delivery {
    /// The manifest spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fd3 => "fd3",
            Self::Stdin => "stdin",
        }
    }
}

/// One program binding.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    /// The binding's name, `[a-z0-9-]`.
    pub name: String,
    /// The program's absolute path (symlinks resolved when bound).
    pub program: String,
    /// The approved cdhash, 40 lowercase hex characters.
    pub cdhash: String,
    /// The signing identifier seen when bound (informational).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    /// The fixed arguments after `argv[0]`.
    #[serde(default)]
    pub args: Vec<String>,
    /// The `<file>/<key>` names it receives, sorted and unique.
    pub secrets: Vec<String>,
    /// How it receives them.
    #[serde(default)]
    pub delivery: Delivery,
}

/// Splits `<file>/<key>` at its last `/` and checks both parts.
///
/// # Errors
///
/// [`Error::Usage`] naming the problem.
pub fn split_secret(name: &str) -> Result<(&str, &str)> {
    let (file, key) = name
        .rsplit_once('/')
        .ok_or_else(|| Error::Usage(format!("`{name}`: expected <file>/<key>")))?;
    check_file(file)?;
    super::check_key(key)?;
    Ok((file, key))
}

fn plain(text: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && !text.chars().any(char::is_control)
}

impl Binding {
    /// Checks every field.
    ///
    /// # Errors
    ///
    /// [`Error::Usage`] naming the first problem.
    pub fn validate(&self) -> Result<()> {
        super::check_box(&self.name).map_err(|_| {
            Error::Usage(format!(
                "invalid binding name `{}`: expected 1 to 64 of [a-z0-9-]",
                self.name
            ))
        })?;
        if !self.program.starts_with('/') || !plain(&self.program, 4096) {
            return Err(Error::Usage(format!(
                "binding `{}`: the program must be an absolute path",
                self.name
            )));
        }
        if self.cdhash.len() != 40
            || !self
                .cdhash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::Usage(format!(
                "binding `{}`: the cdhash must be 40 lowercase hex characters",
                self.name
            )));
        }
        if self.identifier.as_deref().is_some_and(|i| !plain(i, 256)) {
            return Err(Error::Usage(format!(
                "binding `{}`: bad identifier",
                self.name
            )));
        }
        if self.args.len() > 64 || self.args.iter().any(|a| a.len() > 4096 || a.contains('\0')) {
            return Err(Error::Usage(format!(
                "binding `{}`: at most 64 arguments of up to 4096 bytes, without NUL",
                self.name
            )));
        }
        if self.secrets.is_empty() || self.secrets.len() > 64 {
            return Err(Error::Usage(format!(
                "binding `{}`: name 1 to 64 secrets",
                self.name
            )));
        }
        for s in &self.secrets {
            split_secret(s)?;
        }
        let mut sorted = self.secrets.clone();
        sorted.sort();
        sorted.dedup();
        if sorted != self.secrets {
            return Err(Error::Usage(format!(
                "binding `{}`: secrets must be sorted and unique",
                self.name
            )));
        }
        Ok(())
    }
}

/// TOML's quoted form of `text`.
fn quote(text: &str) -> String {
    toml::Value::String(text.to_owned()).to_string()
}

/// A manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manifest {
    /// The project, `owner/repo`.
    pub project: String,
    /// The rollback counter: one higher than the manifest this one replaced; 0 for a manifest
    /// written before serials (versions 1 and 2), which encodes in its old form.
    pub serial: u64,
    /// Secret file name → `sha256:<hex>` of its ciphertext.
    pub files: BTreeMap<String, String>,
    /// Program bindings by name.
    pub bindings: BTreeMap<String, Binding>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    version: u32,
    project: String,
    #[serde(default)]
    serial: Option<u64>,
    #[serde(default)]
    files: BTreeMap<String, String>,
    #[serde(default)]
    binding: Vec<Binding>,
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
            serial: 0,
            files: BTreeMap::new(),
            bindings: BTreeMap::new(),
        }
    }

    /// The binding that holds `<file>/<key>`, if any.
    #[must_use]
    pub fn bound_by(&self, file: &str, key: &str) -> Option<&Binding> {
        let name = format!("{file}/{key}");
        self.bindings.values().find(|b| b.secrets.contains(&name))
    }

    /// The manifest's text. Names and hashes are validated, so nothing needs escaping. A
    /// manifest with a serial is version 3; one without (serial 0) keeps its old form.
    #[must_use]
    pub fn encode(&self) -> String {
        let version = match (self.serial, self.bindings.is_empty()) {
            (0, true) => 1,
            (0, false) => 2,
            _ => 3,
        };
        let serial = if self.serial == 0 {
            String::new()
        } else {
            format!("serial = {}\n", self.serial)
        };
        let mut out = format!(
            "# Secret files the owner signed, by ciphertext hash. Written by cy; do not edit.\n\
             version = {version}\nproject = \"{}\"\n{serial}\n[files]\n",
            self.project
        );
        for (file, hash) in &self.files {
            let _ = writeln!(out, "\"{file}\" = \"{hash}\"");
        }
        for b in self.bindings.values() {
            let list = |v: &[String]| {
                format!(
                    "[{}]",
                    v.iter().map(|s| quote(s)).collect::<Vec<_>>().join(", ")
                )
            };
            let _ = write!(
                out,
                "\n[[binding]]\nname = {}\nprogram = {}\ncdhash = {}\n",
                quote(&b.name),
                quote(&b.program),
                quote(&b.cdhash)
            );
            if let Some(id) = &b.identifier {
                let _ = writeln!(out, "identifier = {}", quote(id));
            }
            let _ = write!(
                out,
                "args = {}\nsecrets = {}\ndelivery = {}\n",
                list(&b.args),
                list(&b.secrets),
                quote(b.delivery.as_str())
            );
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
        let serial = match (file.version, file.serial) {
            (1 | 2, None) => 0,
            (1 | 2, Some(_)) => {
                return Err(Error::Failed(
                    "secrets manifest: a serial needs version 3".to_owned(),
                ));
            }
            (3, Some(n)) if n > 0 => n,
            (3, _) => {
                return Err(Error::Failed(
                    "secrets manifest: version 3 needs a serial of 1 or more".to_owned(),
                ));
            }
            (v, _) => {
                return Err(Error::Failed(format!(
                    "unsupported secrets manifest version {v}"
                )));
            }
        };
        if file.version != 3 && (file.version == 1) != file.binding.is_empty() {
            return Err(Error::Failed(
                "secrets manifest: bindings need version 2, and version 2 needs bindings"
                    .to_owned(),
            ));
        }
        let mut bindings = BTreeMap::new();
        for b in file.binding {
            b.validate()
                .map_err(|e| Error::Failed(format!("secrets manifest: {e}")))?;
            let name = b.name.clone();
            if bindings.insert(name.clone(), b).is_some() {
                return Err(Error::Failed(format!(
                    "secrets manifest: binding `{name}` appears twice"
                )));
            }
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
            serial,
            files: file.files,
            bindings,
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

    fn binding(name: &str) -> Binding {
        Binding {
            name: name.to_owned(),
            program: "/nix/store/abc-helper/bin/helper \"quoted\"".to_owned(),
            cdhash: "1c34cb8a".repeat(5),
            identifier: Some("helper".to_owned()),
            args: vec!["--x".to_owned(), "a b\"c\\d".to_owned()],
            secrets: vec!["portal/password".to_owned(), "portal/username".to_owned()],
            delivery: Delivery::Fd3,
        }
    }

    #[test]
    fn bindings_round_trip_and_bump_the_version() {
        let mut m = Manifest::new("acme/app");
        m.files.insert("portal".to_owned(), digest(b"c"));
        assert!(m.encode().contains("version = 1"));
        m.bindings.insert("login".to_owned(), binding("login"));
        let mut other = binding("other");
        other.delivery = Delivery::Stdin;
        other.identifier = None;
        other.args.clear();
        m.bindings.insert("other".to_owned(), other);
        let (text, sig) = m.sign(&key(1));
        assert!(text.contains("version = 2"), "{text}");
        let parsed = verify(&text, &sig, &key(1).verifying_key()).unwrap();
        assert_eq!(parsed, m);
        assert_eq!(parsed.bound_by("portal", "password").unwrap().name, "login");
        assert!(parsed.bound_by("portal", "other").is_none());
        let swapped = text.replace(&"1c34cb8a".repeat(5), &"0".repeat(40));
        assert!(verify(&swapped, &sig, &key(1).verifying_key()).is_err());
    }

    #[test]
    fn bindings_are_checked() {
        let base = "version = 2\nproject = \"a/b\"\n[[binding]]\n";
        let ok = format!(
            "{base}name = \"x\"\nprogram = \"/p\"\ncdhash = \"{}\"\nsecrets = [\"f/k\"]\n",
            "a".repeat(40)
        );
        assert!(Manifest::parse(&ok).is_ok(), "{ok}");
        for bad in [
            ok.replace("version = 2", "version = 1"),
            ok.replace("\"/p\"", "\"p\""),
            ok.replace(&"a".repeat(40), &"A".repeat(40)),
            ok.replace("[\"f/k\"]", "[]"),
            ok.replace("[\"f/k\"]", "[\"f/k\", \"a/k\"]"),
            ok.replace("[\"f/k\"]", "[\"../k\"]"),
            ok.replace("name = \"x\"", "name = \"X\""),
            format!(
                "{ok}\n[[binding]]\nname = \"x\"\nprogram = \"/p\"\ncdhash = \"{}\"\nsecrets = [\"f/k\"]\n",
                "a".repeat(40)
            ),
            "version = 2\nproject = \"a/b\"\n".to_owned(),
        ] {
            assert!(Manifest::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn serials_use_version_3_and_old_versions_still_parse() {
        let mut m = Manifest::new("acme/app");
        m.files.insert("agent".to_owned(), digest(b"c"));
        let legacy = m.encode();
        assert!(
            legacy.contains("version = 1") && !legacy.contains("serial"),
            "{legacy}"
        );
        assert_eq!(Manifest::parse(&legacy).unwrap().serial, 0);
        m.serial = 7;
        let (text, sig) = m.sign(&key(1));
        assert!(
            text.contains("version = 3\nproject = \"acme/app\"\nserial = 7\n"),
            "{text}"
        );
        let parsed = verify(&text, &sig, &key(1).verifying_key()).unwrap();
        assert_eq!(parsed, m);
        // The serial is signed: changing it breaks the signature.
        let bumped = text.replace("serial = 7", "serial = 8");
        assert!(verify(&bumped, &sig, &key(1).verifying_key()).is_err());
        // Version 3 with bindings, and without.
        m.bindings.insert("login".to_owned(), binding("login"));
        let text = m.encode();
        assert!(text.contains("version = 3"), "{text}");
        assert_eq!(Manifest::parse(&text).unwrap(), m);
        for bad in [
            "version = 3\nproject = \"a/b\"\n",
            "version = 3\nproject = \"a/b\"\nserial = 0\n",
            "version = 3\nproject = \"a/b\"\nserial = -1\n",
            "version = 1\nproject = \"a/b\"\nserial = 2\n",
            "version = 4\nproject = \"a/b\"\nserial = 2\n",
        ] {
            assert!(Manifest::parse(bad).is_err(), "{bad}");
        }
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
