//! A hub in this process with a made-up owner, two boxes and two devices.
#![allow(
    dead_code,
    clippy::missing_panics_doc,
    reason = "test support: used in parts, and it panics on purpose"
)]

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use cylinder_approval::hubauth::{Call, CallAuth};
use cylinder_approval::soft::{P256Key, ed25519_from_seed};
use cylinder_approval::sync::{
    Audit, AuditRecord, CommandResult, CommandState, DecidedBy, Held, RefusalReport, Resolution,
    ResolutionState, SyncBody, Undone, Wait,
};
use cylinder_approval::{
    BoxKind, Command, CommandKind, Decision, Device, Hub, JsonText, Platform, Presence, Request,
    Roster, RosterBox, Signed, Signer, Tier, Verb, Verified, device_id, digest,
};
use cylinder_hub::dev::{Answer, Api};
use cylinder_hub::serve::{Clock, Options, Running, start};
use serde_json::{Value, json};

pub const HOUR: i64 = 3_600_000;
pub const DAY: i64 = 24 * HOUR;
/// How long a box holds a decision.
pub const HOLD: i64 = 6000;

/// The keys of a device: auth, then decide.
pub struct Keys(pub P256Key, pub P256Key);

impl Keys {
    pub fn new(n: u8) -> Self {
        let key = |n| P256Key::from_bytes(&[n; 32]).unwrap();
        Self(key(n), key(n + 1))
    }

    pub fn id(&self) -> String {
        device_id(&self.0.public_key())
    }
}

pub fn owner() -> impl Signer {
    ed25519_from_seed(&[100; 32])
}

pub fn box_key(name: &str) -> impl Signer {
    ed25519_from_seed(&[if name == "mac" { 101 } else { 102 }; 32])
}

pub fn listed(name: &str, keys: &Keys, tiers: &[Tier]) -> Device {
    Device {
        id: keys.id(),
        name: name.to_owned(),
        platform: Platform::Ios,
        auth_key: keys.0.public_key(),
        decide_key: keys.1.public_key(),
        kem_key: None,
        presence: Presence::Biometry,
        tiers: tiers.to_vec(),
        added_at: 1,
    }
}

pub fn roster(version: u64, devices: Vec<Device>) -> Roster {
    let listed = |name: &str, kind, enforced| RosterBox {
        name: name.to_owned(),
        key: box_key(name).public_key(),
        kind,
        enforced,
    };
    Roster {
        v: 1,
        version,
        issued_at: 1,
        owner_key: owner().public_key(),
        hub: Hub {
            urls: vec!["http://127.0.0.1:1".to_owned()],
        },
        boxes: vec![
            listed("mac", BoxKind::Macos, false),
            listed("devbox", BoxKind::Linux, true),
        ],
        devices,
    }
}

pub struct World {
    pub hub: Running,
    pub api: Api,
    pub phone: Keys,
    /// May decide `word` only.
    pub tablet: Keys,
    pub dir: tempfile::TempDir,
    clock: Arc<AtomicI64>,
}

pub fn real_now() -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    i64::try_from(now.as_millis()).unwrap()
}

pub fn number() -> u64 {
    use std::sync::atomic::AtomicU64;
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl World {
    pub async fn new() -> Self {
        Self::with(|_| {}).await
    }

    pub async fn with(change: impl FnOnce(&mut Options)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let world = Self::bare(dir, change).await;
        let first = world.first_roster(1);
        world.publish(&first).await.ok().unwrap();
        world
    }

    /// A hub in `dir` without a roster of ours.
    pub async fn bare(dir: tempfile::TempDir, change: impl FnOnce(&mut Options)) -> Self {
        let clock = Arc::new(AtomicI64::new(0));
        let mut options = Options::new(&dir.path().join("hub"));
        let offset = Arc::clone(&clock);
        options.clock = Clock::new(move || real_now() + offset.load(Ordering::Relaxed));
        options.confirm_wait = std::time::Duration::from_millis(100);
        change(&mut options);
        let hub = start(options).await.unwrap();
        Self {
            api: Api::new(&hub.url()).unwrap(),
            hub,
            phone: Keys::new(1),
            tablet: Keys::new(3),
            dir,
            clock,
        }
    }

    pub fn first_roster(&self, version: u64) -> Roster {
        roster(
            version,
            vec![
                listed("phone", &self.phone, &[Tier::Word, Tier::Strong]),
                listed("tablet", &self.tablet, &[Tier::Word]),
            ],
        )
    }

    pub async fn publish(&self, roster: &Roster) -> Answer {
        self.publish_signed(Signed::seal(roster, &owner()).unwrap().signed())
            .await
    }

    pub async fn publish_signed(&self, signed: &Signed) -> Answer {
        let body = serde_json::to_vec(signed).unwrap();
        self.api
            .call("PUT", "/v1/box/roster", &[], body)
            .await
            .unwrap()
    }

    pub fn now(&self) -> i64 {
        real_now() + self.clock.load(Ordering::Relaxed)
    }

    pub fn advance(&self, ms: i64) {
        self.clock.fetch_add(ms, Ordering::Relaxed);
    }

    // Devices

    pub fn headers(
        &self,
        keys: &Keys,
        method: &str,
        target: &str,
        body: &[u8],
        valid_until: Option<i64>,
    ) -> Vec<(&'static str, String)> {
        let mut nonce = [0; 16];
        nonce[..8].copy_from_slice(&number().to_be_bytes());
        let call = Call {
            method,
            target,
            body,
        };
        CallAuth::sign(&call, &keys.id(), &keys.0, self.now(), nonce, valid_until).headers()
    }

    pub async fn call(&self, keys: &Keys, method: &str, target: &str, body: Vec<u8>) -> Answer {
        let headers = self.headers(keys, method, target, &body, None);
        self.api.call(method, target, &headers, body).await.unwrap()
    }

    pub async fn get(&self, target: &str) -> Value {
        let answer = self.call(&self.phone, "GET", target, Vec::new()).await;
        answer.ok().unwrap()
    }

    pub fn decision(
        &self,
        keys: &Keys,
        request: &Verified<Request>,
        verb: Verb,
        note: Option<&str>,
    ) -> Decision {
        Decision {
            v: 1,
            request: request.id.clone(),
            request_digest: request.digest(),
            box_name: request.box_name.clone(),
            decision: verb,
            device: keys.id(),
            decided_at: self.now(),
            constraints: None,
            note: note.map(str::to_owned),
        }
    }

    pub async fn post(&self, keys: &Keys, id: &str, signed: &Signed) -> Answer {
        let body = serde_json::to_vec(signed).unwrap();
        self.call(keys, "POST", &format!("/v1/requests/{id}/decision"), body)
            .await
    }

    /// Signs with the right key and posts.
    pub async fn decide(&self, keys: &Keys, request: &Verified<Request>, verb: Verb) -> Answer {
        let body = self.decision(keys, request, verb, None);
        let key = if verb == Verb::Approve {
            &keys.1
        } else {
            &keys.0
        };
        let signed = Signed::seal(&body, key).unwrap();
        self.post(keys, &request.id, signed.signed()).await
    }

    /// A signed decision, with the key an app uses.
    pub fn signed(
        &self,
        keys: &Keys,
        request: &Verified<Request>,
        verb: Verb,
        note: Option<&str>,
    ) -> Verified<Decision> {
        let body = self.decision(keys, request, verb, note);
        let key = if verb == Verb::Approve {
            &keys.1
        } else {
            &keys.0
        };
        Signed::seal(&body, key).unwrap()
    }

    /// Posts `decision.undo` for `decision`, or `decision.hold` with `hold_ms`. Returns its id.
    pub async fn about(
        &self,
        keys: &Keys,
        decision: &Verified<Decision>,
        hold_ms: Option<i64>,
    ) -> (String, Signed, Answer) {
        let id = format!("cm_{}", number());
        let body = Command {
            v: 1,
            id: id.clone(),
            command: if hold_ms.is_some() {
                CommandKind::DecisionHold
            } else {
                CommandKind::DecisionUndo
            },
            box_name: decision.box_name.clone(),
            grant: None,
            request: Some(decision.request.clone()),
            decision: Some(decision.digest()),
            hold_ms,
            device: keys.id(),
            issued_at: self.now(),
            expires_at: self.now() + DAY,
        };
        let signed = Signed::seal(&body, &keys.0).unwrap().signed().clone();
        let bytes = serde_json::to_vec(&signed).unwrap();
        let answer = self.call(keys, "POST", "/v1/commands", bytes).await;
        (id, signed, answer)
    }

    pub async fn end(&self, name: &str, grant: &str) -> (String, Signed, Answer) {
        let id = format!("cm_{}", number());
        let body = Command {
            v: 1,
            id: id.clone(),
            command: CommandKind::GrantEnd,
            box_name: name.to_owned(),
            grant: Some(grant.to_owned()),
            request: None,
            decision: None,
            hold_ms: None,
            device: self.phone.id(),
            issued_at: self.now(),
            expires_at: self.now() + 60_000,
        };
        let signed = Signed::seal(&body, &self.phone.0).unwrap().signed().clone();
        let bytes = serde_json::to_vec(&signed).unwrap();
        let answer = self.call(&self.phone, "POST", "/v1/commands", bytes).await;
        (id, signed, answer)
    }

    // Boxes

    pub fn body(&self, name: &str) -> SyncBody {
        SyncBody {
            v: 1,
            box_name: name.to_owned(),
            time: self.now(),
            nonce: format!("{:032x}", number()),
            roster_version: 0,
            requests: vec![],
            resolutions: vec![],
            grants: vec![],
            audit: Audit::default(),
            commands: vec![],
            wait: None,
            scope: None,
        }
    }

    pub async fn send(&self, body: &SyncBody) -> Answer {
        self.send_as(body, &box_key(&body.box_name)).await
    }

    pub async fn send_as(&self, body: &SyncBody, key: &dyn Signer) -> Answer {
        let signed = Signed::seal(body, key).unwrap();
        let bytes = serde_json::to_vec(signed.signed()).unwrap();
        self.api
            .call("POST", "/v1/box/sync", &[], bytes)
            .await
            .unwrap()
    }

    /// Hands in what `fill` puts into an empty body.
    pub async fn sync(&self, name: &str, fill: impl FnOnce(&mut SyncBody)) -> Value {
        let mut body = self.body(name);
        fill(&mut body);
        self.send(&body).await.ok().unwrap()
    }

    pub fn request(&self, name: &str, tier: &str, lives_ms: i64) -> Verified<Request> {
        let n = number();
        let at = self.now();
        let body = json!({
            "v": 1, "id": format!("ar_{n}"), "kind": "grant", "box": name, "tier": tier,
            "title": "github-worker on acme/lib",
            "requester": { "role": "job", "job": "fix-123", "harness": "claude-code",
                           "parent_grant": "g_parent", "observed": null },
            "subject": { "grant": format!("g_{n}"), "profile": "github-worker",
                         "repos": ["acme/lib"], "mode": "user", "idle_ttl_ms": HOUR,
                         "max_ttl_ms": DAY },
            "prompt": { "severity": "high", "capabilities": [], "risk": [],
                        "explanation": { "what": "AGENT-WHAT", "why": "AGENT-WHY" } },
            "created_at": at, "expires_at": at + lives_ms, "nonce": "0".repeat(32),
            "roster_version": 1,
        });
        let body: Request = serde_json::from_value(body).unwrap();
        Signed::seal(&body, &box_key(name)).unwrap()
    }

    /// A request of a box that holds decisions for six seconds.
    pub fn holding(&self, name: &str, tier: &str, lives_ms: i64) -> Verified<Request> {
        let mut body = self.request(name, tier, lives_ms).into_body();
        body.hold_ms = Some(HOLD);
        Signed::seal(&body, &box_key(name)).unwrap()
    }

    /// Makes a request and hands it in.
    pub async fn asked(&self, name: &str, tier: &str) -> Verified<Request> {
        self.hand_in(self.request(name, tier, HOUR)).await
    }

    /// Makes a request of a box that holds decisions and hands it in.
    pub async fn asked_holding(&self, name: &str, tier: &str) -> Verified<Request> {
        self.hand_in(self.holding(name, tier, HOUR)).await
    }

    async fn hand_in(&self, request: Verified<Request>) -> Verified<Request> {
        let name = request.box_name.as_str();
        let answer = self
            .sync(name, |b| b.requests.push(request.signed().clone()))
            .await;
        assert_eq!(answer["acked"]["requests"], json!([request.id]));
        request
    }
}

pub fn resolution(id: &str, state: ResolutionState, by: DecidedBy, at: i64) -> Resolution {
    Resolution {
        request: id.to_owned(),
        state,
        decided_by: Some(by),
        device: None,
        at,
        note: None,
        refusal: None,
        signed: None,
        held: None,
        undone: None,
    }
}

/// A box holds `decision`, which counts `left_ms` from now.
pub fn held(world: &World, decision: &Verified<Decision>, left_ms: i64) -> Resolution {
    let at = world.now();
    Resolution {
        state: ResolutionState::Pending,
        decided_by: None,
        held: Some(Held {
            decision: decision.digest(),
            verb: decision.decision,
            device: decision.device.clone(),
            at,
            until: at + left_ms,
            note: decision.note.clone(),
        }),
        ..resolution(
            &decision.request,
            ResolutionState::Pending,
            DecidedBy::Device,
            at,
        )
    }
}

/// `decision` was taken back at its box.
pub fn undone(world: &World, decision: &Verified<Decision>) -> Resolution {
    let at = world.now();
    Resolution {
        held: None,
        undone: Some(Undone {
            decision: decision.digest(),
            device: decision.device.clone(),
            at,
        }),
        ..held(world, decision, 0)
    }
}

/// `decision` counts at its box.
pub fn counted(world: &World, decision: &Verified<Decision>) -> Resolution {
    let state = match decision.decision {
        Verb::Approve => ResolutionState::Approved,
        Verb::Deny => ResolutionState::Denied,
    };
    Resolution {
        device: Some(decision.device.clone()),
        note: decision.note.clone(),
        ..resolution(&decision.request, state, DecidedBy::Device, world.now())
    }
}

pub fn refusal(id: &str, at: i64, device: &str) -> Resolution {
    Resolution {
        request: id.to_owned(),
        state: ResolutionState::Pending,
        decided_by: None,
        device: None,
        at,
        note: None,
        refusal: Some(RefusalReport {
            code: "constraints".to_owned(),
            message: "too short".to_owned(),
            at,
            device: Some(device.to_owned()),
        }),
        signed: None,
        held: None,
        undone: None,
    }
}

pub fn result(id: &str, state: CommandState, at: i64) -> CommandResult {
    CommandResult {
        id: id.to_owned(),
        state,
        at,
        message: None,
    }
}

pub fn wait(id: &str, seconds: u32) -> Wait {
    Wait {
        request: id.to_owned(),
        seconds,
        holding: None,
    }
}

pub fn grant(id: &str, tier: &str, state: &str, job: &str) -> Value {
    json!({ "id": id, "state": state, "tier": tier, "title": "github-worker on acme/app",
            "job": job, "profile": "github-worker", "requester": "orchestrator",
            "repos": ["acme/app"], "explanation": null, "summary": "a grant", "mode": "user",
            "created_at": 1,
            "capabilities": [{ "capability": "github:acme/app#contents=read", "verdict": "auto",
                               "labels": [], "access": "read", "severity": "normal",
                               "text": "Read the code in acme/app" }] })
}

/// An audit log that hands out chained records.
#[derive(Default)]
pub struct Log {
    seq: i64,
    hash: String,
}

impl Log {
    pub fn add(&mut self, at: i64, action: &str, subject: &str, data: &Value) -> AuditRecord {
        self.seq += 1;
        let prev = std::mem::take(&mut self.hash);
        self.hash = digest(format!("{prev}{}{action}{subject}{data}", self.seq).as_bytes());
        AuditRecord {
            seq: self.seq,
            at,
            plugin: "kernel".to_owned(),
            action: action.to_owned(),
            subject: subject.to_owned(),
            data: JsonText::new(data.to_string()).unwrap(),
            prev_hash: prev,
            hash: self.hash.clone(),
        }
    }
}

pub fn code(answer: &Answer) -> &str {
    answer.body["error"]["code"].as_str().unwrap_or("none")
}
