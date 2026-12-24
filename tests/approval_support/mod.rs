//! A box with a roster, an owner key and devices with software keys, and a hub in memory that
//! checks a box's calls like the real one. No Keychain, no prompt, no network.

#![allow(
    dead_code,
    reason = "each test file that includes this module uses some of it"
)]

use std::sync::{Arc, Mutex};

use cylinder::app::App;
use cylinder::approval::carrier::{Call, Carrier, HubError, Method};
use cylinder::approval::owner::{self, InitOptions, OwnerKey};
use cylinder::approval::store;
use cylinder::clock::ManualClock;
use cylinder::grant::{self, NewGrant};
use cylinder::output::{CyError, CyResult};
use cylinder::presence::{Fixed, Presence as _, PresenceError};
use cylinder_approval::pairing::{
    BoxPairingAnswer, Claim, NewDevice, Offer, PairingAction, PairingState, RejectReason,
};
use cylinder_approval::soft::{P256Key, ed25519_from_seed};
use cylinder_approval::sync::{Acked, DecisionDelivery, RefusedRequest, SyncAnswer, SyncBody};
use cylinder_approval::{
    Command, CommandKind, Constraints, Decision, Device, JsonText, Platform, Presence, PublicKey,
    Request, Roster, Signed, Signer as _, Tier, Verb, Verified, accept_roster, check_box_pairing,
    check_sync, device_id, verify_request,
};
use ed25519_dalek::SigningKey;
use futures::future::BoxFuture;

use crate::support::{Env, Setup};

/// Now, for boxes on a test clock.
pub const T: i64 = 1_797_175_000_000;

/// How long a box holds a device's answer.
pub const HOLD: i64 = 6000;

pub const DEPLOYER: &str = "[profiles.deployer]\ncapabilities = [\"k8s:web#deploy\"]\n";

/// The owner key in memory, behind a fixed presence answer.
pub struct TestOwner {
    pub key: SigningKey,
    pub presence: Fixed,
    /// The words on the screen of the device that is being paired.
    pub screen: Arc<Mutex<Option<String>>>,
    /// Whether they look there and confirm only those, or confirm everything.
    pub looks: bool,
    /// How long they take for one prompt.
    pub takes: Option<(Arc<ManualClock>, i64)>,
}

impl TestOwner {
    pub fn new() -> Self {
        Self {
            key: ed25519_from_seed(&[100; 32]),
            presence: Fixed::confirm(),
            screen: Arc::default(),
            looks: true,
            takes: None,
        }
    }

    /// Confirms every prompt at once.
    pub fn blind() -> Self {
        Self {
            looks: false,
            ..Self::new()
        }
    }

    pub fn declining() -> Self {
        Self {
            presence: Fixed::new(Err(PresenceError::Declined("cancelled".to_owned()))),
            ..Self::new()
        }
    }
}

impl OwnerKey for TestOwner {
    fn public(&self) -> CyResult<PublicKey> {
        Ok(self.key.public_key())
    }

    fn confirm(&self, reason: &str) -> CyResult<SigningKey> {
        self.presence
            .confirm(reason)
            .map_err(|e| CyError::new("approval.not_confirmed", e.to_string()))?;
        if let Some((clock, ms)) = &self.takes {
            clock.advance(*ms);
        }
        if let Some(words) = self.screen.lock().unwrap().as_ref()
            && self.looks
            && reason.starts_with("add an approver device")
            && !reason.contains(&format!(" with the words: {words}"))
        {
            return Err(CyError::new("approval.not_confirmed", "other words"));
        }
        Ok(self.key.clone())
    }
}

/// A device with software keys.
#[derive(Clone)]
pub struct Phone {
    pub auth: P256Key,
    pub decide: P256Key,
}

impl Phone {
    pub fn new(n: u8) -> Self {
        Self {
            auth: P256Key::from_bytes(&[n; 32]).unwrap(),
            decide: P256Key::from_bytes(&[n + 100; 32]).unwrap(),
        }
    }

    pub fn id(&self) -> String {
        device_id(&self.auth.public_key())
    }

    pub fn entry(&self, name: &str, presence: Presence, tiers: &[Tier]) -> Device {
        Device {
            id: self.id(),
            name: name.to_owned(),
            platform: Platform::Ios,
            auth_key: self.auth.public_key(),
            decide_key: self.decide.public_key(),
            kem_key: None,
            presence,
            tiers: tiers.to_vec(),
            added_at: T,
        }
    }

    pub fn body(&self, request: &Verified<Request>, verb: Verb, now: i64) -> Decision {
        Decision {
            v: 1,
            request: request.id.clone(),
            request_digest: request.digest(),
            box_name: request.box_name.clone(),
            decision: verb,
            device: self.id(),
            decided_at: now,
            constraints: None,
            note: None,
        }
    }

    pub fn sign(&self, body: &Decision) -> Signed {
        Signed::seal(body, &self.decide).unwrap().signed().clone()
    }

    pub fn approve(&self, request: &Verified<Request>, now: i64) -> Signed {
        self.sign(&self.body(request, Verb::Approve, now))
    }

    pub fn approve_for(&self, request: &Verified<Request>, now: i64, max_ttl_ms: i64) -> Signed {
        let mut body = self.body(request, Verb::Approve, now);
        body.constraints = Some(Constraints {
            max_ttl_ms: Some(max_ttl_ms),
            ..Constraints::default()
        });
        self.sign(&body)
    }

    pub fn deny(&self, request: &Verified<Request>, now: i64, note: &str) -> Signed {
        let mut body = self.body(request, Verb::Deny, now);
        body.note = Some(note.to_owned());
        // Denying needs no presence: the auth key signs it.
        Signed::seal(&body, &self.auth).unwrap().signed().clone()
    }

    pub fn end(&self, id: &str, grant: &str, now: i64) -> Signed {
        let body = Command {
            v: 1,
            id: id.to_owned(),
            command: CommandKind::GrantEnd,
            box_name: "mac".to_owned(),
            grant: Some(grant.to_owned()),
            request: None,
            decision: None,
            hold_ms: None,
            device: self.id(),
            issued_at: now,
            expires_at: now + 600_000,
        };
        Signed::seal(&body, &self.auth).unwrap().signed().clone()
    }

    /// A command about the decision `held` of this or another device.
    pub fn about(
        &self,
        id: &str,
        command: CommandKind,
        request: &Verified<Request>,
        held: &Signed,
        now: i64,
    ) -> Signed {
        let body = Command {
            v: 1,
            id: id.to_owned(),
            command,
            box_name: request.box_name.clone(),
            grant: None,
            request: Some(request.id.clone()),
            decision: Some(cylinder_approval::digest(&held.body_bytes().unwrap())),
            hold_ms: (command == CommandKind::DecisionHold).then_some(120_000),
            device: self.id(),
            issued_at: now,
            expires_at: now + 86_400_000,
        };
        Signed::seal(&body, &self.auth).unwrap().signed().clone()
    }

    /// Takes the decision `held` back.
    pub fn undo(&self, id: &str, request: &Verified<Request>, held: &Signed, now: i64) -> Signed {
        self.about(id, CommandKind::DecisionUndo, request, held, now)
    }

    /// Keeps the denial `held` for two minutes.
    pub fn hold(&self, id: &str, request: &Verified<Request>, held: &Signed, now: i64) -> Signed {
        self.about(id, CommandKind::DecisionHold, request, held, now)
    }

    pub fn claim(&self, link: &str, name: &str, platform: Platform, presence: Presence) -> Claim {
        let offer = Offer::parse(link).unwrap();
        let device = NewDevice {
            name: name.to_owned(),
            platform,
            model: Some("Model-X".to_owned()),
            kem_key: None,
            presence,
        };
        Claim::new(&offer, device, &self.auth, &self.decide).unwrap()
    }
}

#[derive(Default)]
pub struct State {
    pub now: i64,
    pub away: bool,
    pub roster: Option<Verified<Roster>>,
    pub bodies: Vec<SyncBody>,
    pub calls: Vec<String>,
    /// Every body as it came, for checks on what must never reach the hub.
    pub raw: Vec<Vec<u8>>,
    pub decisions: Vec<DecisionDelivery>,
    pub commands: Vec<Signed>,
    /// Handed out instead of the published roster.
    pub offer_roster: Option<Signed>,
    /// Overrides what is acknowledged.
    pub ack: Option<Acked>,
    /// Requests that are not taken.
    pub refused: Vec<RefusedRequest>,
    pub pairing: Option<(PairingState, Option<String>)>,
    pub rejected: Option<RejectReason>,
    /// Makes the claim when the box polls.
    pub on_poll: Option<Box<dyn FnMut() -> Option<Claim> + Send>>,
    /// A call that waits lets the time pass on this clock.
    pub passes: Option<Arc<ManualClock>>,
    /// A call that waits gets these commands a second later instead.
    pub at_wait: Vec<Signed>,
}

/// The hub in memory.
#[derive(Default, Clone)]
pub struct MemoryHub(pub Arc<Mutex<State>>);

impl MemoryHub {
    pub fn at(now: i64) -> Self {
        let hub = Self::default();
        hub.0.lock().unwrap().now = now;
        hub
    }

    pub fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        f(&mut self.0.lock().unwrap())
    }

    pub fn deliver(&self, request: &str, signed: &Signed) {
        self.with(|s| {
            s.decisions = vec![DecisionDelivery {
                request: request.to_owned(),
                signed: signed.clone(),
            }];
        });
    }

    pub fn last(&self) -> SyncBody {
        self.with(|s| s.bodies.last().unwrap().clone())
    }

    fn answer(&self, call: &Call) -> Result<Vec<u8>, HubError> {
        let mut s = self.0.lock().unwrap();
        s.calls.push(call.path.clone());
        if s.away {
            return Err(HubError::Away("off".to_owned()));
        }
        s.raw.push(call.body.clone());
        let refused = |code: &str| HubError::Refused {
            code: code.to_owned(),
            message: code.to_owned(),
        };
        let signed: Signed = serde_json::from_slice(&call.body).unwrap();
        if call.method == Method::Put {
            let key = match &s.roster {
                Some(held) => held.owner_key.clone(),
                None => PublicKey::parse(&signed.key).unwrap(),
            };
            // The same roster again changes nothing.
            if s.roster.as_ref().is_some_and(|r| *r.signed() == signed) {
                return Ok(b"{}".to_vec());
            }
            let held = s.roster.as_ref().map(|r| r.version);
            let new = accept_roster(&signed, &key, held).map_err(|e| refused(e.code()))?;
            if s.pairing.is_some() {
                s.pairing = Some((PairingState::Confirmed, None));
            }
            s.roster = Some(new);
            return Ok(b"{}".to_vec());
        }
        let Some(roster) = s.roster.clone() else {
            return Err(refused("unauthenticated"));
        };
        if let Some(id) = call.path.strip_prefix("/v1/box/pairings/") {
            let body =
                check_box_pairing(&signed, &roster, id, s.now).map_err(|e| refused(e.code()))?;
            match body.action {
                PairingAction::Open => s.pairing = Some((PairingState::Open, None)),
                PairingAction::Reject => {
                    s.rejected = body.reason;
                    s.pairing = Some((PairingState::Rejected, None));
                }
                PairingAction::Poll => {
                    if let Some(mut f) = s.on_poll.take() {
                        if let Some(claim) = f() {
                            let text = serde_json::to_string(&claim).unwrap();
                            s.pairing = Some((PairingState::Claimed, Some(text)));
                        }
                        s.on_poll = Some(f);
                    }
                }
            }
            let (state, claim) = s.pairing.clone().unwrap();
            let answer = BoxPairingAnswer {
                state,
                claim: claim.map(|c| JsonText::new(c).unwrap()),
                time: s.now,
            };
            return Ok(serde_json::to_vec(&answer).unwrap());
        }
        assert_eq!(call.path, "/v1/box/sync");
        let body = check_sync(&signed, &roster, s.now).map_err(|e| refused(e.code()))?;
        for request in &body.requests {
            verify_request(request, &roster).unwrap();
        }
        let acked = s.ack.clone().unwrap_or_else(|| Acked {
            audit_seq: body
                .audit
                .records
                .last()
                .map_or(body.audit.after, |r| r.seq),
            requests: body
                .requests
                .iter()
                .map(|r| verify_request(r, &roster).unwrap().id.clone())
                .collect(),
            resolutions: body.resolutions.iter().map(|r| r.request.clone()).collect(),
            commands: body.commands.iter().map(|c| c.id.clone()).collect(),
        });
        if let Some(wait) = &body.wait
            && let Some(clock) = s.passes.clone()
        {
            let seconds = if s.at_wait.is_empty() {
                i64::from(wait.seconds)
            } else {
                s.commands = std::mem::take(&mut s.at_wait);
                1
            };
            clock.advance(seconds * 1000);
            s.now += seconds * 1000;
        }
        let newer = (roster.version > body.roster_version).then(|| roster.signed().clone());
        let answer = SyncAnswer {
            acked,
            refused: s.refused.clone(),
            roster: s.offer_roster.clone().or(newer),
            decisions: s.decisions.clone(),
            commands: s.commands.clone(),
            time: s.now,
        };
        s.bodies.push(body.into_body());
        Ok(serde_json::to_vec(&answer).unwrap())
    }
}

impl Carrier for MemoryHub {
    fn call(&self, call: Call) -> BoxFuture<'_, Result<Vec<u8>, HubError>> {
        let answer = self.answer(&call);
        Box::pin(async move { answer })
    }
}

/// A box with approvals on and one paired phone that may decide everything.
pub struct World {
    pub env: Env,
    pub app: App,
    pub clock: Arc<ManualClock>,
    pub hub: MemoryHub,
    pub phone: Phone,
    pub owner: TestOwner,
}

impl World {
    pub fn plain() -> Self {
        Self::plain_with("")
    }

    /// With more in `cylinder.toml`.
    pub fn plain_with(config: &str) -> Self {
        let env = Env::with(&Setup {
            extra_config: format!("{DEPLOYER}{config}"),
            ..Setup::default()
        });
        let clock = Arc::new(ManualClock::at(T));
        let app = env.app_with(clock.clone());
        Self {
            env,
            app,
            clock,
            hub: MemoryHub::at(T),
            phone: Phone::new(1),
            owner: TestOwner::new(),
        }
    }

    pub fn init(&self) {
        let options = InitOptions {
            hub_urls: vec!["https://mac.example.ts.net:8443".to_owned()],
            local_url: None,
        };
        owner::init(&self.app, &self.owner, &options).unwrap();
    }

    pub fn new() -> Self {
        Self::with("")
    }

    /// With more in `cylinder.toml`.
    pub fn with(config: &str) -> Self {
        let world = Self::plain_with(config);
        world.init();
        let both = [Tier::Word, Tier::Strong];
        let phone = world.phone.entry("phone", Presence::Biometry, &both);
        world.publish(|r| r.devices.push(phone));
        world
    }

    /// Signs the next roster, stores it on the box and at the hub.
    pub fn publish(&self, change: impl FnOnce(&mut Roster)) -> Signed {
        let signed = self.next_roster(change);
        store::install_roster(&self.app, &signed).unwrap();
        self.set_hub_roster(&signed);
        signed
    }

    pub fn next_roster(&self, change: impl FnOnce(&mut Roster)) -> Signed {
        let mut next = store::roster(&self.app).unwrap().unwrap().into_body();
        next.version += 1;
        change(&mut next);
        Signed::seal(&next, &self.owner.key)
            .unwrap()
            .signed()
            .clone()
    }

    pub fn set_hub_roster(&self, signed: &Signed) {
        let roster = accept_roster(signed, &self.owner.key.public_key(), None).unwrap();
        self.hub.with(|s| s.roster = Some(roster));
    }

    pub fn advance(&self, ms: i64) {
        self.clock.advance(ms);
        self.hub.with(|s| s.now += ms);
    }

    /// Requests a grant and returns its id and, when there is one, its request's.
    pub async fn ask(&self, new: NewGrant) -> (String, Option<String>) {
        let report = grant::request(&self.app, new).await.unwrap();
        (
            report.json["grant"].as_str().unwrap().to_owned(),
            report.json["request"].as_str().map(str::to_owned),
        )
    }

    pub async fn strong(&self) -> (String, Verified<Request>) {
        let (grant, request) = self.ask(strong()).await;
        (grant, self.request(&request.unwrap()))
    }

    pub async fn word(&self) -> (String, Verified<Request>) {
        let (grant, request) = self.ask(word()).await;
        (grant, self.request(&request.unwrap()))
    }

    /// A stored request, read back and verified under the box key on the roster.
    pub fn request(&self, id: &str) -> Verified<Request> {
        let (body, sig): (Vec<u8>, String) = self
            .app
            .journal()
            .unwrap()
            .store()
            .raw()
            .query_row(
                "SELECT body, sig FROM approval_requests WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let roster = store::roster(&self.app).unwrap().unwrap();
        let signed = Signed {
            body_b64: cylinder_approval::b64_encode(&body),
            sig,
            key: roster.boxes[0].key.to_string(),
        };
        verify_request(&signed, &roster).unwrap()
    }

    /// The state and `decided_by` of a stored request.
    pub fn closed(&self, id: &str) -> (String, Option<String>) {
        self.app
            .journal()
            .unwrap()
            .store()
            .raw()
            .query_row(
                "SELECT state, decided_by FROM approval_requests WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    }

    pub fn grant(&self, id: &str) -> grant::Grant {
        grant::get(&self.app.journal().unwrap(), id).unwrap()
    }

    /// One sync that does not stay until an answer it took counts: the test moves the clock.
    pub async fn sync(&self) -> cylinder::approval::SyncReport {
        cylinder::approval::sync::exchange(&self.app, &self.hub, None)
            .await
            .unwrap()
    }

    /// Hands `signed` over and syncs.
    pub async fn answer(
        &self,
        request: &Verified<Request>,
        signed: &Signed,
    ) -> cylinder::approval::SyncReport {
        self.hub.deliver(&request.id, signed);
        self.sync().await
    }

    /// Hands commands over beside what the hub hands out already, and syncs.
    pub async fn command(&self, commands: &[Signed]) -> cylinder::approval::SyncReport {
        self.hub.with(|s| s.commands = commands.to_vec());
        self.sync().await
    }

    /// Lets the time pass in which an answer can be taken back, and syncs.
    pub async fn settle(&self) -> cylinder::approval::SyncReport {
        self.advance(HOLD);
        self.sync().await
    }

    /// The audit records with this action.
    pub fn audited(&self, action: &str) -> Vec<serde_json::Value> {
        self.env
            .audit()
            .into_iter()
            .filter(|r| r["action"] == action)
            .collect()
    }
}

fn explained(new: NewGrant) -> NewGrant {
    NewGrant {
        subject: "w1".to_owned(),
        what: Some("Change the parser".to_owned()),
        why: Some("The release build fails".to_owned()),
        ..new
    }
}

/// A grant that policy makes `strong`.
pub fn strong() -> NewGrant {
    explained(NewGrant {
        profile: "deployer".to_owned(),
        ..NewGrant::default()
    })
}

/// A grant that policy makes `word`.
pub fn word() -> NewGrant {
    explained(NewGrant {
        profile: "github-worker".to_owned(),
        repos: vec!["acme/app".to_owned(), "acme/lib".to_owned()],
        ..NewGrant::default()
    })
}
