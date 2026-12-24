//! The Keychain root: this box's age identity, the owner's public key, the bindings this box
//! approved and the highest secrets-manifest serial it has seen per project, held in one
//! generic-password item of a macOS keychain whose ACL trusts only the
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
//!
//! The item may also hold the owner signing key (the `keychain-default` change): `cy keychain
//! init` creates it there on a fresh Mac, `cy keychain migrate --owner-key` moves a
//! passphrase-sealed one in. The marker then says so (version 2), and the box confirms owner-only
//! actions with the owner's presence ([`crate::presence`]) instead of a passphrase. The key never
//! leaves the item, so it has no backup: losing the item means a new owner key.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::identity::{self, Identity, read_private, write_private};
use super::{Error, Result, hex, unhex};
use crate::presence::{Presence, PresenceError};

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
    /// Marker format version: 1, or 2 when the item holds the owner signing key.
    pub version: u32,
    /// The keychain file; `None` is the user's default (login) keychain.
    pub keychain: Option<PathBuf>,
    /// The item's service.
    pub service: String,
    /// The item's account.
    pub account: String,
    /// Whether the item holds the owner signing key: the box then confirms owner-only actions
    /// with the owner's presence.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owner_signing: bool,
}

impl Location {
    fn new(state_dir: &Path, keychain: Option<PathBuf>, owner_signing: bool) -> Self {
        let account = std::path::absolute(state_dir)
            .unwrap_or_else(|_| state_dir.to_path_buf())
            .display()
            .to_string();
        Self {
            version: if owner_signing { 2 } else { 1 },
            keychain,
            service: SERVICE.to_owned(),
            account,
            owner_signing,
        }
    }

    /// Whether `other` names the same item (ignoring what it holds).
    fn same_item(&self, other: &Self) -> bool {
        self.keychain == other.keychain
            && self.service == other.service
            && self.account == other.account
    }

    fn holding_owner(mut self, owner_signing: bool) -> Self {
        self.owner_signing = owner_signing;
        self.version = if owner_signing { 2 } else { 1 };
        self
    }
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
    /// The owner signing key's seed in hex (payload version 2, or 3 with serials).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner_signing: Option<String>,
    #[serde(default)]
    bound: BTreeMap<String, BTreeMap<String, Pin>>,
    /// Version 3: project → highest manifest serial seen.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    serials: BTreeMap<String, u64>,
}

const KIND: &str = "cylinder-root";

/// The root, read from the Keychain.
pub struct Root {
    /// This box's age identity.
    pub identity: Identity,
    /// The owner's ed25519 public key (hex) that signs manifests.
    pub owner_key: String,
    /// The owner signing key itself, when this box holds it in the Keychain.
    pub owner_signing: Option<Box<SigningKey>>,
    /// Project → binding name → pin.
    pub bound: BTreeMap<String, BTreeMap<String, Pin>>,
    /// Project → the highest secrets-manifest serial this box has accepted.
    pub serials: BTreeMap<String, u64>,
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
        // Version 1 for a plain root, 2 with the owner signing key, 3 once a serial is recorded:
        // a root without serials reads as before, and an older `cy` refuses one with serials.
        let payload = Payload {
            version: if !self.serials.is_empty() {
                3
            } else if self.owner_signing.is_some() {
                2
            } else {
                1
            },
            kind: KIND.to_owned(),
            identity: self.identity.expose().to_owned(),
            owner_key: self.owner_key.clone(),
            owner_signing: self.owner_signing.as_ref().map(|k| hex(k.as_bytes())),
            bound: self.bound.clone(),
            serials: self.serials.clone(),
        };
        let out = serde_json::to_vec(&payload)
            .map(Zeroizing::new)
            .map_err(failed);
        drop(Zeroizing::new(payload.identity));
        drop(payload.owner_signing.map(Zeroizing::new));
        out
    }

    fn decode(bytes: &[u8], location: Location) -> Result<Self> {
        let payload: Payload = serde_json::from_slice(bytes).map_err(|_| {
            Error::Failed(
                "the Keychain root item does not hold a cylinder root (was it overwritten?)"
                    .to_owned(),
            )
        })?;
        let id_text = Zeroizing::new(payload.identity);
        let seed_text = payload.owner_signing.map(Zeroizing::new);
        let known = match payload.version {
            1 => seed_text.is_none() && payload.serials.is_empty(),
            2 => seed_text.is_some() && payload.serials.is_empty(),
            3 => !payload.serials.is_empty(),
            _ => false,
        };
        if !known || payload.kind != KIND {
            return Err(Error::Failed(
                "the Keychain root item has an unknown format".to_owned(),
            ));
        }
        let identity = Identity::parse(&id_text)
            .map_err(|e| Error::Failed(format!("the Keychain root item: {e}")))?;
        identity::parse_verifying_key(&payload.owner_key)?;
        let owner_signing = match seed_text {
            None => None,
            Some(text) => {
                let seed: Zeroizing<[u8; 32]> = Zeroizing::new(
                    unhex(&text)
                        .map(Zeroizing::new)
                        .and_then(|b| b.as_slice().try_into().ok())
                        .ok_or_else(|| {
                            Error::Failed(
                                "the Keychain root's owner signing key is malformed".to_owned(),
                            )
                        })?,
                );
                let key = SigningKey::from_bytes(&seed);
                if hex(key.verifying_key().as_bytes()) != payload.owner_key {
                    return Err(Error::Failed(
                        "the Keychain root's owner signing key does not match its owner key"
                            .to_owned(),
                    ));
                }
                Some(Box::new(key))
            }
        };
        Ok(Self {
            identity,
            owner_key: payload.owner_key,
            owner_signing,
            bound: payload.bound,
            serials: payload.serials,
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
        self.pins(project)
            .find(|(b, _)| *b == binding)
            .map(|(_, p)| p)
    }

    /// The pins of `project`, under whatever case its name was recorded.
    fn pins<'a, 'b>(
        &'a self,
        project: &'b str,
    ) -> impl Iterator<Item = (&'a String, &'a Pin)> + use<'a, 'b> {
        self.bound
            .iter()
            .filter(move |(name, _)| name.eq_ignore_ascii_case(project))
            .flat_map(|(_, pins)| pins)
    }

    /// Which pinned binding of `project` holds `<file>/<key>`.
    #[must_use]
    pub fn bound_by(&self, project: &str, name: &str) -> Option<&str> {
        self.pins(project)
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
    if location.version != if location.owner_signing { 2 } else { 1 } {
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
    /// Whether the item holds the owner signing key (owner actions use presence).
    pub owner_signing: bool,
    /// The cdhash the item trusts.
    pub trusted_cdhash: String,
    /// Whether the identity is new: there was neither a plain file nor an item that holds one.
    pub new_identity: bool,
    /// The plain identity file removed, if any.
    pub removed: Option<String>,
    /// The passphrase-sealed owner key file removed, if any.
    pub removed_owner_key: Option<String>,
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
/// then removes `root/age.key`. With `owner_signing` (`--owner-key`) the owner signing key moves
/// in too and `root/owner-signing.json` is removed after the read-back; without it an owner key
/// already in the item stays there.
///
/// # Errors
///
/// No valid owner key, a signing key that is not `owner_key`, an item already exists that this
/// `cy` cannot use, or a Keychain or file error. Nothing is removed on error.
pub fn migrate(
    state_dir: &Path,
    keychain: Option<PathBuf>,
    owner_key: &str,
    owner_signing: Option<SigningKey>,
) -> Result<Migrated> {
    identity::parse_verifying_key(owner_key)?;
    let owner_key = owner_key.trim().to_owned();
    if let Some(k) = &owner_signing
        && hex(k.verifying_key().as_bytes()) != owner_key
    {
        return Err(Error::Failed(
            "the owner signing key is not the configured `owner_key`; nothing was changed"
                .to_owned(),
        ));
    }
    let moving_owner = owner_signing.is_some();
    let place = Location::new(state_dir, keychain, false);
    let marked = self::location(state_dir)?;
    if let Some(existing) = &marked
        && !existing.same_item(&place)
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
    let identity = match &plain {
        Some(text) => {
            Identity::parse(text).map_err(|e| Error::Failed(format!("{}: {e}", file.display())))?
        }
        None => Identity::generate(),
    };
    let root = Root {
        identity,
        owner_key,
        owner_signing: owner_signing.map(Box::new),
        bound: BTreeMap::new(),
        serials: BTreeMap::new(),
        location: place.clone(),
    };
    let (written, kept) = match platform::read(&place, &place.account, interactive())? {
        Read::Missing => {
            platform::create(&place, &place.account, &root.encode()?)?;
            (root, false)
        }
        Read::Found(bytes) => (
            keep_existing(&bytes, &place, root, plain.is_some(), marked.is_some())?,
            true,
        ),
        Read::Denied(why) => return Err(untrusted(&why)),
    };
    let new_identity = plain.is_none() && !kept;
    let expected = written.identity.recipient().to_owned();
    let holds_owner = written.owner_signing.is_some();
    write_marker(state_dir, &place.holding_owner(holds_owner))?;
    // Verify through the normal path, without prompts, before removing anything.
    let check = match load(state_dir)? {
        State::Ready(r) => r,
        State::Untrusted(_, why) => return Err(untrusted(&why)),
        State::Missing(l) => return Err(missing(&l)),
        State::File => return Err(Error::Failed("the marker was not written".to_owned())),
    };
    let got_recipient = check.identity.recipient().to_owned();
    if expected != got_recipient
        || check.owner_key != written.owner_key
        || check.owner_signing.is_some() != holds_owner
    {
        return Err(Error::Failed(
            "the Keychain copy does not match; the plain files were kept".to_owned(),
        ));
    }
    let remove = |path: &Path| -> Result<Option<String>> {
        std::fs::remove_file(path)
            .map_err(|e| Error::Failed(format!("{}: {e}", path.display())))?;
        Ok(Some(path.display().to_string()))
    };
    let removed = if plain.is_some() {
        remove(&file)?
    } else {
        None
    };
    let owner_file = state_dir.join(identity::OWNER_KEY_FILE);
    let removed_owner_key = if moving_owner && owner_file.exists() {
        remove(&owner_file)?
    } else {
        None
    };
    Ok(Migrated {
        keychain: platform::keychain_path(&check.location),
        account: check.location.account.clone(),
        recipient: got_recipient,
        owner_key: check.owner_key,
        owner_signing: holds_owner,
        trusted_cdhash: self_cdhash().unwrap_or_default(),
        new_identity,
        removed,
        removed_owner_key,
    })
}

/// `migrate` found an item under the root's name: keep it only when this box can show it made
/// it (`root/age.key` holds the same identity, or the marker exists), and then rewrite it with
/// this `cy`'s ACL, adding the owner signing key being moved. Returns the root it wrote.
fn keep_existing(
    bytes: &[u8],
    location: &Location,
    root: Root,
    from_plain: bool,
    marked: bool,
) -> Result<Root> {
    // A re-run after an interrupted or finished migration. Without the plain file and
    // without the marker nothing shows this box ever made the item: any same-user
    // program can create one under this name, with its own identity and an ACL it
    // chose, so adopting it would make its recipient this box's.
    let existing = Root::decode(bytes, location.clone())?;
    if !from_plain && !marked {
        return Err(planted(location));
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
    let moving = root.owner_signing.clone();
    let mut keep = if from_plain { root } else { existing };
    keep.owner_signing = moving.or(keep.owner_signing);
    rewrite(location, &keep.encode()?)?;
    Ok(keep)
}

fn planted(location: &Location) -> Error {
    Error::Failed(format!(
        "{} already has a cylinder item for this state directory, but this box never \
         migrated to it, so cy cannot tell who created it; nothing was changed. If you did not \
         create it, treat the box as tampered with. To start over with a new identity, delete it \
         (`security delete-generic-password -s {} -a '{}'`) and run the command again",
        platform::keychain_path(location),
        location.service,
        location.account
    ))
}

/// What `cy keychain init` did.
#[derive(Debug, Clone, Serialize)]
pub struct Initialized {
    /// The keychain file.
    pub keychain: String,
    /// The item's account.
    pub account: String,
    /// The new box recipient.
    pub recipient: String,
    /// The new owner public key (hex), for `owner_key` in the owner config.
    pub owner_key: String,
    /// The cdhash the item trusts.
    pub trusted_cdhash: String,
}

/// `cy keychain init`: on a fresh box, creates a new age identity and a new owner signing key
/// directly in a Keychain item trusted only by this `cy`, reads it back and writes the marker
/// (version 2). No key is ever written to a file and no passphrase is asked.
///
/// # Errors
///
/// The box already has a marker, `root/age.key` or `root/owner-signing.json`; an item for this
/// state directory already exists; or a Keychain or file error.
pub fn init(state_dir: &Path, keychain: Option<PathBuf>) -> Result<Initialized> {
    if let Some(l) = self::location(state_dir)? {
        return Err(Error::Failed(format!(
            "this box already uses the Keychain root in {}; run `cy keychain status`",
            platform::keychain_path(&l)
        )));
    }
    if state_dir.join(identity::IDENTITY_FILE).exists() {
        return Err(Error::Failed(format!(
            "this box already has an age identity in {}; move it with `cy keychain migrate` \
             (add --owner-key to move a passphrase-sealed owner key too)",
            identity::IDENTITY_FILE
        )));
    }
    if state_dir.join(identity::OWNER_KEY_FILE).exists() {
        return Err(Error::Failed(format!(
            "this box already has a passphrase-sealed owner key in {}; move it with \
             `cy keychain migrate --owner-key`",
            identity::OWNER_KEY_FILE
        )));
    }
    let location = Location::new(state_dir, keychain, true);
    let staging = format!("{}{STAGING}", location.account);
    for account in [location.account.as_str(), staging.as_str()] {
        if !matches!(platform::read(&location, account, false)?, Read::Missing) {
            return Err(planted(&location));
        }
    }
    let mut seed = Zeroizing::new([0u8; 32]);
    getrandom::fill(seed.as_mut()).map_err(|e| Error::Failed(format!("no randomness: {e}")))?;
    let signing = SigningKey::from_bytes(&seed);
    let root = Root {
        identity: Identity::generate(),
        owner_key: hex(signing.verifying_key().as_bytes()),
        owner_signing: Some(Box::new(signing)),
        bound: BTreeMap::new(),
        serials: BTreeMap::new(),
        location: location.clone(),
    };
    let bytes = root.encode()?;
    platform::create(&location, &location.account, &bytes)?;
    // Read back before the marker exists, so a failure leaves the box as it was.
    match platform::read(&location, &location.account, false)? {
        Read::Found(b) if b.as_slice() == bytes.as_slice() => {}
        _ => {
            return Err(Error::Failed(
                "the new Keychain item does not read back; nothing was set up".to_owned(),
            ));
        }
    }
    write_marker(state_dir, &location)?;
    Ok(Initialized {
        keychain: platform::keychain_path(&location),
        account: location.account,
        recipient: root.identity.recipient().to_owned(),
        owner_key: root.owner_key.clone(),
        trusted_cdhash: self_cdhash().unwrap_or_default(),
    })
}

/// Whether this box keeps the owner signing key in the Keychain root (the marker says so), and
/// so confirms owner-only actions with the owner's presence instead of a passphrase.
///
/// # Errors
///
/// A malformed marker.
pub fn owner_in_keychain(state_dir: &Path) -> Result<bool> {
    Ok(self::location(state_dir)?.is_some_and(|l| l.owner_signing))
}

/// The owner signing key from the Keychain root.
///
/// # Errors
///
/// The root cannot be read (no marker, untrusted, missing), or it does not hold the key.
pub fn owner_signing_key(state_dir: &Path) -> Result<SigningKey> {
    require(state_dir)?
        .owner_signing
        .map(|k| *k)
        .ok_or_else(|| {
            Error::Failed(
            "the Keychain root does not hold the owner signing key although the marker says it \
             does; run `cy keychain status`"
                .to_owned(),
        )
        })
}

/// Asks the owner to confirm `reason` in person, as a secrets error: a declined prompt fails
/// (exit 1), no prompt at all waits for the owner (exit 3).
///
/// # Errors
///
/// The owner did not confirm, or no prompt could be shown.
pub fn confirm(presence: &dyn Presence, reason: &str) -> Result<()> {
    presence.confirm(reason).map_err(|e| match e {
        PresenceError::Declined(why) => Error::Failed(format!(
            "the owner did not confirm ({why}); nothing was signed"
        )),
        PresenceError::Unavailable(why) => Error::Pending(format!(
            "this needs the owner at this Mac to confirm with Touch ID or the account password \
             ({why})"
        )),
    })
}

/// The owner signing key from the Keychain root, after the owner confirmed `reason` in person.
///
/// # Errors
///
/// As [`owner_signing_key`] and [`confirm`].
pub fn owner_signing_confirmed(
    state_dir: &Path,
    presence: &dyn Presence,
    reason: &str,
) -> Result<SigningKey> {
    let key = owner_signing_key(state_dir)?;
    confirm(presence, reason)?;
    Ok(key)
}

fn write_marker(state_dir: &Path, location: &Location) -> Result<()> {
    let path = state_dir.join(MARKER_FILE);
    let text = serde_json::to_string_pretty(location).map_err(failed)?;
    if path.exists() {
        // Rewritten in place (a second migrate): still 0600, or the next read refuses it.
        return crate::fsutil::write_atomic(&path, text.as_bytes(), 0o600)
            .map_err(|e| Error::Failed(format!("{}: {e}", path.display())));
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
    /// Where the owner signing key lives: `keychain`, `file` (`root/owner-signing.json`,
    /// sealed with a passphrase) or `none`.
    pub owner: String,
    /// How owner-only actions are confirmed: `presence` (Touch ID or the account password) or
    /// `passphrase`.
    pub owner_factor: String,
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
    let owner_file = state_dir.join(identity::OWNER_KEY_FILE).exists();
    let in_keychain = owner_in_keychain(state_dir).unwrap_or(false);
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
        owner: if in_keychain {
            "keychain"
        } else if owner_file {
            "file"
        } else {
            "none"
        }
        .to_owned(),
        owner_factor: if in_keychain {
            "presence"
        } else {
            "passphrase"
        }
        .to_owned(),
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
            } else if in_keychain && root.owner_signing.is_none() {
                out.problem = Some(
                    "the marker says the Keychain root holds the owner signing key, but it does \
                     not"
                    .to_owned(),
                );
            } else if in_keychain && owner_file {
                out.problem = Some(format!(
                    "{} still exists next to the Keychain owner key; finish with \
                     `cy keychain migrate --owner-key`",
                    identity::OWNER_KEY_FILE
                ));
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
#[cfg_attr(
    not(target_os = "macos"),
    expect(
        dead_code,
        reason = "only the macOS platform constructs a Keychain read"
    )
)]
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

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn root(owner_signing: Option<SigningKey>) -> Root {
        let key = owner_signing
            .as_ref()
            .map_or_else(|| SigningKey::from_bytes(&[7; 32]), Clone::clone);
        Root {
            identity: Identity::generate(),
            owner_key: hex(key.verifying_key().as_bytes()),
            owner_signing: owner_signing.map(Box::new),
            bound: BTreeMap::new(),
            serials: BTreeMap::new(),
            location: Location::new(Path::new("/state"), None, false),
        }
    }

    #[test]
    fn payload_with_serials_is_version_3_with_or_without_the_owner_key() {
        for key in [None, Some(SigningKey::from_bytes(&[9; 32]))] {
            let mut r = root(key.clone());
            r.serials.insert("acme/app".to_owned(), 6);
            let bytes = r.encode().unwrap();
            assert_eq!(json(&bytes)["version"], 3);
            let back = Root::decode(&bytes, r.location.clone()).unwrap();
            assert_eq!(back.serials.get("acme/app"), Some(&6));
            assert_eq!(
                back.owner_signing.map(|k| *k.as_bytes()),
                key.map(|k| *k.as_bytes())
            );
            // Serials under an older version are refused, as is version 3 without them.
            for version in [1, 2] {
                let mut v = json(&bytes);
                v["version"] = serde_json::json!(version);
                assert!(Root::decode(v.to_string().as_bytes(), r.location.clone()).is_err());
            }
            let mut v = json(&bytes);
            v.as_object_mut().unwrap().remove("serials");
            assert!(Root::decode(v.to_string().as_bytes(), r.location.clone()).is_err());
        }
    }

    fn json(bytes: &[u8]) -> serde_json::Value {
        serde_json::from_slice(bytes).unwrap()
    }

    #[test]
    fn payload_without_the_owner_key_stays_version_1() {
        let r = root(None);
        let bytes = r.encode().unwrap();
        let v = json(&bytes);
        assert_eq!(v["version"], 1);
        assert!(v.get("owner_signing").is_none(), "{v}");
        let back = Root::decode(&bytes, r.location.clone()).unwrap();
        assert!(back.owner_signing.is_none());
        assert_eq!(back.identity.recipient(), r.identity.recipient());
    }

    #[test]
    fn payload_with_the_owner_key_is_version_2_and_round_trips() {
        let key = SigningKey::from_bytes(&[9; 32]);
        let r = root(Some(key.clone()));
        let bytes = r.encode().unwrap();
        assert_eq!(json(&bytes)["version"], 2);
        let back = Root::decode(&bytes, r.location.clone()).unwrap();
        assert_eq!(back.owner_signing.unwrap().as_bytes(), key.as_bytes());
        assert_eq!(back.owner_key, r.owner_key);
    }

    #[test]
    fn mismatched_or_mislabelled_owner_keys_are_refused() {
        let r = root(Some(SigningKey::from_bytes(&[9; 32])));
        let mut v = json(&r.encode().unwrap());
        // Another key's seed under this public key.
        v["owner_signing"] = serde_json::json!(hex(&[3; 32]));
        let e = Root::decode(v.to_string().as_bytes(), r.location.clone())
            .err()
            .unwrap();
        assert!(e.to_string().contains("does not match"), "{e}");
        // Version 2 without a seed, version 1 with one.
        let mut v2 = json(&r.encode().unwrap());
        v2.as_object_mut().unwrap().remove("owner_signing");
        assert!(Root::decode(v2.to_string().as_bytes(), r.location.clone()).is_err());
        let mut v1 = json(&r.encode().unwrap());
        v1["version"] = serde_json::json!(1);
        assert!(Root::decode(v1.to_string().as_bytes(), r.location.clone()).is_err());
    }

    fn marker(dir: &Path, text: &str) {
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join(MARKER_FILE);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn the_marker_says_whether_the_owner_key_is_in_the_keychain() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!owner_in_keychain(dir.path()).unwrap());
        marker(
            dir.path(),
            r#"{"version":1,"keychain":null,"service":"cylinder","account":"/s"}"#,
        );
        assert!(!owner_in_keychain(dir.path()).unwrap());
        marker(
            dir.path(),
            r#"{"version":2,"keychain":null,"service":"cylinder","account":"/s","owner_signing":true}"#,
        );
        assert!(owner_in_keychain(dir.path()).unwrap());
        // A version that does not match what the marker claims is refused, not guessed.
        marker(
            dir.path(),
            r#"{"version":1,"keychain":null,"service":"cylinder","account":"/s","owner_signing":true}"#,
        );
        assert!(owner_in_keychain(dir.path()).is_err());
        marker(
            dir.path(),
            r#"{"version":2,"keychain":null,"service":"cylinder","account":"/s"}"#,
        );
        assert!(owner_in_keychain(dir.path()).is_err());
    }

    #[test]
    fn a_version_1_marker_is_written_as_before() {
        let l = Location::new(Path::new("/state"), None, false);
        assert_eq!(
            serde_json::to_value(&l).unwrap(),
            serde_json::json!({"version": 1, "keychain": null, "service": "cylinder", "account": "/state"})
        );
        let l2 = l.clone().holding_owner(true);
        assert_eq!(serde_json::to_value(&l2).unwrap()["version"], 2);
        assert!(l.same_item(&l2));
    }

    #[test]
    fn confirm_maps_presence_to_exit_codes() {
        use crate::presence::Fixed;
        assert!(confirm(&Fixed::confirm(), "x").is_ok());
        let declined = Fixed::new(Err(PresenceError::Declined("cancel".to_owned())));
        assert_eq!(confirm(&declined, "x").unwrap_err().exit_code(), 1);
        let none = Fixed::new(Err(PresenceError::Unavailable("no GUI".to_owned())));
        let e = confirm(&none, "x").unwrap_err();
        assert_eq!(e.exit_code(), 3);
        assert!(e.to_string().contains("Touch ID"), "{e}");
    }
}
