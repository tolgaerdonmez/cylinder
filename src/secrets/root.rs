//! The Keychain root: this box's age identity, the owner's public key and the bindings this box
//! approved, held in one generic-password item of a macOS keychain whose ACL trusts only the
//! current `cy` (by cdhash).
//!
//! The item replaces `<state>/root/age.key`, which any program of the same user can read. A
//! marker `<state>/root/keychain.json` (not secret) says which keychain and account hold it;
//! without the marker the box uses the plain file as before.
//!
//! Measured limits (see the `codehash-exec` change): the ACL keeps the item's data secret, but
//! any program of the same user can delete the item or replace it with one of its own (its own
//! identity, owner key and ACL). So:
//!
//! - the root is only ever written by creating a fresh item with this `cy`'s ACL (`rewrite`),
//!   never into the item found under its name, and `migrate` never adopts an item it cannot
//!   show this box made;
//! - a replacement cannot carry the real identity (only this `cy` can read it), so it leaves
//!   `cy` with an identity that decrypts none of the box's files: the box stops working, and
//!   nothing already encrypted is revealed. `cy` cannot tell a replaced item from its own; the
//!   sign is the box's recipient changing, and the owner must not register a changed recipient
//!   without knowing why it changed.
//!
//! A `cy` with another cdhash (an update, or an old build) cannot read the item until the
//! owner approves it once at a Keychain prompt with `cy keychain trust`, which then rewrites
//! the item so only that `cy` is trusted.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::identity::{self, Identity, read_private, write_private};
use super::{Error, Result};

/// The marker file, relative to the state directory.
pub const MARKER_FILE: &str = "root/keychain.json";
/// The keychain service of every cylinder root item.
pub const SERVICE: &str = "cylinder";
/// The suffix of the staging item `cy keychain trust` writes first.
const STAGING: &str = ".next";

/// Where the root item lives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    /// Marker format version (1).
    pub version: u32,
    /// The keychain file; `None` is the user's default (login) keychain.
    pub keychain: Option<PathBuf>,
    /// The item's service.
    pub service: String,
    /// The item's account.
    pub account: String,
}

/// A binding this box approved, pinned so an older signed manifest cannot bring back another
/// program or free its keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    /// The approved cdhash.
    pub cdhash: String,
    /// The bound `<file>/<key>` names.
    pub secrets: BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    version: u32,
    kind: String,
    identity: String,
    owner_key: String,
    #[serde(default)]
    bound: BTreeMap<String, BTreeMap<String, Pin>>,
}

const KIND: &str = "cylinder-root";

/// The root, read from the Keychain.
pub struct Root {
    /// This box's age identity.
    pub identity: Identity,
    /// The owner's ed25519 public key (hex) that signs manifests.
    pub owner_key: String,
    /// Project → binding name → pin.
    pub bound: BTreeMap<String, BTreeMap<String, Pin>>,
    /// Where it lives.
    pub location: Location,
}

/// What the state directory has.
pub enum State {
    /// No marker: the box uses `root/age.key`.
    File,
    /// The root, readable by this `cy`.
    Ready(Root),
    /// The marker names an item this `cy` may not read (typically: `cy` was updated).
    Untrusted(Location, String),
    /// The marker names an item that does not exist.
    Missing(Location),
}

fn failed(e: impl std::fmt::Display) -> Error {
    Error::Failed(e.to_string())
}

impl Root {
    fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        let payload = Payload {
            version: 1,
            kind: KIND.to_owned(),
            identity: self.identity.expose().to_owned(),
            owner_key: self.owner_key.clone(),
            bound: self.bound.clone(),
        };
        serde_json::to_vec(&payload)
            .map(Zeroizing::new)
            .map_err(failed)
    }

    fn decode(bytes: &[u8], location: Location) -> Result<Self> {
        let payload: Payload = serde_json::from_slice(bytes).map_err(|_| {
            Error::Failed(
                "the Keychain root item does not hold a cylinder root (was it overwritten?)"
                    .to_owned(),
            )
        })?;
        let id_text = Zeroizing::new(payload.identity);
        if payload.version != 1 || payload.kind != KIND {
            return Err(Error::Failed(
                "the Keychain root item has an unknown format".to_owned(),
            ));
        }
        let identity = Identity::parse(&id_text)
            .map_err(|e| Error::Failed(format!("the Keychain root item: {e}")))?;
        identity::parse_verifying_key(&payload.owner_key)?;
        Ok(Self {
            identity,
            owner_key: payload.owner_key,
            bound: payload.bound,
            location,
        })
    }

    /// The owner key, parsed.
    ///
    /// # Errors
    ///
    /// Never for a loaded root (checked when read).
    pub fn owner_verifying_key(&self) -> Result<ed25519_dalek::VerifyingKey> {
        identity::parse_verifying_key(&self.owner_key)
    }

    /// The pin of `binding` in `project`.
    #[must_use]
    pub fn pin(&self, project: &str, binding: &str) -> Option<&Pin> {
        self.bound.get(project)?.get(binding)
    }

    /// Which pinned binding of `project` holds `<file>/<key>`.
    #[must_use]
    pub fn bound_by(&self, project: &str, name: &str) -> Option<&str> {
        self.bound
            .get(project)?
            .iter()
            .find(|(_, p)| p.secrets.contains(name))
            .map(|(b, _)| b.as_str())
    }

    /// Writes the root back (pins changed) into a fresh item this `cy` creates, never into the
    /// item that is there: a same-user program may have swapped that one for an item anyone can
    /// read since the root was loaded, and writing into it would hand over the identity.
    ///
    /// # Errors
    ///
    /// A Keychain step fails.
    pub fn save(&self) -> Result<()> {
        rewrite(&self.location, &self.encode()?)
    }
}

/// The marker, if the box uses the Keychain root.
///
/// # Errors
///
/// The marker exists but is unreadable or malformed.
pub fn location(state_dir: &Path) -> Result<Option<Location>> {
    let path = state_dir.join(MARKER_FILE);
    let Some(text) = read_private(&path)? else {
        return Ok(None);
    };
    let location: Location = serde_json::from_str(&text)
        .map_err(|e| Error::Failed(format!("{}: {e}", path.display())))?;
    if location.version != 1 {
        return Err(Error::Failed(format!(
            "{}: unsupported version {}",
            path.display(),
            location.version
        )));
    }
    Ok(Some(location))
}

/// Reads the root without any prompt.
///
/// # Errors
///
/// A malformed marker or payload, or a Keychain failure other than a missing or unreadable item.
pub fn load(state_dir: &Path) -> Result<State> {
    let Some(location) = location(state_dir)? else {
        return Ok(State::File);
    };
    read_at(location, false)
}

fn read_at(location: Location, interactive: bool) -> Result<State> {
    match platform::read(&location, &location.account, interactive)? {
        Read::Found(bytes) => Ok(State::Ready(Root::decode(&bytes, location)?)),
        Read::Denied(why) => Ok(State::Untrusted(location, why)),
        Read::Missing => {
            // An interrupted `cy keychain trust` leaves only the staging item.
            let staging = format!("{}{STAGING}", location.account);
            match platform::read(&location, &staging, interactive)? {
                Read::Found(bytes) => Ok(State::Ready(Root::decode(&bytes, location)?)),
                _ => Ok(State::Missing(location)),
            }
        }
    }
}

/// The root, or an error saying how to get it (bound secrets need it).
///
/// # Errors
///
/// No Keychain root on this box, or this `cy` cannot read it.
pub fn require(state_dir: &Path) -> Result<Root> {
    match load(state_dir)? {
        State::Ready(root) => Ok(root),
        State::File => Err(Error::Failed(
            "this box keeps its age identity in a plain file; bound secrets need the Keychain \
             root: run `cy keychain migrate` on a terminal"
                .to_owned(),
        )),
        State::Untrusted(_, why) => Err(untrusted(&why)),
        State::Missing(l) => Err(missing(&l)),
    }
}

fn untrusted(why: &str) -> Error {
    Error::Failed(format!(
        "this cy ({}) may not read the Keychain root ({why}); if you updated cy, run \
         `cy keychain trust` on a terminal and approve the Keychain prompt",
        self_cdhash().unwrap_or_else(|e| format!("cdhash unknown: {e}"))
    ))
}

fn missing(l: &Location) -> Error {
    Error::Failed(format!(
        "the Keychain root item ({} / {}) is gone; this box can no longer decrypt (re-create \
         the identity and re-add the box)",
        l.service, l.account
    ))
}

/// The box identity when the Keychain root is in use: `Ok(None)` without a marker.
///
/// # Errors
///
/// A marker exists but the root cannot be read.
pub fn identity(state_dir: &Path) -> Result<Option<Identity>> {
    match load(state_dir)? {
        State::File => Ok(None),
        State::Ready(root) => Ok(Some(root.identity)),
        State::Untrusted(_, why) => Err(untrusted(&why)),
        State::Missing(l) => Err(missing(&l)),
    }
}

/// This `cy`'s cdhash.
///
/// # Errors
///
/// Not macOS, or the signature cannot be read.
pub fn self_cdhash() -> std::result::Result<String, String> {
    platform::self_cdhash()
}

/// What `cy keychain migrate` did.
#[derive(Debug, Clone, Serialize)]
pub struct Migrated {
    /// The keychain file.
    pub keychain: String,
    /// The item's account.
    pub account: String,
    /// The box recipient.
    pub recipient: String,
    /// The owner key stored with it.
    pub owner_key: String,
    /// The cdhash the item trusts.
    pub trusted_cdhash: String,
    /// Whether the identity is new (no plain file existed).
    pub new_identity: bool,
    /// The plain file removed, if any.
    pub removed: Option<String>,
}

/// Whether a person is there to answer a Keychain prompt: stdin is a terminal and
/// `CYLINDER_NO_TTY` is unset. Prompts are only ever allowed then.
#[must_use]
pub fn interactive() -> bool {
    use std::io::IsTerminal as _;
    std::env::var_os("CYLINDER_NO_TTY").is_none() && std::io::stdin().is_terminal()
}

/// `cy keychain migrate`: moves (or creates) the box identity and the owner key into a
/// Keychain item trusted only by this `cy`, verifies it reads back, writes the marker and only
/// then removes `root/age.key`.
///
/// # Errors
///
/// No valid owner key, an item already exists that this `cy` cannot use, or a Keychain or
/// file error. Nothing is removed on error.
pub fn migrate(state_dir: &Path, keychain: Option<PathBuf>, owner_key: &str) -> Result<Migrated> {
    identity::parse_verifying_key(owner_key)?;
    let account = std::path::absolute(state_dir)
        .unwrap_or_else(|_| state_dir.to_path_buf())
        .display()
        .to_string();
    let location = Location {
        version: 1,
        keychain,
        service: SERVICE.to_owned(),
        account,
    };
    let marked = self::location(state_dir)?;
    if let Some(existing) = &marked
        && *existing != location
    {
        return Err(Error::Failed(format!(
            "this box already uses the Keychain root in {}; run `cy keychain status`",
            existing.keychain.as_deref().map_or_else(
                || "the login keychain".to_owned(),
                |p| p.display().to_string()
            )
        )));
    }
    let file = state_dir.join(identity::IDENTITY_FILE);
    let plain = read_private(&file)?;
    let (identity, new_identity) = match &plain {
        Some(text) => (
            Identity::parse(text).map_err(|e| Error::Failed(format!("{}: {e}", file.display())))?,
            false,
        ),
        None => (Identity::generate(), true),
    };
    let root = Root {
        identity,
        owner_key: owner_key.trim().to_owned(),
        bound: BTreeMap::new(),
        location: location.clone(),
    };
    let expected = match platform::read(&location, &location.account, interactive())? {
        Read::Missing => {
            platform::create(&location, &location.account, &root.encode()?)?;
            root.identity.recipient().to_owned()
        }
        Read::Found(bytes) => {
            keep_existing(&bytes, &location, &root, plain.is_some(), marked.is_some())?
        }
        Read::Denied(why) => return Err(untrusted(&why)),
    };
    write_marker(state_dir, &location)?;
    // Verify through the normal path, without prompts, before removing anything.
    let check = match load(state_dir)? {
        State::Ready(r) => r,
        State::Untrusted(_, why) => return Err(untrusted(&why)),
        State::Missing(l) => return Err(missing(&l)),
        State::File => return Err(Error::Failed("the marker was not written".to_owned())),
    };
    let got_recipient = check.identity.recipient().to_owned();
    if expected != got_recipient || check.owner_key != root.owner_key {
        return Err(Error::Failed(
            "the Keychain copy does not match; the plain file was kept".to_owned(),
        ));
    }
    let removed = if plain.is_some() {
        std::fs::remove_file(&file)
            .map_err(|e| Error::Failed(format!("{}: {e}", file.display())))?;
        Some(file.display().to_string())
    } else {
        None
    };
    Ok(Migrated {
        keychain: platform::keychain_path(&location),
        account: location.account,
        recipient: got_recipient,
        owner_key: check.owner_key,
        trusted_cdhash: self_cdhash().unwrap_or_default(),
        new_identity,
        removed,
    })
}

/// `migrate` found an item under the root's name: keep it only when this box can show it made
/// it (`root/age.key` holds the same identity, or the marker exists), and then rewrite it with
/// this `cy`'s ACL. Returns the recipient it holds.
fn keep_existing(
    bytes: &[u8],
    location: &Location,
    root: &Root,
    from_plain: bool,
    marked: bool,
) -> Result<String> {
    // A re-run after an interrupted or finished migration. Without the plain file and
    // without the marker nothing shows this box ever made the item: any same-user
    // program can create one under this name, with its own identity and an ACL it
    // chose, so adopting it would make its recipient this box's.
    let existing = Root::decode(bytes, location.clone())?;
    if !from_plain && !marked {
        return Err(Error::Failed(format!(
            "{} already has a cylinder item for this state directory, but this box \
             never migrated to it, so cy cannot tell who created it; nothing was \
             changed. If you did not create it, treat the box as tampered with. To \
             start over with a new identity, delete it (`security \
             delete-generic-password -s {} -a '{}'`) and run `cy keychain migrate` \
             again",
            platform::keychain_path(location),
            location.service,
            location.account
        )));
    }
    if from_plain && existing.identity.recipient() != root.identity.recipient() {
        return Err(Error::Failed(
            "the Keychain already holds a different cylinder identity for this state \
             directory; nothing was changed"
                .to_owned(),
        ));
    }
    if existing.owner_key != root.owner_key {
        return Err(Error::Failed(
            "the Keychain root holds another owner key; nothing was changed".to_owned(),
        ));
    }
    // Whoever created the item chose its ACL: write a fresh one only this cy can read.
    let keep = if from_plain { root } else { &existing };
    rewrite(location, &keep.encode()?)?;
    Ok(existing.identity.recipient().to_owned())
}

fn write_marker(state_dir: &Path, location: &Location) -> Result<()> {
    let path = state_dir.join(MARKER_FILE);
    let text = serde_json::to_string_pretty(location).map_err(failed)?;
    if path.exists() {
        return super::owner::write_atomic(&path, text.as_bytes());
    }
    write_private(&path, text.as_bytes())
}

/// What `cy keychain trust` did.
#[derive(Debug, Clone, Serialize)]
pub struct Trusted {
    /// The keychain file.
    pub keychain: String,
    /// The cdhash the item now trusts (only this one).
    pub trusted_cdhash: String,
}

/// `cy keychain trust`: reads the root (on a terminal macOS may prompt for the keychain
/// password, which the owner answers), then rewrites the item so only this `cy` is trusted:
/// a staging item first, then the main item, each read back before the next step.
///
/// # Errors
///
/// No marker, the read is denied (or there is no terminal for the prompt), or a Keychain step
/// fails. The staging item lets a later run finish an interrupted rewrite.
pub fn trust(state_dir: &Path) -> Result<Trusted> {
    let location = self::location(state_dir)?.ok_or_else(|| {
        Error::Failed("this box has no Keychain root; run `cy keychain migrate`".to_owned())
    })?;
    let interactive = interactive();
    let root = match read_at(location.clone(), interactive)? {
        State::Ready(root) => root,
        State::Untrusted(_, why) if !interactive => {
            return Err(Error::Pending(format!(
                "this cy may not read the Keychain root ({why}); run `cy keychain trust` on a \
                 terminal to approve it at the Keychain prompt"
            )));
        }
        State::Untrusted(_, why) => {
            return Err(Error::Failed(format!(
                "the Keychain did not release the root ({why})"
            )));
        }
        State::Missing(l) => return Err(missing(&l)),
        State::File => unreachable!("a marker exists"),
    };
    platform::allow_interaction(false);
    rewrite(&location, &root.encode()?)?;
    Ok(Trusted {
        keychain: platform::keychain_path(&location),
        trusted_cdhash: self_cdhash().unwrap_or_default(),
    })
}

/// Writes `bytes` as the root in items this `cy` creates (so their ACL trusts only it): a
/// staging item first, then the main item, each read back before the next step. Data is only
/// ever written by creating an item, never into an existing one, whose ACL may not be `cy`'s.
/// A same-user program that re-creates the main item in between makes the create fail; the
/// root then stays in the staging item, which only this `cy` can read.
fn rewrite(location: &Location, bytes: &[u8]) -> Result<()> {
    let staging = format!("{}{STAGING}", location.account);
    let readable = |account: &str| -> Result<()> {
        match platform::read(location, account, false)? {
            Read::Found(b) if b.as_slice() == bytes => Ok(()),
            _ => Err(Error::Failed(format!(
                "the rewritten Keychain item {account} does not read back; run \
                 `cy keychain trust` again"
            ))),
        }
    };
    platform::delete(location, &staging)?;
    platform::create(location, &staging, bytes)?;
    readable(&staging)?;
    platform::delete(location, &location.account)?;
    platform::create(location, &location.account, bytes)?;
    readable(&location.account)?;
    platform::delete(location, &staging)?;
    Ok(())
}

/// `cy keychain status` and the doctor line.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    /// `file`, `keychain`, `untrusted` or `missing`.
    pub root: String,
    /// The keychain file, when the marker names one.
    pub keychain: Option<String>,
    /// The item's account.
    pub account: Option<String>,
    /// This `cy`'s cdhash.
    pub cdhash: Option<String>,
    /// Whether this `cy` runs with the hardened runtime.
    pub hardened: Option<bool>,
    /// The box recipient, when readable.
    pub recipient: Option<String>,
    /// Bound bindings pinned on this box, as `<project>/<name>`.
    pub pinned: Vec<String>,
    /// Whether `root/age.key` still exists.
    pub plain_file: bool,
    /// A problem, if any.
    pub problem: Option<String>,
}

impl Status {
    /// The doctor's separation line.
    #[must_use]
    pub fn separation(&self) -> &'static str {
        match (self.root.as_str(), self.hardened) {
            ("keychain", Some(true)) => "keychain-bound (secrets only)",
            ("keychain", _) => "keychain-bound (secrets only; cy is not hardened)",
            _ if cfg!(target_os = "macos") => "none",
            _ => "unknown",
        }
    }
}

/// The Keychain root's status; never fails.
#[must_use]
pub fn status(state_dir: &Path) -> Status {
    let plain_file = state_dir.join(identity::IDENTITY_FILE).exists();
    let (cdhash, hardened) = match platform::self_signature() {
        Ok((c, h)) => (Some(c), Some(h)),
        Err(_) => (None, None),
    };
    let mut out = Status {
        root: "file".to_owned(),
        keychain: None,
        account: None,
        cdhash,
        hardened,
        recipient: None,
        pinned: Vec::new(),
        plain_file,
        problem: None,
    };
    match load(state_dir) {
        Err(e) => {
            "error".clone_into(&mut out.root);
            out.problem = Some(e.to_string());
        }
        Ok(State::File) => {}
        Ok(State::Ready(root)) => {
            "keychain".clone_into(&mut out.root);
            out.keychain = Some(platform::keychain_path(&root.location));
            out.account = Some(root.location.account.clone());
            out.recipient = Some(root.identity.recipient().to_owned());
            out.pinned = root
                .bound
                .iter()
                .flat_map(|(p, b)| b.keys().map(move |n| format!("{p}/{n}")))
                .collect();
            if plain_file {
                out.problem = Some(
                    "root/age.key still exists next to the Keychain root; finish with \
                     `cy keychain migrate`"
                        .to_owned(),
                );
            }
        }
        Ok(State::Untrusted(l, why)) => {
            "untrusted".clone_into(&mut out.root);
            out.keychain = Some(platform::keychain_path(&l));
            out.account = Some(l.account);
            out.problem = Some(untrusted(&why).to_string());
        }
        Ok(State::Missing(l)) => {
            "missing".clone_into(&mut out.root);
            out.keychain = Some(platform::keychain_path(&l));
            out.problem = Some(missing(&l).to_string());
            out.account = Some(l.account);
        }
    }
    out
}

// Only the macOS platform reads the Keychain; elsewhere every read fails before one is built.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
enum Read {
    Found(Zeroizing<Vec<u8>>),
    Missing,
    Denied(String),
}

#[cfg(target_os = "macos")]
mod platform {
    use cylinder_sys::keychain::{self, Keychain, Lookup};

    use super::{Error, Location, Read, Result};

    fn open(l: &Location) -> Result<Keychain> {
        match &l.keychain {
            Some(p) => Keychain::open(p),
            None => Keychain::default_keychain(),
        }
        .map_err(|e| Error::Failed(e.to_string()))
    }

    pub fn allow_interaction(on: bool) {
        keychain::allow_interaction(on);
    }

    pub fn keychain_path(l: &Location) -> String {
        open(l)
            .ok()
            .and_then(|k| k.path())
            .or_else(|| l.keychain.clone())
            .map_or_else(
                || "the login keychain".to_owned(),
                |p| p.display().to_string(),
            )
    }

    pub fn read(l: &Location, account: &str, interactive: bool) -> Result<Read> {
        let k = open(l)?;
        keychain::allow_interaction(interactive);
        let out = k.read(&l.service, account);
        keychain::allow_interaction(false);
        match out.map_err(|e| Error::Failed(e.to_string()))? {
            Lookup::Found(b) => Ok(Read::Found(b)),
            Lookup::Missing => Ok(Read::Missing),
            Lookup::Denied(why) => Ok(Read::Denied(why)),
        }
    }

    pub fn create(l: &Location, account: &str, data: &[u8]) -> Result<()> {
        open(l)?
            .create(
                &l.service,
                account,
                &format!("cylinder root ({})", l.account),
                data,
            )
            .map_err(|e| Error::Failed(e.to_string()))
    }

    pub fn delete(l: &Location, account: &str) -> Result<()> {
        open(l)?
            .delete(&l.service, account)
            .map(drop)
            .map_err(|e| Error::Failed(e.to_string()))
    }

    pub fn self_signature() -> std::result::Result<(String, bool), String> {
        let sig = cylinder_sys::codesign::of_self().map_err(|e| e.to_string())?;
        let hardened = sig.hardened();
        sig.cdhash
            .map(|c| (c, hardened))
            .ok_or_else(|| "this cy is not signed".to_owned())
    }

    pub fn self_cdhash() -> std::result::Result<String, String> {
        self_signature().map(|(c, _)| c)
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::{Error, Location, Read, Result};

    fn unsupported() -> Error {
        Error::Failed("the Keychain root needs macOS".to_owned())
    }

    pub fn allow_interaction(_: bool) {}

    pub fn keychain_path(_: &Location) -> String {
        "unsupported".to_owned()
    }

    pub fn read(_: &Location, _: &str, _: bool) -> Result<Read> {
        Err(unsupported())
    }

    pub fn create(_: &Location, _: &str, _: &[u8]) -> Result<()> {
        Err(unsupported())
    }

    pub fn delete(_: &Location, _: &str) -> Result<()> {
        Err(unsupported())
    }

    pub fn self_signature() -> std::result::Result<(String, bool), String> {
        Err("code signatures are read on macOS only".to_owned())
    }

    pub fn self_cdhash() -> std::result::Result<String, String> {
        self_signature().map(|(c, _)| c)
    }
}
