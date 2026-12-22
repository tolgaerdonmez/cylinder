//! The trust model that replaces a sandbox: plugins run fully trusted, so installing one is a
//! deliberate, pinned and audited decision.
//!
//! - Installing copies the plugin into a read-only, content-addressed store under the state
//!   directory (`plugins/store/<hash>`) and pins it in the owner config (`cylinder.toml`):
//!
//!   ```toml
//!   [plugins.greeter]
//!   source = "github:acme/greeter@v1.0.0"    # as given to `cy plugin add`
//!   resolved = "git+https://github.com/acme/greeter.git#<commit>"   # what `sync` fetches
//!   version = "1.0.0"
//!   hash = "sha256:…"        # the tree hash; checked before any plugin code runs
//!   manifest = "sha256:…"    # the manifest file; checked when the plugin loads
//!   signed = true
//!   publisher = "acme"
//!   enabled = true
//!   guard = true             # it is asked about every new request (see `super::guards`)
//!   guard_timeout = "5s"     # yours to add: how long it has for its answer, 1s to 30s
//!   take_back = true         # disabled with open effects: loaded only to undo them
//!   [plugins.greeter.config]
//!   greeting = "hi"
//!   ```
//!
//! - A `cylinder-plugin.sig` next to the manifest is an SSH signature (namespace
//!   `cylinder-plugin`) over the line `sha256:<tree hash>`; it must verify against a publisher in
//!   `[trust.publishers]` (`name = "ssh-ed25519 AAAA…"`). An unsigned plugin needs `--unsigned`.
//! - Install, upgrade, `--abandon`, and turning off a plugin with a guard are capabilities the
//!   kernel decides (`cylinder:plugins/<name>#install`, `#abandon`, `#disable`), `strong` unless the
//!   owner's `policy.toml` says otherwise.
//! - A project's `.cylinder/cylinder.toml` may only `requires = [...]` plugins: reported, never
//!   installed.
//! - A pin loads only when this machine's approval record (see [`approvals`](super::approvals))
//!   names the same tree hash; the record also holds the pinned interpreter.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use cylinder_core::{Cause, Journal};
use cylinder_plugin_host::tree::{file_hash, files, tree_hash};
use cylinder_plugin_host::{Installed, Interpreter};
use cylinder_plugin_sdk::manifest::{MANIFEST_FILE, Manifest, SIGNATURE_FILE};
use serde::Serialize;
use serde_json::{Value, json};
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, value};

use super::approvals::{self, Approval};
use crate::kernel::{KernelConfig, RuleSet};

/// The owner config file.
pub const CONFIG_FILE: &str = "cylinder.toml";
/// The owner policy file.
pub const POLICY_FILE: &str = "policy.toml";
/// The SSH signature namespace.
pub const NAMESPACE: &str = "cylinder-plugin";
/// The audit attribution of `cy plugin` commands.
pub const KERNEL: &str = "kernel";

/// Why a trust operation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TrustError {
    /// A file could not be read or written.
    #[error("{0}")]
    Io(String),
    /// The manifest or a config file is invalid.
    #[error("{0}")]
    Invalid(String),
    /// The plugin is not signed and `--unsigned` was not given.
    #[error("plugin `{0}` is not signed")]
    Unsigned(String),
    /// The signature does not verify against a trusted publisher.
    #[error("plugin `{name}` has a signature no trusted publisher made: {reason}")]
    BadSignature {
        /// The plugin.
        name: String,
        /// Why.
        reason: String,
    },
    /// No such installed plugin.
    #[error("plugin `{0}` is not installed")]
    NotInstalled(String),
    /// Already installed (use upgrade).
    #[error("plugin `{0}` is already installed")]
    AlreadyInstalled(String),
    /// A source could not be fetched or was refused.
    #[error("{0}")]
    Source(String),
    /// A fetched tree does not have the hash it must have.
    #[error("plugin `{name}`: the fetched tree is {found}, but {expected} is pinned")]
    HashMismatch {
        /// The plugin.
        name: String,
        /// The hash it must have.
        expected: String,
        /// The hash fetched.
        found: String,
    },
    /// Durable effects of the plugin's kinds are still open.
    #[error("plugin `{name}` still has {count} open durable effect(s) ({kinds})")]
    OpenEffects {
        /// The plugin.
        name: String,
        /// How many.
        count: usize,
        /// Which kinds.
        kinds: String,
    },
    /// The plugin counts on something this version of `cy` never calls.
    #[error(
        "plugin `{name}` would do less than it says: this version of cy never calls its {}",
        what.join(", ")
    )]
    NeverCalled {
        /// The plugin.
        name: String,
        /// Its kinds and listeners that are never called.
        what: Vec<String>,
    },
    /// Another installed plugin has the kind.
    #[error("plugin `{name}` cannot be installed: {why}")]
    KindTaken {
        /// The plugin.
        name: String,
        /// Which kind, and whose it is.
        why: String,
    },
    /// The new version lost a kind that still has something to take back.
    #[error("the new version of plugin `{name}` could not take back what {kinds} handed out")]
    KindDropped {
        /// The plugin.
        name: String,
        /// The take-back steps it lost, with how much is open.
        kinds: String,
    },
    /// The plugin uses a name that is cylinder's own.
    #[error("plugin `{name}` cannot be installed: {why}")]
    ReservedName {
        /// The plugin.
        name: String,
        /// Which name, and what it belongs to.
        why: String,
    },
}

/// Refuses a plugin with a name that is cylinder's own (see [`super::names`]) or a part this version
/// never calls (see [`super::never_called`]).
///
/// # Errors
///
/// [`TrustError::ReservedName`] or [`TrustError::NeverCalled`].
pub fn check_manifest(manifest: &Manifest) -> Result<(), TrustError> {
    if let Some(why) = super::names::problem(manifest) {
        return Err(TrustError::ReservedName {
            name: manifest.name.clone(),
            why,
        });
    }
    let what = super::never_called(manifest);
    if what.is_empty() {
        return Ok(());
    }
    Err(TrustError::NeverCalled {
        name: manifest.name.clone(),
        what,
    })
}

impl TrustError {
    /// A stable code.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "io",
            Self::Invalid(_) => "plugin-invalid",
            Self::Unsigned(_) => "plugin-unsigned",
            Self::BadSignature { .. } => "plugin-bad-signature",
            Self::NotInstalled(_) => "plugin-not-installed",
            Self::AlreadyInstalled(_) => "plugin-already-installed",
            Self::Source(_) => "plugin-source",
            Self::HashMismatch { .. } => "plugin-hash-mismatch",
            Self::OpenEffects { .. } => "plugin-open-effects",
            Self::NeverCalled { .. } => "plugin-never-called",
            Self::ReservedName { .. } => "plugin-reserved-name",
            Self::KindTaken { .. } => "plugin-kind-taken",
            Self::KindDropped { .. } => "plugin-kind-dropped",
        }
    }

    /// What to do about it.
    #[must_use]
    pub fn hint(&self) -> Option<String> {
        match self {
            Self::Unsigned(_) => Some("pass `--unsigned` to install it unsigned".to_owned()),
            Self::BadSignature { .. } => Some(
                "add the publisher's key under [trust.publishers] in the owner config".to_owned(),
            ),
            Self::NotInstalled(name) => {
                Some(format!("install it with `cy plugin add <source>` ({name})"))
            }
            Self::AlreadyInstalled(name) => {
                Some(format!("use `cy plugin upgrade {name} [<source>]`"))
            }
            Self::NeverCalled { .. } => Some(
                "a plugin that judges requests declares a `[guard]`; one that gives access hands it \
                 out per run or per grant and needs no secret of its own"
                    .to_owned(),
            ),
            Self::ReservedName { .. } => Some(
                "a plugin cannot replace a part of cylinder or look like one; its author has to \
                 rename it"
                    .to_owned(),
            ),
            Self::KindTaken { .. } => {
                Some("remove that plugin first, if this one is to replace it".to_owned())
            }
            Self::KindDropped { .. } => Some(
                "end the grants that hold them (`cy grant list`), or run `cy gc`, then upgrade"
                    .to_owned(),
            ),
            Self::OpenEffects { .. } => Some(
                "end the grants that own them first, or pass `--abandon` (a `strong` decision)"
                    .to_owned(),
            ),
            _ => None,
        }
    }
}

fn io(path: &Path, e: &impl std::fmt::Display) -> TrustError {
    TrustError::Io(format!("{}: {e}", path.display()))
}

/// A plugin's pin in the owner config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a key of its own in the owner config"
)]
pub struct Pin {
    /// The plugin name.
    pub name: String,
    /// Where it was installed from.
    pub source: String,
    /// The reproducible form of the source (`git+<url>#<commit>` or a download URL).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved: Option<String>,
    /// The manifest's version.
    pub version: String,
    /// The tree hash.
    pub hash: String,
    /// The manifest file's hash.
    pub manifest: String,
    /// Whether it was signed.
    pub signed: bool,
    /// The publisher whose signature verified.
    pub publisher: Option<String>,
    /// Whether it loads.
    pub enabled: bool,
    /// Whether it is asked about every new request. It stands here so that a guard whose files are
    /// gone still counts, and can be turned off without reading them.
    pub guard: bool,
    /// The owner's time limit for its answers, as written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guard_timeout: Option<String>,
    /// Whether it is disabled but still undoes the effects it had open then.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub take_back: bool,
}

/// The owner config, edited in place with its formatting kept.
#[derive(Debug, Clone)]
pub struct OwnerConfig {
    path: PathBuf,
    doc: DocumentMut,
}

fn toml_to_json(item: &toml::Value) -> Value {
    serde_json::to_value(item).unwrap_or(Value::Null)
}

impl OwnerConfig {
    /// Reads `<dir>/cylinder.toml` (an absent file is empty).
    ///
    /// # Errors
    ///
    /// An unreadable or invalid file.
    pub fn load(dir: &Path) -> Result<Self, TrustError> {
        let path = dir.join(CONFIG_FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(io(&path, &e)),
        };
        let doc = text
            .parse::<DocumentMut>()
            .map_err(|e| TrustError::Invalid(format!("{}: {e}", path.display())))?;
        let entries = |item: &Item| {
            item.as_table_like()
                .is_some_and(|t| t.iter().all(|(_, entry)| entry.is_table_like()))
        };
        if !doc.get("plugins").is_none_or(entries) {
            return Err(TrustError::Invalid(format!(
                "{}: `plugins` and each entry in it must be tables",
                path.display()
            )));
        }
        Ok(Self { path, doc })
    }

    fn table(&self) -> toml::Table {
        toml::from_str(&self.doc.to_string()).unwrap_or_default()
    }

    /// Every pinned plugin.
    #[must_use]
    pub fn pins(&self) -> BTreeMap<String, Pin> {
        let table = self.table();
        let Some(plugins) = table.get("plugins").and_then(toml::Value::as_table) else {
            return BTreeMap::new();
        };
        let s = |t: &toml::Table, k: &str| {
            t.get(k)
                .and_then(toml::Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let flag = |t: &toml::Table, k: &str| t.get(k).and_then(toml::Value::as_bool);
        plugins
            .iter()
            .filter_map(|(name, entry)| {
                let t = entry.as_table()?;
                t.get("hash")?;
                Some((
                    name.clone(),
                    Pin {
                        name: name.clone(),
                        source: s(t, "source"),
                        resolved: t
                            .get("resolved")
                            .and_then(toml::Value::as_str)
                            .map(str::to_owned),
                        version: s(t, "version"),
                        hash: s(t, "hash"),
                        manifest: s(t, "manifest"),
                        signed: flag(t, "signed").unwrap_or(false),
                        publisher: t
                            .get("publisher")
                            .and_then(toml::Value::as_str)
                            .map(str::to_owned),
                        enabled: flag(t, "enabled").unwrap_or(true),
                        guard: flag(t, "guard").unwrap_or(false),
                        // Whatever else stands there is no time limit, and the guard then fails.
                        guard_timeout: t
                            .get("guard_timeout")
                            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned)),
                        take_back: flag(t, "take_back").unwrap_or(false),
                    },
                ))
            })
            .collect()
    }

    /// The pin of `name`.
    #[must_use]
    pub fn pin(&self, name: &str) -> Option<Pin> {
        self.pins().remove(name)
    }

    /// The entry of `name`, which may be written as a table or inline.
    fn entry(&mut self, name: &str) -> &mut dyn TableLike {
        let plugins = self.doc.entry("plugins").or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(true);
            Item::Table(t)
        });
        let inline = plugins.is_inline_table();
        plugins
            .as_table_like_mut()
            .expect("checked when the file was read")
            .entry(name)
            .or_insert_with(|| {
                if inline {
                    value(InlineTable::new())
                } else {
                    Item::Table(Table::new())
                }
            })
            .as_table_like_mut()
            .expect("checked when the file was read")
    }

    /// Writes `pin`, keeping the entry's other keys (such as its `config` and `guard_timeout`).
    pub fn set_pin(&mut self, pin: &Pin) {
        let t = self.entry(&pin.name);
        let mut set = |key: &str, item: Option<Item>| match item {
            Some(item) => {
                t.insert(key, item);
            }
            None => {
                t.remove(key);
            }
        };
        set("source", Some(value(pin.source.clone())));
        set("resolved", pin.resolved.clone().map(value));
        set("version", Some(value(pin.version.clone())));
        set("hash", Some(value(pin.hash.clone())));
        set("manifest", Some(value(pin.manifest.clone())));
        set("signed", Some(value(pin.signed)));
        set("publisher", pin.publisher.clone().map(value));
        set("enabled", Some(value(pin.enabled)));
        set("guard", pin.guard.then(|| value(true)));
        set("take_back", pin.take_back.then(|| value(true)));
    }

    /// Enables `name`.
    pub fn enable(&mut self, name: &str) {
        let entry = self.entry(name);
        entry.insert("enabled", value(true));
        entry.remove("take_back");
    }

    /// Disables `name`; with `take_back` it still loads to undo the effects it has open.
    pub fn disable(&mut self, name: &str, take_back: bool) {
        let entry = self.entry(name);
        entry.insert("enabled", value(false));
        if take_back {
            entry.insert("take_back", value(true));
        } else {
            entry.remove("take_back");
        }
    }

    /// Removes `name`'s entry, config included.
    pub fn remove(&mut self, name: &str) {
        if let Some(plugins) = self
            .doc
            .get_mut("plugins")
            .and_then(Item::as_table_like_mut)
        {
            plugins.remove(name);
        }
    }

    /// `[plugins.<name>.config]` as JSON (`null` when absent).
    #[must_use]
    pub fn plugin_config(&self, name: &str) -> Value {
        self.table()
            .get("plugins")
            .and_then(|p| p.get(name))
            .and_then(|e| e.get("config"))
            .map_or(Value::Null, toml_to_json)
    }

    /// The `[kernel]` section.
    ///
    /// # Errors
    ///
    /// An invalid section.
    pub fn kernel(&self) -> Result<KernelConfig, TrustError> {
        match self.table().get("kernel") {
            None => Ok(KernelConfig::default()),
            Some(v) => v.clone().try_into().map_err(|e| {
                TrustError::Invalid(format!("{}: [kernel]: {e}", self.path.display()))
            }),
        }
    }

    /// `[trust.publishers]`: name → SSH public key.
    #[must_use]
    pub fn publishers(&self) -> BTreeMap<String, String> {
        self.table()
            .get("trust")
            .and_then(|t| t.get("publishers"))
            .and_then(toml::Value::as_table)
            .map(|t| {
                t.iter()
                    .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned())))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The `[sources]` table, if any.
    #[must_use]
    pub fn sources(&self) -> Option<toml::Table> {
        self.table()
            .get("sources")
            .and_then(toml::Value::as_table)
            .cloned()
    }

    /// `[indexes.<name>] source = "..."`: name → source.
    #[must_use]
    pub fn indexes(&self) -> BTreeMap<String, String> {
        self.table()
            .get("indexes")
            .and_then(toml::Value::as_table)
            .map(|t| {
                t.iter()
                    .filter_map(|(k, v)| {
                        v.get("source")
                            .and_then(toml::Value::as_str)
                            .map(|s| (k.clone(), s.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Records index `name` with `source`.
    ///
    /// # Errors
    ///
    /// `indexes` or `indexes.<name>` is not a table.
    pub fn set_index(&mut self, name: &str, source: &str) -> Result<(), TrustError> {
        let invalid = |what: &str| {
            TrustError::Invalid(format!("{}: `{what}` is not a table", self.path.display()))
        };
        let indexes = self.doc.entry("indexes").or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(true);
            Item::Table(t)
        });
        let Some(indexes) = indexes.as_table_mut() else {
            return Err(invalid("indexes"));
        };
        let Some(entry) = indexes
            .entry(name)
            .or_insert_with(|| Item::Table(Table::new()))
            .as_table_mut()
        else {
            return Err(invalid(&format!("indexes.{name}")));
        };
        entry["source"] = value(source);
        Ok(())
    }

    /// Removes index `name`; whether it was there.
    pub fn remove_index(&mut self, name: &str) -> bool {
        self.doc
            .get_mut("indexes")
            .and_then(Item::as_table_mut)
            .is_some_and(|t| t.remove(name).is_some())
    }

    /// Writes the file atomically.
    ///
    /// # Errors
    ///
    /// The file cannot be written.
    pub fn save(&self) -> Result<(), TrustError> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| io(dir, &e))?;
        }
        let tmp = self.path.with_extension("toml.tmp");
        std::fs::write(&tmp, self.doc.to_string()).map_err(|e| io(&tmp, &e))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| io(&self.path, &e))
    }

    /// The file's current text.
    #[must_use]
    pub fn text(&self) -> String {
        self.doc.to_string()
    }

    /// The file's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// The owner's rules from `<dir>/policy.toml` (none when absent).
///
/// # Errors
///
/// An invalid rule file.
pub fn owner_rules(dir: &Path) -> Result<RuleSet, TrustError> {
    let path = dir.join(POLICY_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => RuleSet::from_toml(&path.display().to_string(), &text)
            .map_err(|e| TrustError::Invalid(e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(RuleSet::default()),
        Err(e) => Err(io(&path, &e)),
    }
}

/// The store directory of a tree hash.
#[must_use]
pub fn stored(state: &Path, hash: &str) -> PathBuf {
    state
        .join("plugins/store")
        .join(hash.strip_prefix("sha256:").unwrap_or(hash))
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

fn make_writable(dir: &Path) {
    let _ = set_mode(dir, 0o755);
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                make_writable(&path);
            } else {
                let _ = set_mode(&path, 0o644);
            }
        }
    }
}

/// Makes every directory of a stored tree read-only, so running the plugin cannot add files
/// (such as bytecode caches) to the tree its pin covers.
fn seal(dir: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if std::fs::symlink_metadata(&path)?.is_dir() {
            seal(&path)?;
        }
    }
    set_mode(dir, 0o555)
}

/// Deletes the stored copy of a tree hash.
pub fn delete_stored(state: &Path, hash: &str) {
    let dir = stored(state, hash);
    make_writable(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

/// Copies `src` into the store under its tree hash, read-only, and returns `(hash, dir)`.
///
/// # Errors
///
/// A symbolic link in the tree, or a copy error.
pub fn copy_into_store(state: &Path, src: &Path) -> Result<(String, PathBuf), TrustError> {
    let hash = tree_hash(src).map_err(|e| io(src, &e))?;
    let target = stored(state, &hash);
    if target.exists() {
        if tree_hash(&target).is_ok_and(|h| h == hash) {
            return Ok((hash, target));
        }
        make_writable(&target);
        std::fs::remove_dir_all(&target).map_err(|e| io(&target, &e))?;
    }
    let tmp = target.with_extension("tmp");
    if tmp.exists() {
        make_writable(&tmp);
        let _ = std::fs::remove_dir_all(&tmp);
    }
    let mut list = files(src).map_err(|e| io(src, &e))?;
    if src.join(SIGNATURE_FILE).is_file() {
        list.push((SIGNATURE_FILE.to_owned(), false));
    }
    for (rel, exec) in &list {
        let to = tmp.join(rel);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| io(parent, &e))?;
        }
        std::fs::copy(src.join(rel), &to).map_err(|e| io(&to, &e))?;
        set_mode(&to, if *exec { 0o555 } else { 0o444 }).map_err(|e| io(&to, &e))?;
    }
    std::fs::rename(&tmp, &target).map_err(|e| io(&target, &e))?;
    seal(&target).map_err(|e| io(&target, &e))?;
    Ok((hash, target))
}

/// Checks `src`'s signature over `hash`: `Ok(None)` when it has none, `Ok(Some(publisher))`
/// when a trusted publisher signed it.
///
/// # Errors
///
/// A signature that verifies against no trusted publisher.
pub fn verify_signature(
    name: &str,
    src: &Path,
    hash: &str,
    publishers: &BTreeMap<String, String>,
) -> Result<Option<String>, TrustError> {
    let sig = src.join(SIGNATURE_FILE);
    if !sig.is_file() {
        return Ok(None);
    }
    let bad = |reason: String| TrustError::BadSignature {
        name: name.to_owned(),
        reason,
    };
    if publishers.is_empty() {
        return Err(bad(
            "the owner config lists no trusted publishers".to_owned()
        ));
    }
    let lines = publishers.iter().fold(String::new(), |mut s, (p, key)| {
        let _ = writeln!(s, "{p} namespaces=\"{NAMESPACE}\" {key}");
        s
    });
    // A new file of this user with a name nobody can guess: in a shared folder another user could
    // otherwise prepare it and name the keys that count.
    let scratch = std::env::temp_dir().join(format!(
        "cylinder-signers-{}",
        crate::fsutil::random_hex(16)
    ));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&scratch)
        .and_then(|mut f| f.write_all(lines.as_bytes()))
        .map_err(|e| io(&scratch, &e))?;
    let mut found = None;
    for publisher in publishers.keys() {
        let mut cmd = Command::new("ssh-keygen");
        crate::privileged::harden(&mut cmd);
        let child = cmd
            .args(["-Y", "verify", "-f"])
            .arg(&scratch)
            .args(["-I", publisher, "-n", NAMESPACE, "-s"])
            .arg(&sig)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut child) = child else {
            let _ = std::fs::remove_file(&scratch);
            return Err(bad("`ssh-keygen` is not available".to_owned()));
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = writeln!(stdin, "{hash}");
        }
        if child.wait().is_ok_and(|s| s.success()) {
            found = Some(publisher.clone());
            break;
        }
    }
    let _ = std::fs::remove_file(&scratch);
    found
        .map(Some)
        .ok_or_else(|| bad("no trusted publisher's key verifies it".to_owned()))
}

/// A plugin checked and ready to pin.
#[derive(Debug, Clone)]
pub struct Candidate {
    /// Its manifest.
    pub manifest: Manifest,
    /// Its tree hash.
    pub hash: String,
    /// The publisher whose signature verified.
    pub publisher: Option<String>,
    /// The directory holding the tree (a local plugin, or a staging copy).
    pub dir: PathBuf,
    /// The source to pin (the directory, unless a remote source replaces it).
    pub source: String,
    /// The reproducible form of a remote source.
    pub resolved: Option<String>,
}

/// Reads and checks the plugin at `src`: manifest, tree hash, signature.
///
/// # Errors
///
/// An invalid manifest, a symbolic link, a bad signature, or no signature without `unsigned`.
pub fn candidate(
    src: &Path,
    publishers: &BTreeMap<String, String>,
    unsigned: bool,
) -> Result<Candidate, TrustError> {
    let manifest = Manifest::read(src).map_err(|e| TrustError::Invalid(e.to_string()))?;
    let hash = tree_hash(src).map_err(|e| io(src, &e))?;
    let publisher = verify_signature(&manifest.name, src, &hash, publishers)?;
    if publisher.is_none() && !unsigned {
        return Err(TrustError::Unsigned(manifest.name));
    }
    let dir = std::path::absolute(src).unwrap_or_else(|_| src.to_path_buf());
    Ok(Candidate {
        manifest,
        hash,
        publisher,
        source: dir.display().to_string(),
        dir,
        resolved: None,
    })
}

/// Records `action` for `subject` in the audit log.
///
/// # Errors
///
/// The audit append failed (and so the operation must fail).
pub fn audit(
    journal: &Journal,
    action: &str,
    subject: &str,
    data: &Value,
) -> Result<(), TrustError> {
    journal
        .store()
        .write(|tx| tx.audit(&Cause::new(KERNEL), action, subject, data))
        .map_err(|e| TrustError::Io(e.to_string()))
}

/// Copies the candidate into the store, records this machine's approval (with `interpreter`
/// and the `verdict` it satisfied) and the audit record of `action` in one transaction, then
/// pins it.
///
/// # Errors
///
/// A copy, write or audit error.
pub fn pin(
    state: &Path,
    config: &mut OwnerConfig,
    journal: &Journal,
    candidate: &Candidate,
    action: &str,
    verdict: &str,
    interpreter: Option<&Interpreter>,
) -> Result<Pin, TrustError> {
    let (hash, dir) = copy_into_store(state, &candidate.dir)?;
    let manifest_hash = file_hash(&dir.join(MANIFEST_FILE)).map_err(|e| io(&dir, &e))?;
    let enabled = config
        .pin(&candidate.manifest.name)
        .is_none_or(|p| p.enabled);
    let pin = Pin {
        name: candidate.manifest.name.clone(),
        source: candidate.source.clone(),
        resolved: candidate.resolved.clone(),
        version: candidate.manifest.version.clone(),
        hash,
        manifest: manifest_hash,
        signed: candidate.publisher.is_some(),
        publisher: candidate.publisher.clone(),
        enabled,
        guard: candidate.manifest.guard.is_some(),
        guard_timeout: None,
        take_back: false,
    };
    approvals::record(
        journal,
        &approvals::approval(&pin.name, &pin.hash, interpreter.cloned(), verdict),
        action,
        &json!({
            "version": pin.version,
            "hash": pin.hash,
            "source": pin.source,
            "signed": pin.signed,
            "publisher": pin.publisher,
            "interpreter": interpreter,
            "verdict": verdict,
        }),
    )?;
    config.set_pin(&pin);
    config.save()?;
    Ok(pin)
}

/// The stored manifest of a pinned plugin.
///
/// # Errors
///
/// The plugin is missing from the store, its manifest does not match the pin, or it is invalid.
pub fn stored_manifest(state: &Path, pin: &Pin) -> Result<(Manifest, PathBuf), TrustError> {
    let dir = stored(state, &pin.hash);
    let path = dir.join(MANIFEST_FILE);
    let found = file_hash(&path).map_err(|e| {
        TrustError::Invalid(format!(
            "plugin `{}` is missing from the store: {e}",
            pin.name
        ))
    })?;
    if found != pin.manifest {
        return Err(TrustError::Invalid(format!(
            "plugin `{}`: its stored manifest does not match its pin (expected {}, found {found}); \
             re-approve it with `cy plugin upgrade`",
            pin.name, pin.manifest
        )));
    }
    let manifest = Manifest::read(&dir).map_err(|e| TrustError::Invalid(e.to_string()))?;
    if manifest.name != pin.name {
        return Err(TrustError::Invalid(format!(
            "plugin `{}`: the stored manifest is named `{}`",
            pin.name, manifest.name
        )));
    }
    Ok((manifest, dir))
}

/// Why a pin does not load on this machine, if it does not: no approval record, or one for
/// another tree.
#[must_use]
pub fn unapproved(pin: &Pin, approval: Option<&Approval>) -> Option<String> {
    match approval {
        None => Some(format!(
            "plugin `{}` is not approved on this machine; approve it with `cy plugin sync`",
            pin.name
        )),
        Some(a) if a.hash != pin.hash => Some(format!(
            "plugin `{}` is pinned at {}, but this machine approved {}; approve it with \
             `cy plugin sync`",
            pin.name, pin.hash, a.hash
        )),
        Some(_) => None,
    }
}

/// `pin` ready to load, with its config and its approved interpreter.
///
/// # Errors
///
/// In words, why it does not load on this machine: not approved here, or not in the store as
/// pinned.
pub fn ready(
    state: &Path,
    config: &OwnerConfig,
    pin: &Pin,
    approval: Option<&Approval>,
) -> Result<Installed, String> {
    if let Some(problem) = unapproved(pin, approval) {
        return Err(problem);
    }
    let (manifest, dir) = stored_manifest(state, pin).map_err(|e| e.to_string())?;
    Ok(Installed {
        manifest,
        dir,
        config: config.plugin_config(&pin.name),
        pin: Some(pin.hash.clone()),
        interpreter: approval.and_then(|a| a.interpreter.clone()),
    })
}

/// What is left of a disabled plugin that still has to undo its effects: its compensators, and the
/// services they may need.
fn take_back_only(mut installed: Installed) -> Installed {
    let m = &mut installed.manifest;
    m.provides.clear();
    m.dispatch.clear();
    m.listen.clear();
    m.commands.clear();
    m.guard = None;
    installed
}

/// Every pinned plugin this machine approved and that is ready to load, and the problems of those
/// that cannot. A disabled one loads only while it has effects to undo, and only for that.
#[must_use]
pub fn installed(
    state: &Path,
    config: &OwnerConfig,
    approvals: &BTreeMap<String, Approval>,
) -> (Vec<Installed>, Vec<(String, String)>) {
    let mut ok = Vec::new();
    let mut problems = Vec::new();
    for pin in config.pins().into_values() {
        if !pin.enabled && !pin.take_back {
            continue;
        }
        match ready(state, config, &pin, approvals.get(&pin.name)) {
            Ok(installed) if pin.enabled => ok.push(installed),
            Ok(installed) => ok.push(take_back_only(installed)),
            Err(problem) => problems.push((pin.name, problem)),
        }
    }
    (ok, problems)
}

/// Open durable effects of the kinds `manifest` declares.
///
/// # Errors
///
/// A database error.
pub fn open_effects(
    journal: &Journal,
    manifest: &Manifest,
) -> Result<Vec<(String, usize)>, TrustError> {
    let live = journal
        .live_by_kind()
        .map_err(|e| TrustError::Io(e.to_string()))?;
    Ok(manifest
        .kinds()
        .into_keys()
        .filter_map(|k| live.get(&k).map(|n| (k, *n)))
        .collect())
}

/// The `requires` of the project around `cwd` (`.cylinder/cylinder.toml` in it or a parent).
/// Informative only: nothing is ever installed or enabled because of it.
#[must_use]
pub fn project_requires(cwd: &Path) -> Option<(PathBuf, Vec<String>)> {
    let mut dir = Some(cwd);
    while let Some(d) = dir {
        let path = d.join(".cylinder").join(CONFIG_FILE);
        if let Ok(text) = std::fs::read_to_string(&path) {
            let table: toml::Table = toml::from_str(&text).unwrap_or_default();
            let requires = table
                .get("requires")
                .and_then(toml::Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            return Some((path, requires));
        }
        dir = d.parent();
    }
    None
}
