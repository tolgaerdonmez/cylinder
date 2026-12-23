//! Owner operations on a checkout: `cy secret init|allow|set|list` and the secrets side of
//! `cy box add|remove`.
//!
//! Every write follows the same order, so a missing terminal or a wrong passphrase changes
//! nothing:
//!
//! 1. validate the input and load `recipients.toml`;
//! 2. unseal the owner signing key (one passphrase);
//! 3. note which existing files the previous manifest covers - its signature must verify with
//!    this box's owner key;
//! 4. write `recipients.toml` and the regenerated `.sops.yaml`, then run sops;
//! 5. sign a new manifest covering the files this command wrote and the covered files that are
//!    unchanged, with the next serial. Any other file is reported as unsigned and never adopted.
//!
//! The next serial is one more than the higher of the checkout's manifest and the highest this
//! box has accepted from the default branch; a checkout whose manifest is older than that is
//! refused (pull first), so an out-of-date checkout cannot re-sign old content as new.
//!
//! An existing file the previous manifest does not cover is refused rather than updated, because
//! its other values came from someone else. Nothing here commits or pushes.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ed25519_dalek::SigningKey;
use serde::Serialize;
use zeroize::Zeroizing;

use super::identity::{self, Identity, PassphraseInput};
use super::manifest::{self, Manifest};
use super::recipients::{BoxEntry, Recipients, check_recipient};
use super::sops::{self, FileInfo, Key, Sops};
use super::{
    Error, MANIFEST_FILE, RECIPIENTS_FILE, Result, SIGNATURE_FILE, SOPS_CONFIG_FILE, SecretsConfig,
    Value, check_box, check_file, check_key, hex, secret_path,
};
use crate::presence::{Presence, SystemPresence};

/// The mode of the files cylinder writes to a checkout, less the umask: they are committed and
/// hold no plaintext, so others may read them but not write them.
const CHECKOUT_MODE: u32 = 0o644;

/// Writes the checkout file `path` atomically, creating its directory when needed.
///
/// # Errors
///
/// The directory or file cannot be written.
pub(super) fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let fail = |e: std::io::Error| Error::Failed(format!("{}: {e}", path.display()));
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    crate::fsutil::write_atomic(path, bytes, CHECKOUT_MODE).map_err(fail)
}

/// What an owner operation needs besides the checkout.
pub struct Tools {
    /// The sops program.
    pub sops: Sops,
    /// The state directory (this box's identity and the sealed owner key).
    pub state_dir: PathBuf,
    /// The `secrets-sops` settings from the owner config.
    pub config: SecretsConfig,
    /// Where the owner's passphrase comes from (boxes without the Keychain owner key).
    pub passphrase: PassphraseInput,
    /// How the owner confirms signing on a box with the Keychain owner key.
    pub presence: Arc<dyn Presence>,
    owner_identity: OnceCell<Identity>,
    signing: OnceCell<SigningKey>,
}

impl Tools {
    /// Tools from the settings.
    #[must_use]
    pub fn new(state_dir: PathBuf, config: SecretsConfig, passphrase: PassphraseInput) -> Self {
        Self {
            sops: Sops::new(config.sops_program()),
            state_dir,
            config,
            passphrase,
            presence: Arc::new(SystemPresence),
            owner_identity: OnceCell::new(),
            signing: OnceCell::new(),
        }
    }

    /// The owner's age identity, read from 1Password at most once per [`Tools`].
    fn owner_identity(&self, recipients: &Recipients) -> Result<&Identity> {
        if self.owner_identity.get().is_none() {
            let reference = self.config.owner_identity.as_deref().ok_or_else(|| {
                Error::Failed(format!(
                    "this needs the owner's age identity: set `owner_identity` (an op:// \
                     reference) under [plugins.{}.config] in the owner config",
                    super::PLUGIN
                ))
            })?;
            let identity = identity::owner_identity(self.config.op_program(), reference)?;
            let _ = self.owner_identity.set(identity);
        }
        let identity = self.owner_identity.get().expect("set above");
        if identity.recipient() != recipients.owner {
            return Err(Error::Failed(
                "the owner identity from 1Password does not match the owner recipient in \
                 recipients.toml"
                    .to_owned(),
            ));
        }
        Ok(identity)
    }

    /// The owner signing key's public half, checked against the configured `owner_key`.
    fn signing_public(&self) -> Result<String> {
        let public = identity::owner_public_key(&self.state_dir)?;
        if let super::root::State::Ready(root) = super::root::load(&self.state_dir)? {
            if root.owner_key != public {
                return Err(Error::Failed(
                    "the owner key in this box's Keychain root is not this box's owner signing \
                     key; manifests signed here would not verify"
                        .to_owned(),
                ));
            }
            return Ok(public);
        }
        if let Some(configured) = &self.config.owner_key
            && configured.trim() != public
        {
            return Err(Error::Failed(
                "the configured `owner_key` is not this box's owner signing key; manifests \
                 signed here would not verify"
                    .to_owned(),
            ));
        }
        Ok(public)
    }

    /// The owner key manifests are checked with: the Keychain root's when the box has one,
    /// else the configured `owner_key`.
    ///
    /// # Errors
    ///
    /// Neither is available, or the Keychain root cannot be read.
    pub fn owner_verifying_key(&self) -> Result<ed25519_dalek::VerifyingKey> {
        match super::root::load(&self.state_dir)? {
            super::root::State::Ready(root) => root.owner_verifying_key(),
            super::root::State::File => self.config.owner_verifying_key(),
            _ => super::root::require(&self.state_dir).and_then(|r| r.owner_verifying_key()),
        }
    }

    /// The owner signing key, at most once per [`Tools`]: from the Keychain root after the owner
    /// confirmed `purpose` in person when the box keeps it there, else unsealed with the owner's
    /// passphrase.
    ///
    /// # Errors
    ///
    /// No key, a key that is not the configured one, a wrong passphrase, `--passphrase-file` on a
    /// box with the Keychain owner key, or the owner did not confirm.
    pub fn unseal(&self, purpose: &str) -> Result<SigningKey> {
        if let Some(key) = self.signing.get() {
            return Ok(key.clone());
        }
        let key = if super::root::owner_in_keychain(&self.state_dir)? {
            if self.passphrase.file.is_some() {
                return Err(Error::Usage(
                    "this box keeps the owner key in the Keychain and confirms it with Touch ID \
                     or the account password; drop --passphrase-file"
                        .to_owned(),
                ));
            }
            let key = super::root::owner_signing_key(&self.state_dir)?;
            if let Some(configured) = &self.config.owner_key
                && configured.trim() != hex(key.verifying_key().as_bytes())
            {
                return Err(Error::Failed(
                    "the configured `owner_key` is not the owner key in this box's Keychain \
                     root; manifests signed here would not verify"
                        .to_owned(),
                ));
            }
            super::root::confirm(self.presence.as_ref(), purpose)?;
            key
        } else {
            self.signing_public()?;
            let passphrase = self
                .passphrase
                .read("Owner passphrase (signs the secrets manifest)", false)?;
            identity::unseal_owner_key(&self.state_dir, &passphrase)?
        };
        let _ = self.signing.set(key.clone());
        Ok(key)
    }
}

/// A project checkout.
#[derive(Debug, Clone)]
pub struct Checkout {
    root: PathBuf,
}

/// The outcome of an owner write.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    /// The project.
    pub project: String,
    /// Secret files this command rewrote.
    pub written: Vec<String>,
    /// Files the new manifest covers.
    pub signed: Vec<String>,
    /// Files present but not covered (never adopted).
    pub unsigned: Vec<String>,
    /// Values to rotate at their source, as `file/key` (box removal).
    pub rotate: Vec<String>,
    /// The serial of the manifest this command signed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serial: Option<u64>,
    /// Hints for the owner.
    pub notes: Vec<String>,
    /// What happened on the remote box (`box add|remove` over SSH).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote: Option<serde_json::Value>,
}

/// One secret file, as listed.
#[derive(Debug, Clone, Serialize)]
pub struct FileOut {
    /// The file name.
    pub name: String,
    /// Its boxes from `recipients.toml`.
    pub boxes: Vec<String>,
    /// Whether the encrypted file exists.
    pub exists: bool,
    /// Its key names.
    pub keys: Vec<String>,
    /// `signed`, `unsigned`, `missing` or `unverified` (no owner key to check with).
    pub manifest: String,
}

/// `cy secret list`.
#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    /// The project.
    pub project: String,
    /// The boxes and their recipients.
    pub boxes: BTreeMap<String, String>,
    /// The files.
    pub files: Vec<FileOut>,
    /// Why the manifest could not be used, if it could not.
    pub manifest_problem: Option<String>,
}

struct Session<'a> {
    checkout: &'a Checkout,
    tools: &'a Tools,
    recipients: Recipients,
    signing: SigningKey,
    previous: Option<Manifest>,
    /// The bindings the new manifest will carry (the previous signed manifest's, then edited).
    bindings: BTreeMap<String, manifest::Binding>,
    /// The serial the new manifest gets.
    serial: u64,
    written: BTreeSet<String>,
    report: Report,
}

impl Checkout {
    /// The checkout at `root`.
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    fn read(&self, relative: &str) -> Result<Option<Vec<u8>>> {
        let path = self.path(relative);
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_file() => std::fs::read(&path)
                .map(Some)
                .map_err(|e| Error::Failed(format!("{}: {e}", path.display()))),
            Ok(_) => Err(Error::Failed(format!(
                "{} is not a regular file",
                path.display()
            ))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::Failed(format!("{}: {e}", path.display()))),
        }
    }

    /// The parsed `recipients.toml`.
    ///
    /// # Errors
    ///
    /// Missing, unreadable or invalid.
    pub fn recipients(&self) -> Result<Recipients> {
        let bytes = self.read(RECIPIENTS_FILE)?.ok_or_else(|| {
            Error::Failed(format!(
                "{} has no {RECIPIENTS_FILE}; run `cy secret init` first",
                self.root.display()
            ))
        })?;
        let text = String::from_utf8(bytes)
            .map_err(|_| Error::Failed(format!("{RECIPIENTS_FILE} is not UTF-8")))?;
        Recipients::parse(&self.path(RECIPIENTS_FILE).display().to_string(), &text)
    }

    fn write_recipients(&self, recipients: &Recipients) -> Result<()> {
        recipients.validate()?;
        write_file(
            &self.path(RECIPIENTS_FILE),
            recipients.to_toml()?.as_bytes(),
        )?;
        write_file(
            &self.path(SOPS_CONFIG_FILE),
            recipients.sops_config().as_bytes(),
        )
    }

    /// The manifest on disk, verified with `key`.
    fn manifest(&self, key: &ed25519_dalek::VerifyingKey, project: &str) -> Result<Manifest> {
        let text = self
            .read(MANIFEST_FILE)?
            .ok_or_else(|| Error::Failed("there is no secrets manifest yet".to_owned()))?;
        let sig = self
            .read(SIGNATURE_FILE)?
            .ok_or_else(|| Error::Failed("the secrets manifest has no signature".to_owned()))?;
        let text = String::from_utf8(text)
            .map_err(|_| Error::Failed("the secrets manifest is not UTF-8".to_owned()))?;
        let sig = String::from_utf8_lossy(&sig);
        let m = manifest::verify(&text, &sig, key)?;
        if !m.project.eq_ignore_ascii_case(project) {
            return Err(Error::Failed(format!(
                "the secrets manifest is for `{}`, not `{project}`",
                m.project
            )));
        }
        Ok(m)
    }

    /// Every `*.sops.json` under `.cylinder/secrets/`, by secret file name.
    fn files_on_disk(&self) -> Vec<String> {
        fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    walk(&entry.path(), &format!("{prefix}{name}/"), out);
                } else if let Some(stem) = name.strip_suffix(".sops.json") {
                    out.push(format!("{prefix}{stem}"));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.path(".cylinder/secrets"), "", &mut out);
        out.sort();
        out
    }

    fn info(&self, file: &str) -> Result<Option<(Vec<u8>, FileInfo)>> {
        let Some(bytes) = self.read(&secret_path(file))? else {
            return Ok(None);
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let info = sops::file_info(&text).map_err(|e| Error::Failed(format!("`{file}`: {e}")))?;
        Ok(Some((bytes, info)))
    }

    /// `cy secret init`: creates `recipients.toml` and `.sops.yaml`.
    ///
    /// # Errors
    ///
    /// An invalid project or recipient, or `recipients.toml` already exists.
    pub fn init(&self, project: &str, owner: &str) -> Result<Report> {
        let recipients = Recipients::new(project, owner)?;
        if self.read(RECIPIENTS_FILE)?.is_some() {
            return Err(Error::Failed(format!("{RECIPIENTS_FILE} already exists")));
        }
        self.write_recipients(&recipients)?;
        Ok(Report {
            project: project.to_owned(),
            notes: vec![
                "allow boxes with `cy box add` or `cy secret allow`, then set values with \
                 `cy secret set`"
                    .to_owned(),
            ],
            ..Report::default()
        })
    }

    fn session<'a>(&'a self, tools: &'a Tools) -> Result<Session<'a>> {
        let recipients = self.recipients()?;
        let signing = tools.unseal(&format!(
            "sign the secrets manifest of {}",
            recipients.project
        ))?;
        let mut report = Report {
            project: recipients.project.clone(),
            ..Report::default()
        };
        let previous = match self.manifest(&signing.verifying_key(), &recipients.project) {
            Ok(m) => Some(m),
            Err(e) => {
                if self.read(MANIFEST_FILE)?.is_some() {
                    report
                        .notes
                        .push(format!("the existing manifest is not trusted: {e}"));
                }
                None
            }
        };
        let bindings = previous
            .as_ref()
            .map(|m| m.bindings.clone())
            .unwrap_or_default();
        let seen = super::serials::highest(&tools.state_dir, &recipients.project)?;
        let from = previous.as_ref().map_or(0, |m| m.serial);
        if previous.is_some() && from < seen {
            return Err(Error::Failed(format!(
                "this checkout's secrets manifest (serial {from}) is older than serial {seen} \
                 this box has accepted from the default branch of {}; pull the default branch \
                 first, so old content is not signed again as new",
                recipients.project
            )));
        }
        let serial = from.max(seen).checked_add(1).ok_or_else(|| {
            Error::Failed("the secrets manifest serial cannot go any higher".to_owned())
        })?;
        Ok(Session {
            checkout: self,
            tools,
            recipients,
            signing,
            previous,
            bindings,
            serial,
            written: BTreeSet::new(),
            report,
        })
    }

    /// `cy secret allow <file> --box <name>…`.
    ///
    /// # Errors
    ///
    /// Invalid names, an unregistered box, a production file, an uncovered existing file, or a
    /// sops failure.
    pub fn allow(&self, tools: &Tools, file: &str, boxes: &[String]) -> Result<Report> {
        check_file(file)?;
        for b in boxes {
            check_box(b)?;
        }
        let mut s = self.session(tools)?;
        s.recipients.allow(file, boxes)?;
        s.check_covered(&[file.to_owned()])?;
        s.checkout.write_recipients(&s.recipients)?;
        s.update_keys(file, false)?;
        s.finish()
    }

    /// `cy secret set <file> <key>`: creates the file if needed and sets `key` to `value`.
    ///
    /// # Errors
    ///
    /// Invalid names, an uncovered existing file, or a sops failure.
    pub fn set(&self, tools: &Tools, file: &str, key: &str, value: &Value) -> Result<Report> {
        check_file(file)?;
        check_key(key)?;
        let mut s = self.session(tools)?;
        s.check_covered(&[file.to_owned()])?;
        if !s.recipients.files.contains_key(file) {
            s.recipients.allow(file, &[])?;
            s.report.notes.push(format!(
                "`{file}` is new and owner-only; allow boxes with `cy secret allow {file} --box \
                 <name>`"
            ));
        }
        s.checkout.write_recipients(&s.recipients)?;
        let config = s.checkout.path(SOPS_CONFIG_FILE);
        let path = s.checkout.path(&secret_path(file));
        match s.checkout.info(file)? {
            None => {
                let quoted = Zeroizing::new(
                    serde_json::to_string(value.expose())
                        .map_err(|e| Error::Failed(e.to_string()))?,
                );
                // Key names are [A-Za-z0-9._-], so the key needs no escaping.
                let plaintext = Value::new(format!("{{\"{key}\":{}}}", quoted.as_str()));
                let relative = super::relative_path(file);
                tools.sops.create(
                    &config,
                    &path,
                    &relative,
                    &plaintext,
                    &[value.expose(), plaintext.expose()],
                )?;
            }
            Some((bytes, info)) => {
                s.require_covered(file, &bytes)?;
                let box_id = s.box_identity();
                let key_for = s.decrypt_key(&info, box_id.as_ref())?;
                tools.sops.set(&config, &path, key, value, key_for)?;
            }
        }
        s.written.insert(file.to_owned());
        s.finish()
    }

    /// `cy box add <name> --recipient <r> [--file <f>]…`: registers the box and allows it on the
    /// files.
    ///
    /// # Errors
    ///
    /// Invalid input, a name already used for another recipient, or a sops failure.
    pub fn box_add(
        &self,
        tools: &Tools,
        name: &str,
        recipient: &str,
        files: &[String],
    ) -> Result<Report> {
        check_box(name)?;
        check_recipient(recipient)?;
        for f in files {
            check_file(f)?;
        }
        let mut s = self.session(tools)?;
        match s.recipients.boxes.get(name) {
            Some(b) if b.recipient != recipient => {
                return Err(Error::Failed(format!(
                    "box `{name}` is already registered with another recipient; remove it first"
                )));
            }
            _ => {}
        }
        s.recipients.boxes.insert(
            name.to_owned(),
            BoxEntry {
                recipient: recipient.to_owned(),
            },
        );
        for f in files {
            s.recipients.allow(f, &[name.to_owned()])?;
        }
        s.check_covered(files)?;
        s.checkout.write_recipients(&s.recipients)?;
        for f in files {
            s.update_keys(f, true)?;
        }
        s.finish()
    }

    /// `cy box remove <name>`: drops the box from every file, updates and rotates each file it
    /// could read, and lists the values to rotate at their source.
    ///
    /// # Errors
    ///
    /// An unknown box or a sops failure.
    pub fn box_remove(&self, tools: &Tools, name: &str) -> Result<Report> {
        check_box(name)?;
        let mut s = self.session(tools)?;
        let recipient = s
            .recipients
            .boxes
            .get(name)
            .map(|b| b.recipient.clone())
            .ok_or_else(|| Error::Failed(format!("no box named `{name}` in {RECIPIENTS_FILE}")))?;
        let mut affected: BTreeSet<String> = s.recipients.files_of(name).into_iter().collect();
        for file in s.checkout.files_on_disk() {
            if let Ok(Some((_, info))) = s.checkout.info(&file)
                && info.recipients.contains(&recipient)
            {
                affected.insert(file);
            }
        }
        for entry in s.recipients.files.values_mut() {
            entry.boxes.remove(name);
        }
        s.recipients.boxes.remove(name);
        s.checkout.write_recipients(&s.recipients)?;
        let config = s.checkout.path(SOPS_CONFIG_FILE);
        for file in &affected {
            let Some((bytes, info)) = s.checkout.info(file)? else {
                continue;
            };
            if !s.covered(file, &bytes) {
                s.report.notes.push(format!(
                    "`{file}` is not covered by the signed manifest; it was left as it is and \
                     is never read - delete it"
                ));
                continue;
            }
            if !s.recipients.files.contains_key(file) {
                s.recipients.allow(file, &[])?;
                s.checkout.write_recipients(&s.recipients)?;
            }
            let owner = s.tools.owner_identity(&s.recipients)?;
            let path = s.checkout.path(&secret_path(file));
            s.tools.sops.update_keys(&config, &path, Key::Age(owner))?;
            s.tools.sops.rotate(&config, &path, Key::Age(owner))?;
            s.written.insert(file.clone());
            s.report
                .rotate
                .extend(info.keys.iter().map(|k| format!("{file}/{k}")));
        }
        if !s.report.rotate.is_empty() {
            s.report.notes.push(format!(
                "`{name}` could read the values listed under rotate; git history keeps their \
                 old ciphertext, so rotate each one at its source"
            ));
        }
        s.finish()
    }

    /// `cy secret list`: names only, never values.
    ///
    /// # Errors
    ///
    /// `recipients.toml` is missing or invalid.
    pub fn list(&self, tools: &Tools) -> Result<Listing> {
        let recipients = self.recipients()?;
        let key = tools.owner_verifying_key().ok().or_else(|| {
            identity::owner_public_key(&tools.state_dir)
                .ok()
                .and_then(|p| identity::parse_verifying_key(&p).ok())
        });
        let (manifest, problem) = match &key {
            Some(k) => match self.manifest(k, &recipients.project) {
                Ok(m) => (Some(m), None),
                Err(e) => (None, Some(e.to_string())),
            },
            None => (
                None,
                Some("no owner key to verify the manifest with".to_owned()),
            ),
        };
        let mut names: BTreeSet<String> = recipients.files.keys().cloned().collect();
        names.extend(self.files_on_disk());
        let mut files = Vec::new();
        for name in names {
            let boxes = recipients
                .files
                .get(&name)
                .map(|e| e.boxes.iter().cloned().collect())
                .unwrap_or_default();
            let (exists, keys, status) = match self.info(&name) {
                Ok(Some((bytes, info))) => {
                    let status = match (&manifest, key.is_some()) {
                        (_, false) => "unverified",
                        (Some(m), _) if m.covers(&name, &bytes) => "signed",
                        _ => "unsigned",
                    };
                    (true, info.keys, status)
                }
                Ok(None) => (false, Vec::new(), "missing"),
                Err(_) => (true, Vec::new(), "unsigned"),
            };
            files.push(FileOut {
                name,
                boxes,
                exists,
                keys,
                manifest: status.to_owned(),
            });
        }
        Ok(Listing {
            project: recipients.project.clone(),
            boxes: recipients
                .boxes
                .iter()
                .map(|(n, b)| (n.clone(), b.recipient.clone()))
                .collect(),
            files,
            manifest_problem: problem,
        })
    }
}

impl Checkout {
    /// `cy bind add`: adds `binding` to the signed manifest, replacing a binding of the same
    /// name (one cdhash per binding). Each bound secret must be in a file the manifest signs.
    ///
    /// # Errors
    ///
    /// An invalid binding, a bound key held by another binding, a secret file the manifest does
    /// not cover, or a signing failure.
    pub fn bind_add(&self, tools: &Tools, binding: manifest::Binding) -> Result<Report> {
        binding.validate()?;
        let mut s = self.session(tools)?;
        for name in &binding.secrets {
            let (file, _) = manifest::split_secret(name)?;
            let covered = s
                .previous
                .as_ref()
                .is_some_and(|m| m.files.contains_key(file));
            if !covered {
                return Err(Error::Failed(format!(
                    "`{name}`: secret file `{file}` is not in the signed manifest; set its \
                     values with `cy secret set` first"
                )));
            }
            if let Some(other) = s
                .bindings
                .values()
                .find(|b| b.name != binding.name && b.secrets.contains(name))
            {
                return Err(Error::Failed(format!(
                    "`{name}` is already bound to `{}`; remove that binding first",
                    other.name
                )));
            }
        }
        if let Some(old) = s.bindings.get(&binding.name)
            && old.cdhash != binding.cdhash
        {
            s.report.notes.push(format!(
                "binding `{}` replaced: cdhash {} → {}",
                binding.name, old.cdhash, binding.cdhash
            ));
        }
        s.report.notes.push(format!(
            "commit and push {MANIFEST_FILE} and its signature; `cy exec {} {}` reads the \
             default branch",
            s.recipients.project, binding.name
        ));
        s.bindings.insert(binding.name.clone(), binding);
        s.finish()
    }

    /// `cy bind remove`: drops the binding from the signed manifest.
    ///
    /// # Errors
    ///
    /// No such binding, or a signing failure.
    pub fn bind_remove(&self, tools: &Tools, name: &str) -> Result<Report> {
        check_box(name).map_err(|_| Error::Usage(format!("invalid binding name `{name}`")))?;
        let mut s = self.session(tools)?;
        if s.bindings.remove(name).is_none() {
            return Err(Error::Failed(format!(
                "the signed manifest has no binding `{name}`"
            )));
        }
        s.finish()
    }

    /// `cy secret sign`: signs the manifest again with the next serial and nothing else changed
    /// (moves a project whose manifest predates serials to serial manifests).
    ///
    /// # Errors
    ///
    /// No trusted manifest in the checkout, or a signing failure.
    pub fn sign(&self, tools: &Tools) -> Result<Report> {
        let s = self.session(tools)?;
        if s.previous.is_none() {
            return Err(Error::Failed(
                "there is no secrets manifest signed by this box's owner key to sign again"
                    .to_owned(),
            ));
        }
        s.finish()
    }

    /// `cy bind list`: the bindings of the signed manifest in this checkout.
    ///
    /// # Errors
    ///
    /// `recipients.toml` is missing, or no owner key or verified manifest.
    pub fn bind_list(&self, tools: &Tools) -> Result<(String, Vec<manifest::Binding>)> {
        let recipients = self.recipients()?;
        let key = tools.owner_verifying_key()?;
        let m = self.manifest(&key, &recipients.project)?;
        Ok((recipients.project, m.bindings.into_values().collect()))
    }
}

impl Session<'_> {
    fn covered(&self, file: &str, bytes: &[u8]) -> bool {
        self.previous
            .as_ref()
            .is_some_and(|m| m.covers(file, bytes))
    }

    /// Refuses, before anything is written, when one of `files` exists uncovered.
    fn check_covered(&self, files: &[String]) -> Result<()> {
        for file in files {
            if let Some((bytes, _)) = self.checkout.info(file)? {
                self.require_covered(file, &bytes)?;
            }
        }
        Ok(())
    }

    fn require_covered(&self, file: &str, bytes: &[u8]) -> Result<()> {
        if self.covered(file, bytes) {
            Ok(())
        } else {
            Err(Error::Failed(format!(
                "`{file}` exists but the signed manifest does not cover its current content, so \
                 its values may not be the owner's; delete {} and set its values again",
                secret_path(file)
            )))
        }
    }

    /// This box's identity for handing to sops, only while it is a plain file: a Keychain-held
    /// identity never leaves `cy` (sops would get it in its environment), so owner writes then
    /// use the owner's identity.
    fn box_identity(&self) -> Option<Identity> {
        if super::root::location(&self.tools.state_dir)
            .ok()
            .flatten()
            .is_some()
        {
            return None;
        }
        identity::file_identity(&self.tools.state_dir, false).ok()
    }

    /// This box's identity when it is a recipient of the file, else the owner's from 1Password.
    fn decrypt_key<'k>(&'k self, info: &FileInfo, box_id: Option<&'k Identity>) -> Result<Key<'k>> {
        match box_id {
            Some(id) if info.recipients.iter().any(|r| r == id.recipient()) => Ok(Key::Age(id)),
            _ => self.tools.owner_identity(&self.recipients).map(Key::Age),
        }
    }

    /// Re-encrypts an existing file for its new recipient list; `owner` forces the owner
    /// identity (box commands).
    fn update_keys(&mut self, file: &str, owner: bool) -> Result<()> {
        let Some((bytes, info)) = self.checkout.info(file)? else {
            return Ok(());
        };
        self.require_covered(file, &bytes)?;
        let config = self.checkout.path(SOPS_CONFIG_FILE);
        let path = self.checkout.path(&secret_path(file));
        let box_id = if owner { None } else { self.box_identity() };
        let key = self.decrypt_key(&info, box_id.as_ref())?;
        self.tools.sops.update_keys(&config, &path, key)?;
        self.written.insert(file.to_owned());
        Ok(())
    }

    /// Signs and writes the new manifest.
    fn finish(mut self) -> Result<Report> {
        let mut next = Manifest::new(&self.recipients.project);
        next.serial = self.serial;
        next.bindings = std::mem::take(&mut self.bindings);
        let mut on_disk: BTreeSet<String> = self.checkout.files_on_disk().into_iter().collect();
        on_disk.extend(self.recipients.files.keys().cloned());
        for file in &on_disk {
            let Some(bytes) = self.checkout.read(&secret_path(file)).ok().flatten() else {
                continue;
            };
            let keep = self.written.contains(file) || self.covered(file, &bytes);
            if keep && check_file(file).is_ok() {
                next.files.insert(file.clone(), manifest::digest(&bytes));
            } else {
                self.report.unsigned.push(file.clone());
            }
        }
        let (text, sig) = next.sign(&self.signing);
        write_file(&self.checkout.path(MANIFEST_FILE), text.as_bytes())?;
        write_file(&self.checkout.path(SIGNATURE_FILE), sig.as_bytes())?;
        self.report.written = self.written.iter().cloned().collect();
        self.report.signed = next.files.keys().cloned().collect();
        self.report.serial = Some(next.serial);
        if !self.report.unsigned.is_empty() {
            self.report.notes.push(
                "files listed under unsigned are not covered by the manifest and are never \
                 read; delete them or set their values again"
                    .to_owned(),
            );
        }
        self.report
            .notes
            .push("commit and push .cylinder/ to the default branch".to_owned());
        Ok(self.report)
    }
}

/// `cy secret owner-key init`: creates the sealed owner signing key; returns its public key.
///
/// # Errors
///
/// A key exists, the passphrase is missing or mismatched, or the key cannot be written.
pub fn owner_key_init(tools: &Tools) -> Result<String> {
    if super::root::owner_in_keychain(&tools.state_dir)? {
        return Err(Error::Failed(
            "this box keeps its owner key in the Keychain (`cy keychain init`), confirmed with \
             Touch ID or the account password; it needs no passphrase-sealed key"
                .to_owned(),
        ));
    }
    let path = tools.state_dir.join(identity::OWNER_KEY_FILE);
    if path.exists() {
        return Err(Error::Failed(format!(
            "an owner signing key already exists at {}",
            path.display()
        )));
    }
    let passphrase = tools
        .passphrase
        .read("New owner passphrase (signs secret manifests)", true)?;
    identity::create_owner_key(&tools.state_dir, &passphrase)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn checkout_files_are_replaced_without_group_or_other_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".cylinder/secrets/agent.sops.json");
        write_file(&path, b"one").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();
        write_file(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode & !CHECKOUT_MODE, 0, "{mode:o}");
        let entries = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(entries, 1, "no temporary file left");
    }
}
