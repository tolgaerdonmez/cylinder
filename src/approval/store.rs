//! Where a box keeps its approval key, its roster and its approval records. Everything else in
//! this module's siblings goes through here, so the place can change.
//!
//! The key and the roster are files in the state directory. On a `cy-priv` box only the cylinder
//! user can read them; on a Mac the state directory is the user's own, so nothing there protects
//! them from the user's other programs (`enforced: false` in the roster says so).

use std::fs::File;
use std::path::PathBuf;

use cylinder_approval::sync::{
    DecidedBy, Held, RefusalReport, Resolution, ResolutionState, Undone,
};
use cylinder_approval::{
    AcceptedCommand, Body as _, Decision, PublicKey, Refusal, Request, Roster, Signed, Tier,
    Verified, accept_roster, b64_encode, digest,
};
use cylinder_core::{Cause, Tx};
use ed25519_dalek::SigningKey;
use rusqlite::{Connection, OptionalExtension as _, Row, params};
use serde_json::json;
use zeroize::Zeroizing;

use super::{PLUGIN, refusal_error};
use crate::app::App;
use crate::fsutil::{self, ProtectedError};
use crate::output::{CyError, CyResult};
use crate::secrets::SecretsConfig;

/// The box's approval key (hex seed, mode 0600), in the state directory.
pub const KEY_FILE: &str = "approval.key";
/// The signed roster, in the state directory.
pub const ROSTER_FILE: &str = "roster.json";
const LOCK_FILE: &str = "approval.lock";

/// `app_meta`: the last audit record the hub has.
pub(super) const AUDIT_ACKED: &str = "approval.audit_acked";
/// `app_meta`: hub calls that can wait are skipped until then.
pub(super) const HUB_DOWN_UNTIL: &str = "approval.hub_down_until";
/// `app_meta`: the owner key pinned by `cy approvals init`, on a box that is not separated.
pub(super) const OWNER_KEY: &str = "approval.owner_key";
/// `app_meta`: this box's own way to the hub, tried before the roster's addresses.
pub(super) const HUB_LOCAL: &str = "approval.hub_local";
/// `app_meta`: the version of a roster signed here that the hub does not have yet.
pub(super) const UNPUBLISHED: &str = "approval.roster_unpublished";
/// `app_meta`: the newest roster version this box held. It outlives the roster: the first roster
/// after `cy approvals off` goes on from it, because hubs, devices and boxes take only newer ones.
pub(super) const LAST_VERSION: &str = "approval.last_roster_version";

const TABLES: &str = r"
CREATE TABLE IF NOT EXISTS approval_requests (
    id TEXT PRIMARY KEY,
    grant_id TEXT NOT NULL UNIQUE,
    body BLOB NOT NULL,
    sig TEXT NOT NULL,
    digest TEXT NOT NULL,
    tier TEXT NOT NULL,
    state TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    decision_body BLOB,
    decision_sig TEXT,
    decision_key TEXT,
    decided_by TEXT,
    device TEXT,
    decided_at INTEGER,
    note TEXT,
    sent INTEGER NOT NULL DEFAULT 0,
    resolution_sent INTEGER NOT NULL DEFAULT 1,
    hub_refusal TEXT,
    retry_at INTEGER
);
CREATE TABLE IF NOT EXISTS approval_commands (
    id TEXT PRIMARY KEY,
    body BLOB NOT NULL,
    sig TEXT NOT NULL,
    key TEXT NOT NULL,
    state TEXT NOT NULL,
    at INTEGER NOT NULL,
    message TEXT,
    sent INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS approval_refusals (
    digest TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    subject TEXT,
    code TEXT NOT NULL,
    message TEXT NOT NULL,
    device TEXT,
    at INTEGER NOT NULL,
    sent INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS approval_refusals_subject ON approval_refusals (subject);
";

/// Columns added after the tables were first made, for the answers this box holds (contract 1.14).
/// They are nullable and added when missing. An older `cy` ignores them: for it a held request is
/// one that waits, which is true.
///
/// - `held_*`: a device's decision that does not count yet, when it was taken and when it counts.
///   They mean something only while the request is `pending`.
/// - `undone` of a request: the last answer that was taken back, for the hub. `replaced`: the
///   digests of held denials another one took the place of. They never count again either.
/// - `request` of a command: the request it is about. `undone`: the digest of the decision it took
///   back. That decision never counts again, so the row stays.
const COLUMNS_SINCE: [(&str, &str, &str); 9] = [
    ("approval_requests", "held_body", "BLOB"),
    ("approval_requests", "held_sig", "TEXT"),
    ("approval_requests", "held_key", "TEXT"),
    ("approval_requests", "held_at", "INTEGER"),
    ("approval_requests", "held_until", "INTEGER"),
    ("approval_requests", "undone", "TEXT"),
    ("approval_requests", "replaced", "TEXT"),
    ("approval_commands", "request", "TEXT"),
    ("approval_commands", "undone", "TEXT"),
];

/// Clears the held decision, in an `UPDATE` of `approval_requests`.
const DROP_HELD: &str = "held_body = NULL, held_sig = NULL, held_key = NULL, held_at = NULL, \
                         held_until = NULL";

/// Creates the approval tables. An older `cy` ignores them.
///
/// # Errors
///
/// A database error.
pub(super) fn create_tables(tx: &Tx<'_>) -> cylinder_core::Result<()> {
    tx.conn().execute_batch(TABLES)?;
    Ok(add_columns(tx.conn())?)
}

/// Adds the columns of [`COLUMNS_SINCE`] that the tables lack.
pub(crate) fn add_columns(conn: &Connection) -> rusqlite::Result<()> {
    for (table, name, kind) in COLUMNS_SINCE {
        let there: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
            [table, name],
            |r| r.get(0),
        )?;
        if !there {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {name} {kind}"))?;
        }
    }
    Ok(())
}

/// Whether the approval tables were made by an older `cy` and lack a column. Opening the database
/// adds them, see [`add_columns`].
pub(crate) fn is_older(conn: &Connection) -> rusqlite::Result<bool> {
    let made: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master
                        WHERE type = 'table' AND name = 'approval_refusals')",
        [],
        |r| r.get(0),
    )?;
    Ok(made && !is_current(conn)?)
}

/// Whether the last of [`COLUMNS_SINCE`] is there; they are added in one transaction.
fn is_current(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('approval_commands')
                        WHERE name = 'undone')",
        [],
        |r| r.get(0),
    )
}

/// Whether this database has approval tables; a box that never held a roster has none. Tables that
/// an older `cy` made since this process opened the database count as none.
///
/// # Errors
///
/// A database error.
pub fn has_tables(conn: &Connection) -> cylinder_core::Result<bool> {
    Ok(is_current(conn)?)
}

/// One process at a time checks and applies decisions or replaces the roster: what a decision was
/// checked against cannot change before it is applied.
///
/// # Errors
///
/// A filesystem error.
pub(super) fn lock(app: &App) -> CyResult<File> {
    fsutil::lock(&app.state_dir.join(LOCK_FILE)).map_err(CyError::internal)
}

/// [`lock`], if nobody holds it, this process included.
///
/// # Errors
///
/// A filesystem error.
pub(super) fn try_lock(app: &App) -> CyResult<Option<File>> {
    fsutil::try_lock(&app.state_dir.join(LOCK_FILE)).map_err(CyError::internal)
}

// Meta

pub(super) fn meta(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM app_meta WHERE key = ?1", [key], |r| {
        r.get(0)
    })
    .optional()
}

pub(super) fn set_meta(tx: &Tx<'_>, key: &str, value: Option<&str>) -> rusqlite::Result<()> {
    match value {
        Some(value) => tx.conn().execute(
            "INSERT INTO app_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = ?2",
            [key, value],
        ),
        None => tx
            .conn()
            .execute("DELETE FROM app_meta WHERE key = ?1", [key]),
    }
    .map(|_| ())
}

/// A number from `app_meta`; anything else counts as absent.
pub(super) fn meta_number(conn: &Connection, key: &str) -> rusqlite::Result<Option<i64>> {
    Ok(meta(conn, key)?.and_then(|v| v.parse().ok()))
}

pub(super) fn read_meta(app: &App, key: &str) -> CyResult<Option<String>> {
    let Some(journal) = app.existing_journal()? else {
        return Ok(None);
    };
    Ok(journal.store().read(|conn| Ok(meta(conn, key)?))?)
}

// Key

fn key_path(app: &App) -> PathBuf {
    app.state_dir.join(KEY_FILE)
}

/// This box's approval key.
///
/// # Errors
///
/// A file others can read, or one that is not a key.
pub fn key(app: &App) -> CyResult<Option<SigningKey>> {
    let path = key_path(app);
    let bytes = match fsutil::read_protected(&path) {
        Ok(bytes) => Zeroizing::new(bytes),
        Err(ProtectedError::Missing(_)) => return Ok(None),
        Err(e) => return Err(CyError::new("approval.key", e.to_string())),
    };
    let seed = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| fsutil::unhex(text.trim()))
        .map(Zeroizing::new)
        .and_then(|seed| <[u8; 32]>::try_from(seed.as_slice()).ok())
        .map(Zeroizing::new)
        .ok_or_else(|| {
            CyError::new(
                "approval.key",
                format!("{} is not an approval key", path.display()),
            )
        })?;
    Ok(Some(SigningKey::from_bytes(&seed)))
}

/// This box's approval key, created when there is none.
///
/// # Errors
///
/// As [`key`], or the file cannot be written.
pub fn ensure_key(app: &App) -> CyResult<SigningKey> {
    if let Some(key) = key(app)? {
        return Ok(key);
    }
    let mut seed = Zeroizing::new([0u8; 32]);
    getrandom::fill(seed.as_mut()).map_err(CyError::internal)?;
    let text = Zeroizing::new(format!("{}\n", fsutil::hex(seed.as_ref())));
    fsutil::private_dir(&app.state_dir)
        .and_then(|()| fsutil::write_atomic(&key_path(app), text.as_bytes(), 0o600))
        .map_err(CyError::internal)?;
    Ok(SigningKey::from_bytes(&seed))
}

// Roster

/// The owner key this box trusts to sign rosters: on a `cy-priv` box only the one in its
/// root-owned config; elsewhere the one `cy approvals init` pinned, else the configured one.
///
/// # Errors
///
/// No owner key is known, or a malformed one.
pub fn trusted_owner(app: &App) -> CyResult<PublicKey> {
    if !app.is_privileged()
        && let Some(pinned) = read_meta(app, OWNER_KEY)?
    {
        return PublicKey::parse(&pinned).map_err(refusal_error);
    }
    app.config
        .plugin_config::<SecretsConfig>(crate::secrets::PLUGIN)?
        .owner_verifying_key()
        .map(PublicKey::Ed25519)
        .map_err(|e| CyError::new("approval.no_owner_key", e.to_string()))
}

/// The roster this box holds, checked under the owner key it trusts.
///
/// # Errors
///
/// A roster file that cannot be read or was not signed by that key.
pub fn roster(app: &App) -> CyResult<Option<Verified<Roster>>> {
    let path = app.state_dir.join(ROSTER_FILE);
    let bad = |why: String| {
        CyError::new("approval.roster", format!("{}: {why}", path.display())).hint(
            "a roster counts only when the owner key this box trusts signed it; remove the file to \
             turn remote approvals off here",
        )
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(bad(e.to_string())),
    };
    let signed: Signed = serde_json::from_slice(&bytes).map_err(|e| bad(e.to_string()))?;
    accept_roster(&signed, &trusted_owner(app)?, None)
        .map(Some)
        .map_err(|r| bad(r.to_string()))
}

/// Writes a roster that was checked, inside the transaction that records it. The caller holds
/// [`lock`].
fn write_roster(tx: &Tx<'_>, app: &App, roster: &Verified<Roster>) -> cylinder_core::Result<()> {
    create_tables(tx)?;
    tx.audit(
        &Cause::new(PLUGIN),
        "approval.roster",
        &roster.version.to_string(),
        &json!({
            "version": roster.version,
            "digest": roster.digest(),
            "devices": roster.devices.iter().map(|d| json!({ "id": d.id, "name": d.name }))
                .collect::<Vec<_>>(),
            "boxes": roster.boxes.iter().map(|b| &b.name).collect::<Vec<_>>(),
            "hub": roster.hub.urls,
        }),
    )?;
    set_meta(tx, LAST_VERSION, Some(&roster.version.to_string()))?;
    let text = serde_json::to_vec(roster.signed()).map_err(super::failed)?;
    fsutil::write_atomic(&app.state_dir.join(ROSTER_FILE), &text, 0o600).map_err(super::failed)
}

/// Stores a roster someone handed in, when the trusted owner key signed it and it is newer than
/// the one held. The caller holds [`lock`].
///
/// # Errors
///
/// The refusal (inner), or a file or database error; the held roster stays.
pub(super) fn take_roster(
    app: &App,
    signed: &Signed,
) -> CyResult<Result<Verified<Roster>, Refusal>> {
    let owner = trusted_owner(app)?;
    let held = roster(app)?.map(|r| r.version);
    let new = match accept_roster(signed, &owner, held) {
        Ok(new) => new,
        Err(refusal) => return Ok(Err(refusal)),
    };
    app.journal()?
        .store()
        .write(|tx| write_roster(tx, app, &new))?;
    Ok(Ok(new))
}

/// Stores a roster handed to this box, for example with `cy approvals enable-box`.
///
/// # Errors
///
/// `approval.refused` when the trusted owner key did not sign it or it is not newer than the one
/// held, or a file or database error.
pub fn install_roster(app: &App, signed: &Signed) -> CyResult<Verified<Roster>> {
    let _lock = lock(app)?;
    take_roster(app, signed)?.map_err(refusal_error)
}

/// Stores a roster this machine just signed, and remembers that the hub has to get it.
/// `owner` pins the owner key (first roster) and `hub_local` this box's own way to the hub.
pub(super) fn store_own_roster(
    app: &App,
    roster: &Verified<Roster>,
    owner: Option<&PublicKey>,
    hub_local: Option<&str>,
) -> CyResult<()> {
    app.journal()?.store().write(|tx| {
        if let Some(owner) = owner {
            set_meta(tx, OWNER_KEY, Some(&owner.to_string()))?;
            // Left over from before, when the files were removed by hand.
            create_tables(tx)?;
            retire_requests(tx, app.clock.now_ms())?;
        }
        if let Some(url) = hub_local {
            set_meta(tx, HUB_LOCAL, Some(url))?;
        }
        set_meta(tx, UNPUBLISHED, Some(&roster.version.to_string()))?;
        write_roster(tx, app, roster)
    })?;
    Ok(())
}

/// The version the first roster of this box gets: 1, or one more than the last one it held.
pub(super) fn first_version(app: &App) -> CyResult<u64> {
    let last = read_meta(app, LAST_VERSION)?.and_then(|v| v.parse::<u64>().ok());
    last.unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| CyError::internal("the roster version is exhausted"))
}

/// Withdraws the open requests; their grants stay pending. An answer that was held goes with its
/// request. Returns how many there were.
pub(super) fn withdraw_requests(tx: &Tx<'_>, now: i64) -> cylinder_core::Result<usize> {
    Ok(tx.conn().execute(
        &format!(
            "UPDATE approval_requests SET state = 'withdrawn', decided_by = 'system',
                                          decided_at = ?1, resolution_sent = 0, {DROP_HELD}
             WHERE state = 'pending'"
        ),
        [now],
    )?)
}

/// Withdraws the open requests before the approval key goes: nobody can check them after that. The
/// ones the hub never got are not offered to it any more.
fn retire_requests(tx: &Tx<'_>, now: i64) -> cylinder_core::Result<()> {
    withdraw_requests(tx, now)?;
    tx.conn().execute(
        "UPDATE approval_requests SET hub_refusal = 'signed with an earlier approval key',
                                      retry_at = NULL, resolution_sent = 1
         WHERE sent = 0",
        [],
    )?;
    Ok(())
}

/// Turns approvals off on this box: removes the roster and the approval key and records `data`.
/// `false` when another roster than `version` is held now. The caller holds [`lock`].
pub(super) fn remove_roster(app: &App, version: u64, data: &serde_json::Value) -> CyResult<bool> {
    if roster(app)?.is_none_or(|held| held.version != version) {
        return Ok(false);
    }
    let now = app.clock.now_ms();
    app.journal()?.store().write(|tx| {
        create_tables(tx)?;
        retire_requests(tx, now)?;
        for key in [OWNER_KEY, HUB_LOCAL, UNPUBLISHED, HUB_DOWN_UNTIL] {
            set_meta(tx, key, None)?;
        }
        set_meta(tx, LAST_VERSION, Some(&version.to_string()))?;
        tx.audit(
            &Cause::new(PLUGIN),
            "approval.off",
            &version.to_string(),
            data,
        )?;
        // The roster first: without it approvals are off, whatever happens to the key.
        for path in [app.state_dir.join(ROSTER_FILE), key_path(app)] {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(super::failed(format!("{}: {e}", path.display())));
                }
                _ => {}
            }
        }
        Ok(())
    })?;
    Ok(true)
}

/// Marks the held roster for publishing, on the machine that signs rosters: a hub that knows none
/// of its boxes may have lost its folder.
pub(super) fn publish_again(app: &App) -> CyResult<()> {
    let Some(roster) = roster(app)? else {
        return Ok(());
    };
    app.journal()?.store().write(|tx| {
        if meta(tx.conn(), OWNER_KEY)?.is_some() {
            set_meta(tx, UNPUBLISHED, Some(&roster.version.to_string()))?;
        }
        Ok(())
    })?;
    Ok(())
}

/// What a box needs to speak for itself: its key, its roster and its name.
pub struct Me {
    /// The approval key.
    pub key: SigningKey,
    /// The roster it holds.
    pub roster: Verified<Roster>,
    /// The name the roster gives this box's key, else the configured one.
    pub name: String,
}

impl Me {
    /// Loads it; `None` on a box without a roster.
    ///
    /// # Errors
    ///
    /// A roster that does not count, no approval key next to a roster, or no box name.
    pub fn load(app: &App) -> CyResult<Option<Self>> {
        let Some(roster) = roster(app)? else {
            return Ok(None);
        };
        let key = key(app)?.ok_or_else(|| {
            CyError::new(
                "approval.key",
                format!("this box has a roster but no {KEY_FILE}"),
            )
            .hint("remove roster.json and set remote approvals up again")
        })?;
        let public = PublicKey::Ed25519(key.verifying_key()).to_string();
        let name = match roster.box_with_key(&public) {
            Some(me) => me.name.clone(),
            None => app.box_name()?,
        };
        Ok(Some(Self { key, roster, name }))
    }

    /// The public half of the key.
    #[must_use]
    pub fn public(&self) -> PublicKey {
        PublicKey::Ed25519(self.key.verifying_key())
    }
}

// Requests

/// A stored request.
#[derive(Debug, Clone)]
pub struct Stored {
    /// `ar_…`.
    pub id: String,
    /// Its grant.
    pub grant_id: String,
    /// The signed bytes.
    pub body: Vec<u8>,
    /// Their signature.
    pub sig: String,
    /// `pending`, `approved`, `denied`, `expired` or `withdrawn`.
    pub state: String,
    /// The signed decision that closed it, if one did.
    pub decision: Option<Signed>,
    /// Who closed it.
    pub decided_by: Option<String>,
    /// The device that decided it.
    pub device: Option<String>,
    /// When it was closed.
    pub decided_at: Option<i64>,
    /// The owner's note.
    pub note: Option<String>,
    /// When it was made.
    pub created_at: i64,
    /// Whether the hub has it.
    pub sent: bool,
    /// The decision this box holds for it.
    pub held: Option<Holding>,
    /// The last answer that was taken back.
    pub undone: Option<Undone>,
}

/// A device's decision that this box took and that does not count yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holding {
    /// The decision.
    pub signed: Signed,
    /// Its digest.
    pub digest: String,
    /// When it was taken.
    pub at: i64,
    /// When it counts.
    pub until: i64,
}

impl Holding {
    /// Whether it counts at `now`. A clock that was set back to before the decision was taken ends
    /// the hold too: it must not keep an answer waiting.
    #[must_use]
    pub fn is_over(&self, now: i64) -> bool {
        self.until <= now || now < self.at
    }

    /// What is left of the hold at `now`.
    #[must_use]
    pub fn left_ms(&self, now: i64) -> i64 {
        if self.is_over(now) {
            0
        } else {
            self.until - now
        }
    }

    /// The decision's body. It was checked when it was taken; whoever applies it checks it again.
    ///
    /// # Errors
    ///
    /// The stored bytes are no decision.
    pub fn decision(&self) -> Result<Decision, Refusal> {
        Decision::parse(&self.signed.body_bytes()?)
    }

    /// The decision under the key it is stored with.
    ///
    /// # Errors
    ///
    /// The signature does not verify, or the bytes are no decision.
    pub fn opened(&self) -> Result<Verified<Decision>, Refusal> {
        self.signed.open(&PublicKey::parse(&self.signed.key)?)
    }
}

const COLUMNS: &str = "r.id, r.grant_id, r.body, r.sig, r.state, r.decision_body, r.decision_sig, \
                       r.decision_key, r.decided_by, r.device, r.decided_at, r.note, r.created_at, \
                       r.sent, r.held_body, r.held_sig, r.held_key, r.held_at, r.held_until, \
                       r.undone";

fn row(r: &Row<'_>) -> rusqlite::Result<Stored> {
    let body: Option<Vec<u8>> = r.get(5)?;
    let sig: Option<String> = r.get(6)?;
    let key: Option<String> = r.get(7)?;
    let state: String = r.get(4)?;
    let held = match (
        r.get::<_, Option<Vec<u8>>>(14)?,
        r.get::<_, Option<String>>(15)?,
        r.get::<_, Option<String>>(16)?,
        r.get::<_, Option<i64>>(17)?,
        r.get::<_, Option<i64>>(18)?,
    ) {
        // An older `cy` may have closed the request and left these.
        (Some(body), Some(sig), Some(key), Some(at), Some(until)) if state == "pending" => {
            Some(Holding {
                digest: digest(&body),
                signed: Signed {
                    body_b64: b64_encode(&body),
                    sig,
                    key,
                },
                at,
                until,
            })
        }
        _ => None,
    };
    Ok(Stored {
        id: r.get(0)?,
        grant_id: r.get(1)?,
        body: r.get(2)?,
        sig: r.get(3)?,
        state,
        decision: body.zip(sig).zip(key).map(|((body, sig), key)| Signed {
            body_b64: b64_encode(&body),
            sig,
            key,
        }),
        decided_by: r.get(8)?,
        device: r.get(9)?,
        decided_at: r.get(10)?,
        note: r.get(11)?,
        created_at: r.get(12)?,
        sent: r.get(13)?,
        held,
        undone: r
            .get::<_, Option<String>>(19)?
            .and_then(|text| serde_json::from_str(&text).ok()),
    })
}

impl Stored {
    /// The request as it travels.
    #[must_use]
    pub fn signed(&self, key: &PublicKey) -> Signed {
        Signed {
            body_b64: b64_encode(&self.body),
            sig: self.sig.clone(),
            key: key.to_string(),
        }
    }

    /// The request, checked under this box's own key.
    ///
    /// # Errors
    ///
    /// The stored bytes are not what this box signed.
    pub fn open(&self, key: &PublicKey) -> Result<Verified<Request>, Refusal> {
        self.signed(key).open(key)
    }
}

/// Stored requests that match `filter` (SQL over the table `r`), newest first.
pub(super) fn requests(
    conn: &Connection,
    filter: &str,
    args: &[&dyn rusqlite::ToSql],
) -> rusqlite::Result<Vec<Stored>> {
    conn.prepare(&format!(
        "SELECT {COLUMNS} FROM approval_requests r {filter}"
    ))?
    .query_map(args, row)?
    .collect()
}

/// The stored request `id`.
pub(super) fn request(conn: &Connection, id: &str) -> rusqlite::Result<Option<Stored>> {
    Ok(requests(conn, "WHERE r.id = ?1", &[&id])?.pop())
}

pub(super) fn insert_request(
    tx: &Tx<'_>,
    grant_id: &str,
    request: &Verified<Request>,
) -> cylinder_core::Result<()> {
    create_tables(tx)?;
    let tier = match request.tier {
        Tier::Word => "word",
        Tier::Strong => "strong",
    };
    tx.conn().execute(
        "INSERT INTO approval_requests (id, grant_id, body, sig, digest, tier, state, created_at,
                                        expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8)",
        params![
            request.id,
            grant_id,
            request.bytes(),
            request.signed().sig,
            request.digest(),
            tier,
            request.created_at,
            request.expires_at,
        ],
    )?;
    Ok(())
}

/// Closes the open request of a grant; `false` when it has none. The grant's row was updated
/// before in the same transaction and says when, by which device and with which note.
pub(super) fn close_request(
    tx: &Tx<'_>,
    grant_id: &str,
    state: &str,
    decided_by: &str,
    decision: Option<&Signed>,
) -> cylinder_core::Result<bool> {
    let body = decision
        .map(Signed::body_bytes)
        .transpose()
        .map_err(super::failed)?;
    let n = tx.conn().execute(
        &format!(
            "UPDATE approval_requests SET
                 state = ?2, decided_by = ?3, decision_body = ?4, decision_sig = ?5,
                 decision_key = ?6,
                 device = (SELECT device FROM grants WHERE id = ?1),
                 note = (SELECT note FROM grants WHERE id = ?1),
                 decided_at = (SELECT COALESCE(decided_at, ended_at) FROM grants WHERE id = ?1),
                 resolution_sent = 0, {DROP_HELD}
             WHERE grant_id = ?1 AND state = 'pending'"
        ),
        params![
            grant_id,
            state,
            decided_by,
            body,
            decision.map(|d| &d.sig),
            decision.map(|d| &d.key),
        ],
    )?;
    Ok(n > 0)
}

// Held decisions

/// The open request of a grant whose answer this box holds.
///
/// # Errors
///
/// A database error.
pub(super) fn held_for(conn: &Connection, grant_id: &str) -> cylinder_core::Result<Option<Stored>> {
    if !has_tables(conn)? {
        return Ok(None);
    }
    let found = requests(
        conn,
        "WHERE r.grant_id = ?1 AND r.state = 'pending' AND r.held_until IS NOT NULL",
        &[&grant_id],
    )?;
    Ok(found.into_iter().find(|r| r.held.is_some()))
}

/// The requests whose held decision counts at `now`, the oldest answer first.
///
/// # Errors
///
/// A database error.
pub(super) fn over(conn: &Connection, now: i64) -> cylinder_core::Result<Vec<Stored>> {
    if !has_tables(conn)? {
        return Ok(Vec::new());
    }
    Ok(requests(
        conn,
        "WHERE r.state = 'pending' AND r.held_until IS NOT NULL
           AND (r.held_until <= ?1 OR ?1 < r.held_at)
         ORDER BY r.held_at, r.created_at",
        &[&now],
    )?)
}

/// Holds `signed` for the open request `id`, in the place of the held decision with the digest
/// `replaces`. `false` when the request was closed meanwhile.
pub(super) fn hold(
    tx: &Tx<'_>,
    id: &str,
    signed: &Signed,
    (at, until): (i64, i64),
    replaces: Option<&str>,
) -> cylinder_core::Result<bool> {
    let body = signed.body_bytes().map_err(super::failed)?;
    let n = tx.conn().execute(
        "UPDATE approval_requests SET held_body = ?2, held_sig = ?3, held_key = ?4, held_at = ?5,
                                      held_until = ?6, undone = NULL, resolution_sent = 0,
                                      replaced = NULLIF(CONCAT_WS(' ', replaced, ?7), '')
         WHERE id = ?1 AND state = 'pending'",
        params![id, body, signed.sig, signed.key, at, until, replaces],
    )?;
    Ok(n == 1)
}

/// Moves the end of a hold.
pub(super) fn hold_until(tx: &Tx<'_>, id: &str, until: i64) -> cylinder_core::Result<()> {
    tx.conn().execute(
        "UPDATE approval_requests SET held_until = ?2, resolution_sent = 0
         WHERE id = ?1 AND held_until IS NOT NULL",
        params![id, until],
    )?;
    Ok(())
}

/// Drops what is held for a request, which then waits as before. `undone` says who took it back.
pub(super) fn drop_held(
    tx: &Tx<'_>,
    id: &str,
    undone: Option<&Undone>,
) -> cylinder_core::Result<()> {
    let undone = undone
        .map(serde_json::to_string)
        .transpose()
        .map_err(super::failed)?;
    tx.conn().execute(
        &format!(
            "UPDATE approval_requests SET {DROP_HELD}, undone = COALESCE(?2, undone),
                                          resolution_sent = 0
             WHERE id = ?1"
        ),
        params![id, undone],
    )?;
    Ok(())
}

/// Whether the decision with this digest was taken back: then it never counts again, however often
/// somebody hands it over.
pub(super) fn was_undone(conn: &Connection, request: &str, digest: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM approval_commands WHERE request = ?1 AND undone = ?2)",
        [request, digest],
        |r| r.get(0),
    )
}

/// Whether the decision with this digest was held and another one took its place.
pub(super) fn was_replaced(
    conn: &Connection,
    request: &str,
    digest: &str,
) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM approval_requests
                        WHERE id = ?1 AND INSTR(replaced, ?2) > 0)",
        [request, digest],
        |r| r.get(0),
    )
}

/// Remembers what became of a command about a decision, so that it is applied once and the hub
/// hears of it. `undone` is the digest it took back.
pub(super) fn conclude(
    tx: &Tx<'_>,
    accepted: &AcceptedCommand,
    (state, message): (&str, Option<&str>),
    undone: Option<&str>,
    now: i64,
) -> cylinder_core::Result<()> {
    create_tables(tx)?;
    let command = &accepted.command;
    tx.conn().execute(
        "INSERT INTO approval_commands (id, body, sig, key, state, at, message, request, undone)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            command.id,
            command.bytes(),
            command.signed().sig,
            command.signed().key,
            state,
            now,
            message,
            command.request,
            undone,
        ],
    )?;
    Ok(())
}

/// What the hub should hear about a stored request: how it ended, that this box holds an answer or
/// that one was taken back, and the last decision this box refused. `None` while there is nothing
/// to say.
pub(super) fn resolution(conn: &Connection, row: &Stored) -> rusqlite::Result<Option<Resolution>> {
    let refusal = conn
        .query_row(
            "SELECT code, message, at, device FROM approval_refusals
             WHERE kind = 'decision' AND subject = ?1 ORDER BY at DESC, rowid DESC LIMIT 1",
            [&row.id],
            |r| {
                Ok(RefusalReport {
                    code: r.get(0)?,
                    message: r.get(1)?,
                    at: r.get(2)?,
                    device: r.get(3)?,
                })
            },
        )
        .optional()?;
    let state: ResolutionState =
        serde_json::from_value(json!(row.state)).unwrap_or(ResolutionState::Expired);
    let held = row.held.as_ref().and_then(|held| {
        let decision = held.decision().ok()?;
        Some(Held {
            decision: held.digest.clone(),
            verb: decision.decision,
            device: decision.device,
            at: held.at,
            until: held.until,
            note: decision.note,
        })
    });
    // A refusal from before the answer was told already. Said again beside it, a hub from before
    // 1.14 would take it for the refusal of this answer.
    let refusal = refusal.filter(|r| held.as_ref().is_none_or(|held| r.at >= held.at));
    let undone = row
        .undone
        .clone()
        .filter(|_| state == ResolutionState::Pending && held.is_none());
    if state == ResolutionState::Pending && refusal.is_none() && held.is_none() && undone.is_none()
    {
        return Ok(None);
    }
    let at = row
        .decided_at
        .or_else(|| held.as_ref().map(|h| h.at))
        .or_else(|| undone.as_ref().map(|u| u.at))
        .or_else(|| refusal.as_ref().map(|r| r.at))
        .unwrap_or(row.created_at);
    Ok(Some(Resolution {
        request: row.id.clone(),
        state,
        decided_by: row
            .decided_by
            .as_ref()
            .and_then(|by| serde_json::from_value::<DecidedBy>(json!(by)).ok()),
        device: row.device.clone(),
        at,
        note: row.note.clone(),
        refusal,
        // A device's decision came from the hub; one the owner key signed here did not.
        signed: row
            .decision
            .clone()
            .filter(|_| row.decided_by.as_deref() == Some("owner-key")),
        held,
        undone,
    }))
}

/// The name under which a refused object is remembered, so that the same one is audited once.
pub(super) fn object_digest(signed: &Signed) -> String {
    digest(format!("{}\n{}\n{}", signed.body_b64, signed.sig, signed.key).as_bytes())
}
