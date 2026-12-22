//! What the owner does with the owner key: sign rosters (setup, pairing and removing devices) and
//! decide requests at this machine.
//!
//! Every signature needs the owner in person, with a reason that says what is signed. Pairing is
//! the most dangerous of them: a device that is added can approve everything, so its prompt says
//! that an approver device is added, its name and six words that only the right device shows too.

use std::fmt::Write as _;
use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

use cylinder_approval::pairing::{
    BoxPairing, BoxPairingAnswer, Claim, ClaimRefusal, MAX_NAME_CHARS, MAX_OFFER_MS, Offer,
    PairingAction, PairingState, RejectReason, Secret as PairingSecret,
};
use cylinder_approval::sync::MAX_WAIT_SECONDS;
use cylinder_approval::{
    Body as _, BoxKind, Constraints, Decision, Device, Hub, OWNER_DEVICE, Platform, Presence,
    PublicKey, Roster, RosterBox, Scope, Signed, Tier, Verb, Verified, b64_encode,
};
use cylinder_core::Cause;
use ed25519_dalek::SigningKey;
use serde::Serialize;
use serde_json::json;

use super::carrier::{Call, Carrier, HubError, Method, TOTAL, WAIT_EXTRA, check_url};
use super::compare::{Answer, Question};
use super::request::clean;
use super::store::{self, Me};
use super::{PLUGIN, apply, refusal_error, sync};
use crate::app::App;
use crate::fsutil;
use crate::grant::Choice;
use crate::kernel::prompt::quoted;
use crate::output::{CyError, CyResult, EXIT_USAGE};
use crate::presence::{self, PresenceError};
use crate::redact::{self, Secret};
use crate::secrets::{identity, root};

/// The owner key on this machine.
pub trait OwnerKey {
    /// Its public half, without asking anyone.
    ///
    /// # Errors
    ///
    /// This machine does not hold the owner key.
    fn public(&self) -> CyResult<PublicKey>;

    /// The key, after the owner confirmed `reason` in person.
    ///
    /// # Errors
    ///
    /// `approval.not_confirmed` when the owner said no, or the key cannot be read.
    fn confirm(&self, reason: &str) -> CyResult<SigningKey>;

    /// The key, after the owner found the words of a new device among wrong ones.
    ///
    /// # Errors
    ///
    /// The owner cannot be asked, or the key cannot be read.
    fn compare(&self, question: &Question) -> CyResult<Answer<SigningKey>> {
        question.in_turn(|text| unless_declined(self.confirm(text)))
    }
}

/// A no as `None`; every other error stays one.
fn unless_declined<T>(answer: CyResult<T>) -> CyResult<Option<T>> {
    match answer {
        Ok(yes) => Ok(Some(yes)),
        Err(e) if e.code == "approval.not_confirmed" => Ok(None),
        Err(e) => Err(e),
    }
}

/// The owner key where cylinder keeps it: in the Keychain root behind Touch ID or the account
/// password, else in a file sealed with the owner's passphrase.
pub struct LocalOwner<'a> {
    app: &'a App,
    passphrase_file: Option<PathBuf>,
}

impl<'a> LocalOwner<'a> {
    /// The owner key of `app`'s machine; `passphrase_file` is for a sealed key only.
    #[must_use]
    pub fn new(app: &'a App, passphrase_file: Option<PathBuf>) -> Self {
        Self {
            app,
            passphrase_file,
        }
    }

    fn in_keychain(&self) -> CyResult<bool> {
        root::owner_in_keychain(&self.app.state_dir).map_err(crate::boxes::secret_error)
    }
}

impl OwnerKey for LocalOwner<'_> {
    fn public(&self) -> CyResult<PublicKey> {
        if self.in_keychain()? {
            let key =
                root::owner_signing_key(&self.app.state_dir).map_err(crate::boxes::secret_error)?;
            return Ok(PublicKey::Ed25519(key.verifying_key()));
        }
        identity::owner_public_key(&self.app.state_dir)
            .and_then(|hex| identity::parse_verifying_key(&hex))
            .map(PublicKey::Ed25519)
            .map_err(|e| {
                CyError::new(
                    "approval.no_owner_key",
                    format!("this machine does not hold the owner key: {e}"),
                )
                .hint("run this on the owner's machine")
            })
    }

    fn confirm(&self, reason: &str) -> CyResult<SigningKey> {
        if self.in_keychain()? {
            if self.passphrase_file.is_some() {
                return Err(CyError::new(
                    "approval.usage",
                    "this machine confirms with Touch ID or the account password; drop \
                     --passphrase-file",
                )
                .exit(EXIT_USAGE));
            }
            let key =
                root::owner_signing_key(&self.app.state_dir).map_err(crate::boxes::secret_error)?;
            confirm_presence(self.app, reason, presence::TIMEOUT)?;
            return Ok(key);
        }
        crate::output::errln(&format!("cy: your passphrase will {reason}"));
        crate::boxes::owner_key(self.app, self.passphrase_file.clone(), reason)
    }

    fn compare(&self, question: &Question) -> CyResult<Answer<SigningKey>> {
        let left = || question.time_left(self.app.clock.now_ms());
        if self.in_keychain()? && self.passphrase_file.is_none() {
            let key =
                root::owner_signing_key(&self.app.state_dir).map_err(crate::boxes::secret_error)?;
            return question.in_turn(|text| {
                // Out of time is a no.
                let Some(left) = left() else {
                    return Ok(None);
                };
                Ok(unless_declined(confirm_presence(self.app, text, left))?.map(|()| key.clone()))
            });
        }
        let Some(mut tty) = crate::grant::approve::terminal() else {
            if self.passphrase_file.is_some() {
                // The owner gave the passphrase away, and there is nobody to ask.
                return self.confirm(&question.without_words()).map(Answer::Right);
            }
            return Err(CyError::new(
                "approval.no_tty",
                "the owner has to compare the device's words at a terminal",
            )
            .exit(crate::output::EXIT_PENDING));
        };
        let mut input = std::io::BufReader::new(tty.try_clone().map_err(CyError::internal)?);
        Ok(match question.in_list(&mut input, &mut tty)? {
            Answer::Right(()) => Answer::Right(crate::boxes::owner_key(
                self.app,
                self.passphrase_file.clone(),
                "add an approver device",
            )?),
            Answer::Wrong => Answer::Wrong,
            Answer::None => Answer::None,
        })
    }
}

fn confirm_presence(app: &App, reason: &str, within: Duration) -> CyResult<()> {
    app.presence
        .confirm_within(reason, within)
        .map_err(|e| match e {
            PresenceError::Declined(why) => CyError::new(
                "approval.not_confirmed",
                format!("the owner did not confirm ({why})"),
            ),
            PresenceError::Unavailable(why) => CyError::new(
                "approval.no_presence",
                format!(
                    "this needs the owner at this Mac to confirm with Touch ID or the account \
                 password ({why})"
                ),
            )
            .exit(crate::output::EXIT_PENDING),
        })
}

fn audit(app: &App, action: &str, subject: &str, data: &serde_json::Value) -> CyResult<()> {
    app.journal()?
        .store()
        .write(|tx| tx.audit(&Cause::new(PLUGIN), action, subject, data))?;
    Ok(())
}

// Roster

pub(super) fn off() -> CyError {
    CyError::new("approval.off", "this box has no roster")
        .hint("turn remote approvals on with `cy approvals init --hub-url <url>`")
}

/// The roster of the machine that signs rosters.
pub(super) fn own_roster(app: &App, owner: &PublicKey) -> CyResult<Verified<Roster>> {
    let roster = store::roster(app)?.ok_or_else(off)?;
    if roster.owner_key == *owner {
        Ok(roster)
    } else {
        Err(CyError::new(
            "approval.owner",
            "this box's roster was signed by another owner key than the one on this machine",
        ))
    }
}

/// `change` applied to `roster`, one version up, checked like a reader would.
fn next(app: &App, roster: &Roster, change: impl FnOnce(&mut Roster)) -> CyResult<Roster> {
    let mut new = roster.clone();
    change(&mut new);
    new.version = roster
        .version
        .checked_add(1)
        .ok_or_else(|| CyError::internal("the roster version is exhausted"))?;
    new.issued_at = app.clock.now_ms();
    let bytes = serde_json::to_vec(&new).map_err(CyError::internal)?;
    Roster::parse(&bytes).map_err(refusal_error)?;
    Ok(new)
}

/// Signs `change` to the roster this box holds now and stores it. `key` is what the owner just
/// confirmed. The hub gets it with [`sync::publish`] or the next sync.
fn sign_next(
    app: &App,
    key: &SigningKey,
    change: impl FnOnce(&Roster) -> CyResult<Roster>,
) -> CyResult<Verified<Roster>> {
    let _lock = store::lock(app)?;
    let held = own_roster(app, &PublicKey::Ed25519(key.verifying_key()))?;
    let new = Signed::seal(&change(&held)?, key).map_err(refusal_error)?;
    store::store_own_roster(app, &new, None, None)?;
    Ok(new)
}

/// Adds a box to the roster, or replaces the entry of the same name.
///
/// # Errors
///
/// No owner key, the owner did not confirm, or a name or key the roster cannot hold.
pub fn add_box(app: &App, owner: &dyn OwnerKey, new: &RosterBox) -> CyResult<Verified<Roster>> {
    let change = |held: &Roster| {
        next(app, held, |r| {
            r.boxes.retain(|b| b.name != new.name);
            r.boxes.push(new.clone());
        })
    };
    let held = own_roster(app, &owner.public()?)?;
    change(&held)?;
    let key = owner.confirm(&format!(
        "let the box {} ask for approvals (key {})",
        quoted(&clean(&new.name)),
        new.key.fingerprint()
    ))?;
    sign_next(app, &key, change)
}

/// How to set approvals up.
#[derive(Debug, Clone, Default)]
pub struct InitOptions {
    /// The hub's addresses for devices and remote boxes.
    pub hub_urls: Vec<String>,
    /// This machine's own way to the hub.
    pub local_url: Option<String>,
}

/// `cy approvals init`: writes roster version 1 (this box, no devices, the hub), or the next
/// version with another hub address when there is a roster already. After [`turn_off`] the first
/// roster goes on from the last version.
///
/// # Errors
///
/// No owner key on this machine (nothing is written), a bad address, or the owner did not
/// confirm.
pub fn init(app: &App, owner: &dyn OwnerKey, options: &InitOptions) -> CyResult<Verified<Roster>> {
    if crate::grant::requester_from_env().0 == crate::kernel::Requester::Job {
        return Err(CyError::new(
            "approval.job",
            "a job cannot set approvals up",
        ));
    }
    if options.hub_urls.is_empty() {
        return Err(CyError::new("approval.hub_url", "--hub-url is missing").exit(EXIT_USAGE));
    }
    for url in options.hub_urls.iter().chain(&options.local_url) {
        check_url(url)?;
    }
    let public = owner.public()?;
    let hubs = options.hub_urls.join(", ");
    let hub = Hub {
        urls: options.hub_urls.clone(),
    };
    let local = options.local_url.as_deref();
    if store::roster(app)?.is_some() {
        own_roster(app, &public)?;
        let key = owner.confirm(&format!("move the approval hub to {hubs}"))?;
        let new = sign_next(app, &key, |held| next(app, held, |r| r.hub = hub))?;
        if let Some(local) = local {
            app.journal()?
                .store()
                .write(|tx| Ok(store::set_meta(tx, store::HUB_LOCAL, Some(local))?))?;
        }
        return Ok(new);
    }
    let name = app.box_name()?;
    let key = owner.confirm(&format!("turn on remote approvals with the hub at {hubs}"))?;
    let _lock = store::lock(app)?;
    if store::roster(app)?.is_some() {
        return Err(CyError::new(
            "approval.changed",
            "approvals were set up meanwhile",
        ));
    }
    let box_key = store::ensure_key(app)?;
    let roster = Roster {
        v: cylinder_approval::VERSION,
        version: store::first_version(app)?,
        issued_at: app.clock.now_ms(),
        owner_key: public.clone(),
        hub,
        boxes: vec![RosterBox {
            name,
            key: PublicKey::Ed25519(box_key.verifying_key()),
            kind: this_kind(),
            enforced: app.is_privileged(),
        }],
        devices: Vec::new(),
    };
    let signed = Signed::seal(&roster, &key).map_err(refusal_error)?;
    store::store_own_roster(app, &signed, Some(&public), local)?;
    Ok(signed)
}

/// How to turn approvals off.
#[derive(Debug, Clone, Copy, Default)]
pub struct OffOptions {
    /// Go on although devices are paired: they can approve nothing any more.
    pub remove_devices: bool,
    /// Go on although the hub cannot tell the other boxes that the devices are gone.
    pub without_hub: bool,
}

/// What [`turn_off`] did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TurnedOff {
    /// The last roster version.
    pub roster_version: u64,
    /// The devices that lost access.
    pub devices: Vec<String>,
    /// The other boxes on the roster: they hold one of their own.
    pub boxes: Vec<String>,
    /// How many requests were open; their grants stay pending.
    pub open_requests: usize,
    /// Why the hub did not get the last roster; `None` when it has it.
    pub hub_error: Option<String>,
}

/// `cy approvals off`: signs a last roster without devices and hands it to the hub, so that the
/// other boxes hear of it too, then withdraws the open requests and removes the roster and the
/// approval key. Pending grants and the audit log stay. `None` when approvals are off already.
///
/// # Errors
///
/// A job, no owner key, `approval.devices_paired`, the owner did not confirm, or
/// `approval.hub` when other boxes could not be told: the devices are gone from the roster then,
/// and approvals stay on until this is run again.
pub async fn turn_off(
    app: &App,
    owner: &dyn OwnerKey,
    hub: &dyn Carrier,
    options: OffOptions,
) -> CyResult<Option<TurnedOff>> {
    if crate::grant::requester_from_env().0 == crate::kernel::Requester::Job {
        return Err(CyError::new(
            "approval.job",
            "a job cannot turn approvals off",
        ));
    }
    let Some(me) = Me::load(app)? else {
        return Ok(None);
    };
    let held = own_roster(app, &owner.public()?)?;
    let names: Vec<String> = held
        .devices
        .iter()
        .map(|d| quoted(&clean(&d.name)))
        .collect();
    if !names.is_empty() && !options.remove_devices {
        return Err(CyError::new(
            "approval.devices_paired",
            format!("these devices can still approve: {}", names.join(", ")),
        )
        .hint(
            "run it again with --remove-devices; they lose access and have to be paired again \
             after another `cy approvals init`",
        ));
    }
    let mut reason = "turn off remote approvals on this box".to_owned();
    if !names.is_empty() {
        let _ = write!(reason, "; these devices lose access: {}", names.join(", "));
    }
    let key = owner.confirm(&reason)?;

    let version = remove_all_devices(app, &key, &held)?;
    let boxes: Vec<String> = held
        .boxes
        .iter()
        .filter(|b| b.key != me.public())
        .map(|b| b.name.clone())
        .collect();
    let mut hub_error = None;
    if store::read_meta(app, store::UNPUBLISHED)?.is_some() {
        hub_error = sync::publish(app, hub, TOTAL)
            .await?
            .err()
            .map(|e| e.to_string());
    }
    if let Some(why) = &hub_error
        && !boxes.is_empty()
        && !options.without_hub
    {
        return Err(CyError::new(
            "approval.hub",
            format!(
                "approvals are still on: no device can approve here any more, but the hub could \
                 not be told ({why}), so these boxes still take their approvals: {}",
                boxes.join(", ")
            ),
        )
        .hint(
            "start the hub and run it again, or pass --without-hub and turn approvals off on each \
             of these boxes yourself",
        ));
    }
    let now = app.clock.now_ms();
    let open_requests = app.journal()?.store().write(|tx| {
        store::create_tables(tx)?;
        store::withdraw_requests(tx, now)
    })?;
    if hub_error.is_none() {
        // So that the hub does not list them any longer. Nothing depends on it.
        sync::retry_hub(app)?;
        let told = sync::sync_with(app, hub, None).await?;
        hub_error = told.hub_error;
    }

    let _lock = store::lock(app)?;
    let done = TurnedOff {
        roster_version: version,
        devices: held.devices.iter().map(|d| clean(&d.name)).collect(),
        boxes,
        open_requests,
        hub_error,
    };
    let data = serde_json::to_value(&done).map_err(CyError::internal)?;
    if store::remove_roster(app, version, &data)? {
        Ok(Some(done))
    } else {
        Err(changed())
    }
}

/// Signs the roster after `held` without any device, unless it lists none. Returns the version
/// held then.
fn remove_all_devices(app: &App, key: &SigningKey, held: &Roster) -> CyResult<u64> {
    if held.devices.is_empty() {
        return Ok(held.version);
    }
    let last = sign_next(app, key, |now| {
        // A device paired meanwhile is not one the owner was asked about.
        if now.version != held.version {
            return Err(changed());
        }
        next(app, now, |r| r.devices.clear())
    })?;
    for device in &held.devices {
        audit(
            app,
            "approval.device.removed",
            &device.id,
            &json!({ "device": device.id, "name": device.name, "roster_version": last.version }),
        )?;
    }
    Ok(last.version)
}

fn changed() -> CyError {
    CyError::new(
        "approval.changed",
        "the roster was changed meanwhile, so approvals are still on",
    )
    .hint("look at `cy approvals status` and run it again")
}

/// The kind of box this program runs on.
#[must_use]
pub fn this_kind() -> BoxKind {
    if cfg!(target_os = "macos") {
        BoxKind::Macos
    } else {
        BoxKind::Linux
    }
}

/// Publishes the roster signed just now, if the hub answers; else the next sync does. What to
/// tell the owner when it did not work.
///
/// # Errors
///
/// This box's own state.
pub async fn publish(app: &App, hub: &dyn Carrier) -> CyResult<Option<String>> {
    Ok(sync::publish(app, hub, TOTAL)
        .await?
        .err()
        .map(|e| format!("{e}; the roster is stored here and goes to the hub with the next sync")))
}

/// `cy device remove`: signs the next roster without the device called `which` (a name or an id).
///
/// # Errors
///
/// `device.not_found`, no owner key, or the owner did not confirm.
pub fn remove_device(
    app: &App,
    owner: &dyn OwnerKey,
    which: &str,
) -> CyResult<(Device, Verified<Roster>)> {
    let roster = own_roster(app, &owner.public()?)?;
    let device = roster
        .devices
        .iter()
        .find(|d| d.id == which)
        .or_else(|| roster.devices.iter().find(|d| d.name == which))
        .cloned()
        .ok_or_else(|| {
            CyError::new(
                "device.not_found",
                format!("no approver device `{}`", clean(which)),
            )
            .hint("list them with `cy device list`")
        })?;
    let key = owner.confirm(&format!(
        "remove the approver device {}",
        quoted(&device.name)
    ))?;
    let new = sign_next(app, &key, |held| {
        next(app, held, |r| r.devices.retain(|d| d.id != device.id))
    })?;
    audit(
        app,
        "approval.device.removed",
        &device.id,
        &json!({ "device": device.id, "name": device.name, "roster_version": new.version }),
    )?;
    Ok((device, new))
}

/// Takes a box off the roster, with the owner `key` that was just confirmed for removing it, and
/// returns the new roster. `None` when the roster does not list it, on a machine without a
/// roster, and for this machine's own box, which signs for itself.
///
/// # Errors
///
/// The roster was signed by another owner key, or a file or database error.
pub fn remove_box(app: &App, key: &SigningKey, name: &str) -> CyResult<Option<Verified<Roster>>> {
    let Some(me) = Me::load(app)? else {
        return Ok(None);
    };
    if me.name == name || me.roster.box_named(name).is_none() {
        return Ok(None);
    }
    sign_next(app, key, |held| {
        next(app, held, |r| r.boxes.retain(|b| b.name != name))
    })
    .map(Some)
}

// Pairing

/// How to pair.
#[derive(Debug, Clone, Default)]
pub struct PairOptions {
    /// The name on the roster; else the one the device gives itself.
    pub name: Option<String>,
    /// Let the device decide `word` only.
    pub word_only: bool,
    /// Accept a Mac device whose decide key needs no person.
    pub allow_no_presence: bool,
    /// The hub address in the link; else the roster's first.
    pub hub: Option<String>,
}

/// One step of pairing, as `cy device pair --json` prints it (contract 5.3). The link holds the
/// offer's secret, so a step has no `Debug` form and the link may only be shown to the owner.
#[derive(Clone, Serialize)]
#[serde(tag = "step", rename_all = "lowercase")]
pub enum Step {
    /// The offer is open.
    Offer {
        /// `pr_…`.
        id: String,
        /// The link, which is also the text of the QR code.
        link: Secret,
        /// When it ends.
        expires_at: i64,
    },
    /// A device claimed it and its claim holds; the owner is asked for its words now.
    Claimed {
        /// Its id.
        device_id: String,
        /// Its name on the roster.
        name: String,
        /// Its platform.
        platform: Platform,
        /// What its decide key needs, as it says.
        presence: Presence,
        /// Always empty: the words are on the device, and the owner has to look there.
        words: [&'static str; 0],
        /// The device the new roster will drop.
        replaces: Option<String>,
    },
    /// The new roster lists the device.
    Confirmed {
        /// Its id.
        device_id: String,
        /// The new roster's version.
        roster_version: u64,
    },
    /// The pairing ended without a device.
    Rejected {
        /// `declined`, `mac`, `signature` or `presence`.
        reason: RejectReason,
    },
    /// Nobody finished it in time.
    Expired,
}

/// How pairing ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairEnd {
    /// The device is on the roster; a note when the hub does not have it yet.
    Paired {
        /// Its name.
        name: String,
        /// What went wrong with publishing.
        note: Option<String>,
    },
    /// It was rejected, and why in words.
    Rejected(String),
    /// Time ran out.
    Expired,
    /// The caller gave up.
    Cancelled,
}

struct Pairing<'a> {
    app: &'a App,
    hub: &'a dyn Carrier,
    me: &'a Me,
    id: String,
    expires_at: i64,
}

impl Pairing<'_> {
    async fn call(
        &self,
        action: PairingAction,
        wait_s: Option<u32>,
        reason: Option<RejectReason>,
    ) -> CyResult<Result<BoxPairingAnswer, HubError>> {
        let body = BoxPairing {
            v: cylinder_approval::VERSION,
            box_name: self.me.name.clone(),
            time: self.app.clock.now_ms(),
            nonce: fsutil::random_hex(16),
            pairing: self.id.clone(),
            action,
            expires_at: (action == PairingAction::Open).then_some(self.expires_at),
            wait_s,
            reason,
        };
        let signed = Signed::seal(&body, &self.me.key).map_err(refusal_error)?;
        let within = wait_s.map_or(TOTAL, |s| Duration::from_secs(u64::from(s)) + WAIT_EXTRA);
        let call = Call {
            method: Method::Post,
            path: format!("/v1/box/pairings/{}", self.id),
            body: serde_json::to_vec(signed.signed()).map_err(CyError::internal)?,
            within,
        };
        Ok(self.hub.call(call).await.and_then(|bytes| {
            serde_json::from_slice(&bytes)
                .map_err(|e| HubError::Away(format!("the answer is malformed: {e}")))
        }))
    }

    /// Ends the pairing at the hub, so that nobody can claim it and the device hears of it. A hub
    /// that is away lets it run out.
    async fn reject(&self, reason: RejectReason) -> CyResult<()> {
        let _ = self.call(PairingAction::Reject, None, Some(reason)).await?;
        Ok(())
    }

    fn over(&self) -> bool {
        self.app.clock.now_ms() >= self.expires_at
    }

    /// Waits for a claim; `None` when time ran out.
    async fn claim(&self) -> CyResult<Option<String>> {
        while !self.over() {
            let left = (self.expires_at - self.app.clock.now_ms()).max(0) / 1000;
            let wait = u32::try_from(left)
                .unwrap_or(MAX_WAIT_SECONDS)
                .min(MAX_WAIT_SECONDS);
            match self.call(PairingAction::Poll, Some(wait), None).await? {
                Ok(BoxPairingAnswer {
                    state: PairingState::Claimed,
                    claim: Some(claim),
                    ..
                }) => return Ok(Some(claim.as_str().to_owned())),
                Ok(answer) => match answer.state {
                    PairingState::Open | PairingState::Claimed => {}
                    PairingState::Expired => return Ok(None),
                    PairingState::Confirmed | PairingState::Rejected => {
                        return Err(CyError::new(
                            "pairing.ended",
                            "the hub says this pairing is over",
                        ));
                    }
                },
                Err(HubError::Away(_)) => {}
                Err(e) => return Err(CyError::new("approval.hub", e.to_string())),
            }
            // The hub waits for us; this only slows one down that does not.
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Ok(None)
    }
}

fn check_name(name: &str) -> CyResult<()> {
    let ok =
        !name.trim().is_empty() && clean(name) == name && name.chars().count() <= MAX_NAME_CHARS;
    if ok {
        Ok(())
    } else {
        Err(CyError::new(
            "device.name",
            format!("a device name is one line of at most {MAX_NAME_CHARS} characters"),
        )
        .exit(EXIT_USAGE))
    }
}

/// The entries a new device takes the place of: the one with its name, and one with its keys (the
/// same device under another name).
fn replaced(roster: &Roster, name: &str, claim: &Claim) -> Vec<Device> {
    roster
        .devices
        .iter()
        .filter(|d| {
            d.name == name || d.auth_key == claim.auth_key || d.decide_key == claim.decide_key
        })
        .cloned()
        .collect()
}

/// What the owner is asked: what is added, the name, the words, and nothing the device did not
/// sign. The name is quoted, so that text in it cannot pass for the words.
fn pair_question(name: &str, claim: &Claim, replaces: &[Device], ends_at: i64) -> Question {
    let mut more = String::new();
    if claim.name != name {
        let _ = write!(more, "; it calls itself {}", quoted(&claim.name));
    }
    for old in replaces {
        let _ = write!(more, "; it replaces the device {}", quoted(&old.name));
    }
    if claim.presence == Presence::None {
        more.push_str("; it approves WITHOUT a presence check");
        if claim.platform == Platform::Macos {
            more.push_str(" (--allow-no-presence)");
        }
    }
    let what = format!("add an approver device {}", quoted(name));
    Question::new(what, more, claim.words(), ends_at)
}

/// Why nothing was added, without saying which words were right.
const WRONG_WORDS: &str = "the words you chose are not the ones of the device that opened this \
                           link. Some words are wrong on purpose; start again and look at the \
                           device";
const NO_WORDS: &str = "you confirmed none of the words. If the device did show six words and they \
                        were never offered, another program opened the link: find out which before \
                        you pair again";

/// `cy device pair`: opens an offer, waits for a device to claim it, checks the claim, asks the
/// owner for the six words on the device and, when they are right, signs and publishes the next
/// roster.
///
/// `show` gets every step; `cancelled` ends an open offer.
///
/// # Errors
///
/// No roster or owner key here, a hub that does not take the offer, or this box's own state.
pub async fn pair(
    app: &App,
    owner: &dyn OwnerKey,
    hub: &dyn Carrier,
    options: &PairOptions,
    show: &mut dyn FnMut(&Step),
    cancelled: impl Future<Output = ()>,
) -> CyResult<PairEnd> {
    if crate::grant::requester_from_env().0 == crate::kernel::Requester::Job {
        return Err(CyError::new("approval.job", "a job cannot pair devices"));
    }
    if let Some(name) = &options.name {
        check_name(name)?;
    }
    let public = owner.public()?;
    let roster = own_roster(app, &public)?;
    let me = Me::load(app)?.ok_or_else(off)?;
    let address = options
        .hub
        .clone()
        .or_else(|| roster.hub.urls.first().cloned())
        .ok_or_else(|| CyError::new("approval.hub_url", "the roster names no hub"))?;
    check_url(&address)?;
    // The hub has to know this box before it takes an offer.
    if store::read_meta(app, store::UNPUBLISHED)?.is_some()
        && let Err(e) = sync::publish(app, hub, TOTAL).await?
    {
        return Err(CyError::new("approval.hub", e.to_string()));
    }

    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).map_err(CyError::internal)?;
    // From here on nothing this process prints can show it, but for the link itself.
    redact::register(&b64_encode(&secret));
    let pairing = Pairing {
        app,
        hub,
        me: &me,
        id: format!("pr_{}", fsutil::random_hex(10)),
        expires_at: app.clock.now_ms() + MAX_OFFER_MS,
    };
    let offer = Offer {
        id: pairing.id.clone(),
        secret: PairingSecret(secret),
        owner: public.fingerprint(),
        expires_at: pairing.expires_at,
        hub: address,
    };
    if let Err(e) = pairing.call(PairingAction::Open, None, None).await? {
        return Err(CyError::new("approval.hub", e.to_string())
            .hint("start the hub and check `cy approvals status`"));
    }
    show(&Step::Offer {
        id: offer.id.clone(),
        link: Secret::new(offer.link()),
        expires_at: offer.expires_at,
    });

    let claimed = tokio::select! {
        claimed = pairing.claim() => claimed?,
        () = cancelled => {
            pairing.reject(RejectReason::Cancelled).await?;
            return Ok(PairEnd::Cancelled);
        }
    };
    let Some(text) = claimed else {
        show(&Step::Expired);
        return Ok(PairEnd::Expired);
    };
    let checked = Claim::parse(text.as_bytes())
        .map_err(ClaimRefusal::Malformed)
        .and_then(|claim| {
            claim.check(&offer.id, &offer.secret, options.allow_no_presence)?;
            Ok(claim)
        });
    let claim = match checked {
        Ok(claim) => claim,
        Err(refusal) => {
            let reason = match refusal {
                ClaimRefusal::Malformed(_) | ClaimRefusal::Mac => RejectReason::Mac,
                ClaimRefusal::Signature => RejectReason::Signature,
                ClaimRefusal::Presence => RejectReason::Presence,
            };
            pairing.reject(reason).await?;
            show(&Step::Rejected { reason });
            return Ok(PairEnd::Rejected(refusal.to_string()));
        }
    };
    confirm_claim(&pairing, owner, options, show, &claim).await
}

/// Asks the owner about the keys that claimed the offer and, when he finds their words, puts them on
/// the roster.
async fn confirm_claim(
    pairing: &Pairing<'_>,
    owner: &dyn OwnerKey,
    options: &PairOptions,
    show: &mut dyn FnMut(&Step),
    claim: &Claim,
) -> CyResult<PairEnd> {
    let app = pairing.app;
    let name = options.name.clone().unwrap_or_else(|| claim.name.clone());
    let device = Device {
        id: claim.device_id(),
        name: name.clone(),
        platform: claim.platform,
        auth_key: claim.auth_key.clone(),
        decide_key: claim.decide_key.clone(),
        kem_key: claim.kem_key.clone(),
        presence: claim.presence,
        tiers: if options.word_only || claim.presence == Presence::None {
            vec![Tier::Word]
        } else {
            vec![Tier::Word, Tier::Strong]
        },
        added_at: app.clock.now_ms(),
    };
    let add = |held: &Roster, old: &[Device]| {
        next(app, held, |r| {
            r.devices.retain(|d| old.iter().all(|o| o.id != d.id));
            r.devices.push(device.clone());
        })
    };
    let held = own_roster(app, &owner.public()?)?;
    let replaces = replaced(&held, &name, claim);
    // Keys the roster cannot hold are refused before the owner is asked.
    if let Err(e) = add(&held, &replaces) {
        let reason = RejectReason::Signature;
        pairing.reject(reason).await?;
        show(&Step::Rejected { reason });
        return Ok(PairEnd::Rejected(e.message));
    }
    show(&Step::Claimed {
        device_id: device.id.clone(),
        name: name.clone(),
        platform: device.platform,
        presence: device.presence,
        words: [],
        replaces: replaces.first().map(|d| d.id.clone()),
    });
    let question = pair_question(&name, claim, &replaces, pairing.expires_at);
    let answer = match owner.compare(&question) {
        Ok(Answer::Right(key)) => Ok(key),
        Ok(Answer::Wrong) => Err(WRONG_WORDS.to_owned()),
        Ok(Answer::None) if pairing.over() => {
            show(&Step::Expired);
            return Ok(PairEnd::Expired);
        }
        Ok(Answer::None) => Err(NO_WORDS.to_owned()),
        Err(e) => Err(e.message),
    };
    let key = match answer {
        Ok(key) => key,
        Err(why) => {
            let reason = RejectReason::Declined;
            pairing.reject(reason).await?;
            show(&Step::Rejected { reason });
            return Ok(PairEnd::Rejected(why));
        }
    };
    if pairing.over() {
        show(&Step::Expired);
        return Ok(PairEnd::Expired);
    }
    let new = sign_next(app, &key, |held| {
        // What the owner confirmed is what is signed.
        if replaced(held, &name, claim) != replaces {
            return Err(CyError::new(
                "approval.changed",
                "the devices on the roster changed meanwhile; pair again",
            ));
        }
        add(held, &replaces)
    })?;
    audit(
        app,
        "approval.device.added",
        &device.id,
        &json!({
            "device": device.id, "name": name, "platform": device.platform,
            "presence": device.presence, "tiers": device.tiers, "roster_version": new.version,
            "replaces": replaces.iter().map(|d| &d.id).collect::<Vec<_>>(),
        }),
    )?;
    let mut note = publish(app, pairing.hub).await?;
    for _ in 0..2 {
        if note.is_none() {
            break;
        }
        // The device waits for this roster.
        tokio::time::sleep(Duration::from_millis(500)).await;
        note = publish(app, pairing.hub).await?;
    }
    show(&Step::Confirmed {
        device_id: device.id,
        roster_version: new.version,
    });
    Ok(PairEnd::Paired { name, note })
}

// Decisions at this machine

/// Signs a decision about an open request with the owner key and applies it through the same
/// check as a device's. The owner has confirmed `key` for this.
///
/// # Errors
///
/// `approval.not_pending`, `approval.expired` or `approval.refused`, or a database error.
pub fn decide(
    app: &App,
    key: &SigningKey,
    request: &str,
    verb: Verb,
    choice: &Choice,
    note: Option<&str>,
) -> CyResult<()> {
    let me = Me::load(app)?.ok_or_else(off)?;
    let row = app
        .journal()?
        .store()
        .read(|conn| Ok(store::request(conn, request)?))?
        .ok_or_else(|| CyError::new("approval.no_request", "this box has no such request"))?;
    let stored = row.open(&me.public()).map_err(refusal_error)?;
    // A request from before there were scopes offers none; without one it is for one run too.
    let scope = choice
        .scope
        .filter(|s| *s != Scope::Once || stored.subject.offers(*s));
    let decision = Decision {
        v: cylinder_approval::VERSION,
        request: stored.id.clone(),
        request_digest: stored.digest(),
        box_name: me.name.clone(),
        decision: verb,
        device: OWNER_DEVICE.to_owned(),
        decided_at: app.clock.now_ms(),
        constraints: (scope.is_some() || choice.only.is_some()).then(|| Constraints {
            max_ttl_ms: None,
            scope,
            capabilities: choice.only.clone(),
        }),
        note: note.map(clean).filter(|n| !n.is_empty()),
    };
    let signed = Signed::seal(&decision, key).map_err(refusal_error)?;
    apply::decide(app, request, signed.signed())
}
