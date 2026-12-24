//! The made-up boxes of `cy-hub dev box`: their state and the rules a real box follows.

use std::collections::BTreeMap;

use cylinder_approval::partial;
use cylinder_approval::soft::ed25519_from_seed;
use cylinder_approval::sync::{
    Audit, AuditRecord, CommandResult, CommandState, DecidedBy, Held as HeldAnswer, RefusalReport,
    Resolution, ResolutionState, SyncAnswer, SyncBody, Undone, Wait,
};
use cylinder_approval::{
    AcceptedCommand, AcceptedDecision, Body as _, CommandContext, CommandKind, Decision,
    DecisionContext, Explanation, JsonText, Kind, OWNER_DEVICE, Observed, ObservedVia, Prompt,
    PublicKey, Refusal, Request, Requester, Role, Roster, Scope, Severity, Signed, SignedBy,
    Signer, Subject, Tier, Verb, Verified, accept_roster, b64_decode, check_command,
    check_decision, check_decision_command, digest, validate_command,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::box_::Ask;
use super::scenarios::{self, Scenario};
use super::{DevResult, hex, now, text};

const HOUR_MS: i64 = 3_600_000;
/// The longest life of a grant for one run, as `[grants] once_ttl` by default.
const ONCE_TTL_MS: i64 = HOUR_MS;
/// Audit records per call, as in the design.
const BATCH: usize = 500;

/// What a sync did, as lines for people.
type Lines = Vec<String>;

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct World {
    pub(super) hub: String,
    pub(super) owner: String,
    pub(super) roster: Signed,
    pub(super) boxes: BTreeMap<String, BoxState>,
    /// How long the boxes hold a device's decision; 0 for boxes that do not.
    #[serde(default = "hold_default")]
    pub(super) hold_ms: i64,
}

/// How long a box holds a decision, as `[grants] hold` by default.
pub(super) const HOLD_MS: i64 = 6000;

fn hold_default() -> i64 {
    HOLD_MS
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct BoxState {
    pub(super) key: String,
    pub(super) audit_seq: i64,
    pub(super) audit_hash: String,
    pub(super) acked: i64,
    pub(super) unsent: Vec<AuditRecord>,
    pub(super) requests: BTreeMap<String, Asked>,
    pub(super) grants: BTreeMap<String, Held>,
    pub(super) commands: BTreeMap<String, Done>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Asked {
    pub(super) signed: Signed,
    pub(super) grant: String,
    pub(super) sent: bool,
    pub(super) resolution: Option<Resolution>,
    pub(super) resolution_sent: bool,
    /// The decision that is held; `resolution.held` says until when.
    #[serde(default)]
    pub(super) answer: Option<Signed>,
    /// Digests of decisions that were taken back.
    #[serde(default)]
    pub(super) taken_back: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Held {
    pub(super) body: Value,
    pub(super) sent: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Done {
    pub(super) result: CommandResult,
    pub(super) sent: bool,
}

pub(super) type Key = Box<dyn Signer + Send + Sync>;

pub(super) fn key(seed: &str) -> DevResult<Key> {
    let seed: [u8; 32] = b64_decode(seed)
        .map_err(text)?
        .try_into()
        .map_err(|_| "a stored key has the wrong length".to_owned())?;
    Ok(Box::new(ed25519_from_seed(&seed)))
}

impl Asked {
    fn new(signed: Signed, grant: String) -> Self {
        Self {
            signed,
            grant,
            sent: false,
            resolution: None,
            resolution_sent: false,
            answer: None,
            taken_back: Vec::new(),
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.resolution
            .as_ref()
            .is_none_or(|r| r.state == ResolutionState::Pending)
    }

    /// Until when the answer is held, if one is.
    fn held_until(&self) -> Option<i64> {
        let held = self.resolution.as_ref()?.held.as_ref()?;
        self.answer.as_ref().map(|_| held.until)
    }

    /// The held decision, which was checked when it was taken.
    fn held(&self) -> Option<Verified<Decision>> {
        let signed = self.answer.as_ref()?;
        signed.open(&PublicKey::parse(&signed.key).ok()?).ok()
    }

    /// Says that the request waits, and why it is worth saying.
    fn waits(&mut self, id: &str, at: i64, held: Option<HeldAnswer>, undone: Option<Undone>) {
        self.resolve(Resolution {
            request: id.to_owned(),
            state: ResolutionState::Pending,
            decided_by: None,
            device: None,
            at,
            note: None,
            refusal: None,
            signed: None,
            held,
            undone,
        });
    }

    pub(super) fn resolve(&mut self, resolution: Resolution) {
        self.resolution = Some(resolution);
        self.resolution_sent = false;
    }

    pub(super) fn open(&self, key: &PublicKey) -> DevResult<Verified<Request>> {
        self.signed.open(key).map_err(text)
    }
}

impl World {
    pub(super) fn roster(&self) -> DevResult<Verified<Roster>> {
        let owner = key(&self.owner)?.public_key();
        accept_roster(&self.roster, &owner, None).map_err(text)
    }

    pub(super) fn state(&mut self, name: &str) -> DevResult<&mut BoxState> {
        self.boxes
            .get_mut(name)
            .ok_or_else(|| format!("no box `{name}` here"))
    }

    /// The box that has the active grant `id`.
    pub(super) fn box_of(&self, id: &str) -> DevResult<String> {
        self.boxes
            .iter()
            .find(|(_, held)| held.grant_text(id, "state") == "active")
            .map(|(name, _)| name.clone())
            .ok_or_else(|| format!("no active grant `{id}` here"))
    }

    /// What `cy approve` and `cy deny` sign on the owner's Mac.
    pub(super) fn owner_decision(&self, name: &str, id: &str, state: &str) -> DevResult<Signed> {
        let held = self.boxes.get(name).ok_or("no such box here")?;
        let asked = held.requests.get(id).ok_or("no such request")?;
        let request = asked.open(&key(&held.key)?.public_key())?;
        let body = Decision {
            v: 1,
            request: request.id.clone(),
            request_digest: request.digest(),
            box_name: name.to_owned(),
            decision: if state == "denied" {
                Verb::Deny
            } else {
                Verb::Approve
            },
            device: OWNER_DEVICE.to_owned(),
            decided_at: now(),
            constraints: None,
            note: None,
        };
        let signed = Signed::seal(&body, &*key(&self.owner)?).map_err(text)?;
        Ok(signed.signed().clone())
    }

    /// Signs the next roster after `change`.
    pub(super) fn next_roster(&mut self, change: impl FnOnce(&mut Roster)) -> DevResult<Signed> {
        let mut roster = self.roster()?.into_body();
        change(&mut roster);
        roster.version += 1;
        roster.issued_at = now();
        let signed = Signed::seal(&roster, &*key(&self.owner)?).map_err(text)?;
        self.roster = signed.signed().clone();
        Ok(self.roster.clone())
    }
}

impl BoxState {
    pub(super) fn audit(&mut self, at: i64, action: &str, subject: &str, data: &Value) {
        // The text of a `Value` is always JSON.
        let Ok(text) = JsonText::new(data.to_string()) else {
            return;
        };
        let seq = self.audit_seq + 1;
        let prev = self.audit_hash.clone();
        let hash = digest(format!("{prev}\n{seq}\n{at}\n{action}\n{subject}\n{data}").as_bytes());
        self.audit_seq = seq;
        hash.trim_start_matches("sha256:")
            .clone_into(&mut self.audit_hash);
        self.unsent.push(AuditRecord {
            seq,
            at,
            plugin: "cylinder".to_owned(),
            action: action.to_owned(),
            subject: subject.to_owned(),
            data: text,
            prev_hash: prev,
            hash: self.audit_hash.clone(),
        });
    }

    pub(super) fn hold(&mut self, body: Value) {
        if let Some(id) = body.get("id").and_then(Value::as_str).map(str::to_owned) {
            self.grants.insert(id, Held { body, sent: false });
        }
    }

    pub(super) fn change(&mut self, grant: &str, fields: &Value) {
        if let Some(held) = self.grants.get_mut(grant)
            && let (Some(body), Some(fields)) = (held.body.as_object_mut(), fields.as_object())
        {
            body.extend(fields.clone());
            held.sent = false;
        }
    }

    pub(super) fn grant_text(&self, grant: &str, key: &str) -> String {
        self.grants
            .get(grant)
            .and_then(|g| g.body.get(key)?.as_str())
            .unwrap_or_default()
            .to_owned()
    }

    /// The data every grant record carries.
    pub(super) fn about(&self, grant: &str, more: &Value) -> Value {
        let mut data = json!({
            "subject": self.grant_text(grant, "job"), "profile": self.grant_text(grant, "profile"),
            "requester": self.grant_text(grant, "requester"),
            "verdict": self.grant_text(grant, "tier"), "summary": self.grant_text(grant, "summary"),
        });
        if let (Some(data), Some(more)) = (data.as_object_mut(), more.as_object()) {
            data.extend(more.clone());
        }
        data
    }

    pub(super) fn record(&mut self, at: i64, action: &str, grant: &str, more: &Value) {
        let data = self.about(grant, more);
        self.audit(at, action, grant, &data);
    }

    /// Approves and issues a grant. What a job asked for is for one run unless `more` says so.
    pub(super) fn issue(
        &mut self,
        grant: &str,
        at: i64,
        by: &str,
        device: Option<&str>,
        more: &Value,
    ) {
        let max = more.get("max_ttl_ms").and_then(Value::as_i64);
        let idle = 24 * HOUR_MS;
        let max = max.unwrap_or_else(|| {
            self.grants
                .get(grant)
                .and_then(|g| g.body.get("max_ttl_ms")?.as_i64())
                .unwrap_or(7 * idle)
        });
        let from_job = !self.grant_text(grant, "parent_grant").is_empty();
        let scope = from_job.then(|| {
            let named = more.get("scope").and_then(Value::as_str);
            if named == Some(Scope::Job.as_str()) {
                Scope::Job
            } else {
                Scope::Once
            }
        });
        let max = if scope == Some(Scope::Once) {
            max.min(ONCE_TTL_MS)
        } else {
            max
        };
        self.change(
            grant,
            &json!({
                "state": "active", "decided_by": by, "device": device, "decided_at": at,
                "issued_at": at,
                "last_used_at": at, "idle_expires_at": at + idle.min(max),
                "max_expires_at": at + max, "scope": scope,
            }),
        );
        let mut data = json!({ "decided_by": by, "device": device });
        if let (Some(data), Some(more)) = (data.as_object_mut(), more.as_object()) {
            data.extend(more.clone());
        }
        data["scope"] = json!(scope);
        self.record(at, "grant.approved", grant, &data);
        self.record(
            at,
            "grant.issued",
            grant,
            &json!({ "max_expires_at": at + max }),
        );
    }

    /// Leaves `grant` only what was `allowed`, as `cy` does, and tells `more` what was refused.
    fn leave_out(&mut self, grant: &str, allowed: &[String], more: &mut Value) {
        let Some(body) = self.grants.get(grant).map(|g| g.body.clone()) else {
            return;
        };
        let name = |c: &Value| c["capability"].as_str().unwrap_or_default().to_owned();
        let asked = body["capabilities"].as_array().cloned().unwrap_or_default();
        let (left, refused): (Vec<Value>, Vec<Value>) =
            asked.into_iter().partition(|c| allowed.contains(&name(c)));
        if refused.is_empty() {
            return;
        }
        more["refused"] = refused.iter().map(name).collect();
        let github = refused.iter().any(|c| name(c).starts_with("github:"));
        let mut repos = body["repos"].as_array().cloned().unwrap_or_default();
        if github {
            repos.retain(|r| {
                let of_repo = format!("github:{}#", r.as_str().unwrap_or_default());
                left.iter().any(|c| name(c).starts_with(&of_repo))
            });
        }
        let identity = if github {
            json!("app-bot")
        } else {
            body["mode"].clone()
        };
        self.change(
            grant,
            &json!({ "capabilities": left, "refused": refused, "repos": repos, "mode": identity }),
        );
    }

    /// Ends a grant and every grant made from it. Returns whether it was live.
    pub(super) fn end(&mut self, grant: &str, at: i64, more: &Value) -> bool {
        if self.grant_text(grant, "state") != "active" {
            return false;
        }
        self.change(grant, &json!({ "state": "ended" }));
        self.record(at, "grant.ended", grant, more);
        let children: Vec<String> = self
            .grants
            .iter()
            .filter(|(_, g)| g.body["parent_grant"] == grant)
            .map(|(id, _)| id.clone())
            .collect();
        for child in children {
            self.end(&child, at, &json!({ "reason": "its parent grant ended" }));
        }
        true
    }

    /// The box's own clock: requests and grants whose time is over.
    pub(super) fn sweep(&mut self, key: &PublicKey, now: i64) -> DevResult<()> {
        let mut over = Vec::new();
        for (id, asked) in &self.requests {
            // A request with a held answer was answered in time.
            if asked.pending() && asked.answer.is_none() && asked.open(key)?.expires_at <= now {
                over.push((id.clone(), asked.grant.clone()));
            }
        }
        for (id, grant) in over {
            self.close(&id, &grant, "expired", "system", now)?;
        }
        let ended: Vec<String> = self
            .grants
            .iter()
            .filter(|(_, g)| {
                g.body["state"] == "active"
                    && ["idle_expires_at", "max_expires_at"]
                        .iter()
                        .any(|k| g.body[*k].as_i64().is_some_and(|at| at <= now))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for grant in ended {
            self.change(&grant, &json!({ "state": "expired" }));
            self.record(
                now,
                "grant.expired",
                &grant,
                &json!({ "decided_by": "system" }),
            );
        }
        Ok(())
    }

    /// Reports a decision the box does not take; the request stays pending.
    pub(super) fn refuse(
        &mut self,
        id: &str,
        code: String,
        message: &str,
        device: Option<String>,
        at: i64,
    ) {
        let Some(asked) = self.requests.get_mut(id) else {
            return;
        };
        let grant = asked.grant.clone();
        asked.answer = None;
        let more = json!({ "request": id, "grant": grant, "device": device, "message": message });
        asked.resolve(Resolution {
            request: id.to_owned(),
            state: ResolutionState::Pending,
            decided_by: None,
            device: None,
            at,
            note: None,
            refusal: Some(RefusalReport {
                code,
                message: message.to_owned(),
                at,
                device,
            }),
            signed: None,
            held: None,
            undone: None,
        });
        self.record(at, "approval.refused", &grant, &more);
    }

    /// Settles a request at the box, without a device.
    pub(super) fn close(
        &mut self,
        id: &str,
        grant: &str,
        state: &str,
        by: &str,
        at: i64,
    ) -> DevResult<()> {
        let decided_by: DecidedBy = serde_json::from_value(json!(by)).map_err(text)?;
        let to: ResolutionState = serde_json::from_value(json!(state)).map_err(text)?;
        match to {
            ResolutionState::Approved => self.issue(grant, at, by, None, &json!({ "request": id })),
            ResolutionState::Denied => {
                self.change(grant, &json!({ "state": "denied", "decided_by": by }));
                let more = json!({ "decided_by": by, "request": id });
                self.record(at, "grant.denied", grant, &more);
            }
            ResolutionState::Withdrawn => {
                self.change(grant, &json!({ "state": "ended", "decided_by": by }));
                let more = json!({ "decided_by": by, "request": id, "reason": "withdrawn" });
                self.record(at, "grant.ended", grant, &more);
            }
            ResolutionState::Expired => {
                self.change(grant, &json!({ "state": "expired", "decided_by": by }));
                let more = json!({ "decided_by": by, "request": id, "pending": true });
                self.record(at, "grant.expired", grant, &more);
            }
            ResolutionState::Pending => return Err("not a way to settle a request".to_owned()),
        }
        if let Some(asked) = self.requests.get_mut(id) {
            asked.answer = None;
            asked.resolve(Resolution {
                request: id.to_owned(),
                state: to,
                decided_by: Some(decided_by),
                device: None,
                at,
                note: None,
                refusal: None,
                signed: None,
                held: None,
                undone: None,
            });
        }
        Ok(())
    }
}

/// A grant as `GET /v1/grants` lists it.
pub(super) fn grant_body(name: &str, scenario: &Scenario, id: &str, job: &str, at: i64) -> Value {
    json!({
        "id": id, "state": "pending", "tier": scenario.tier, "title": scenario.title(),
        "explanation": scenario.explanation(),
        "summary": format!("grant for `{job}` on box `{name}` (user mode): {}", scenario.title()),
        "job": job, "profile": scenario.profile, "repos": scenario.repos, "mode": "user",
        "harness": scenario.harness,
        "requester": if scenario.job_asks { "job" } else { "orchestrator" },
        "parent_grant": null, "children": [], "scope": null, "command": null,
        "decided_by": null, "decided_at": null, "device": null, "refused": [],
        "capabilities": scenario.capabilities(), "created_at": at, "issued_at": null,
        "last_used_at": null, "idle_expires_at": null, "max_expires_at": null,
        "max_ttl_ms": scenario.max_ttl_h * HOUR_MS,
    })
}

pub(super) fn automatic(i: u32) -> &'static Scenario {
    let name = if i.is_multiple_of(3) {
        "app-read"
    } else {
        "app-work"
    };
    scenarios::find(name).unwrap_or(&scenarios::ALL[0])
}

/// An automatic grant. Every second one says why, which an `auto` grant does not have to.
pub(super) fn auto_grant(state: &mut BoxState, name: &str, scenario: &Scenario, id: &str, at: i64) {
    let mut body = grant_body(name, scenario, id, scenario.job, at);
    if id.bytes().last().is_some_and(|b| b % 2 == 0) {
        body["explanation"] = Value::Null;
    }
    state.hold(body);
    state.issue(id, at, "policy", None, &json!({}));
}

pub(super) fn subject(scenario: &Scenario, grant: &str) -> Subject {
    Subject {
        grant: grant.to_owned(),
        profile: Some(scenario.profile.to_owned()),
        repos: scenario.repos.iter().map(|r| (*r).to_owned()).collect(),
        mode: "user".to_owned(),
        idle_ttl_ms: 24 * HOUR_MS,
        max_ttl_ms: scenario.max_ttl_h * HOUR_MS,
        command: None,
        scopes: None,
        once_ttl_ms: None,
        partial: partial::offer(
            &scenario
                .capabilities()
                .into_iter()
                .map(|c| c.capability)
                .collect::<Vec<_>>(),
            &[],
        ),
    }
}

pub(super) fn prompt(scenario: &Scenario, explanation: Explanation) -> Prompt {
    let capabilities = scenario.capabilities();
    let severity = capabilities.iter().map(|c| c.severity).max();
    Prompt {
        severity: severity.unwrap_or(Severity::Normal),
        capabilities,
        risk: scenario.risk(),
        explanation,
    }
}

/// The active grant of a job that is about to ask for more.
fn first_grant(
    state: &mut BoxState,
    name: &str,
    scenario: &Scenario,
    job: &str,
    at: i64,
) -> DevResult<String> {
    let id = format!("g_{}", hex(4)?);
    let first = scenarios::find("app-work").ok_or("no parent scenario")?;
    let mut body = grant_body(name, first, &id, job, at);
    body["harness"] = json!(scenario.harness);
    state.hold(body);
    state.issue(&id, at, "policy", None, &json!({}));
    Ok(id)
}

/// The subject of a request. `left` is what remains of the grant of the job that asks, if one does.
fn asked_subject(
    scenario: &Scenario,
    grant: &str,
    ask: &Ask,
    left: Option<i64>,
) -> DevResult<Subject> {
    let mut subject = subject(scenario, grant);
    if let Some(left) = left {
        subject.max_ttl_ms = subject.max_ttl_ms.min(left);
        let scopes = [Scope::Once, Scope::Job].map(|s| s.as_str().to_owned());
        subject.scopes = Some(scopes.to_vec());
        subject.once_ttl_ms = Some(ONCE_TTL_MS);
    }
    if !ask.command.is_empty() {
        if left.is_none() {
            return Err("only a request from a job names a command; add `--parent`".to_owned());
        }
        validate_command(&ask.command).map_err(text)?;
        subject.command = Some(ask.command.clone());
    }
    Ok(subject)
}

pub(super) fn make_request(world: &mut World, name: &str, ask: &Ask, at: i64) -> DevResult<String> {
    let scenario = scenarios::find(&ask.scenario)
        .ok_or_else(|| format!("no scenario `{}`; see `dev box scenarios`", ask.scenario))?;
    if scenario.tier == "auto" && ask.tier.is_none() {
        return Err("an automatic grant asks nobody; use `dev box grant`".to_owned());
    }
    let tier = ask.tier.as_deref().unwrap_or(scenario.tier);
    let tier: Tier = serde_json::from_value(json!(tier)).map_err(text)?;
    let version = world.roster()?.version;
    let hold_ms = (world.hold_ms > 0).then_some(world.hold_ms);
    let state = world.state(name)?;
    let own_job;
    let job = if let Some(parent) = &ask.parent {
        own_job = state.grant_text(parent, "job");
        &own_job
    } else {
        ask.job.as_deref().unwrap_or(scenario.job)
    };
    let grant = format!("g_{}", hex(4)?);
    let parent = if ask.parent.is_some() {
        ask.parent.clone()
    } else if scenario.job_asks {
        Some(first_grant(state, name, scenario, job, at - 600_000)?)
    } else {
        None
    };
    let ends = parent
        .as_ref()
        .map(|id| state.grants[id].body["max_expires_at"].as_i64());
    let subject = asked_subject(scenario, &grant, ask, ends.map(|e| e.unwrap_or(at) - at))?;
    let mut explanation = scenario.explanation();
    if let Some(what) = &ask.what {
        explanation.what.clone_from(what);
    }
    if let Some(why) = &ask.why {
        explanation.why.clone_from(why);
    }
    let enforced = world.roster()?.box_named(name).is_some_and(|b| b.enforced);
    let requester = Requester {
        role: if parent.is_some() {
            Role::Job
        } else {
            Role::Orchestrator
        },
        job: Some(job.to_owned()),
        harness: Some(scenario.harness.to_owned()),
        parent_grant: parent.clone(),
        // What an enforced box sees of its caller; a Mac sees nothing it trusts.
        observed: enforced.then(|| Observed {
            uid: 1001,
            user: if parent.is_some() {
                "worker"
            } else {
                "orchestrator"
            }
            .to_owned(),
            via: if parent.is_some() {
                ObservedVia::Lease
            } else {
                ObservedVia::Orchestrator
            },
        }),
    };
    let request = Request {
        v: 1,
        id: format!("ar_{}", hex(10)?),
        kind: Kind::Grant,
        box_name: name.to_owned(),
        tier,
        title: scenario.title(),
        requester,
        subject,
        prompt: prompt(scenario, explanation.clone()),
        created_at: at,
        expires_at: at + ask.seconds * 1000,
        nonce: hex(16)?,
        roster_version: version,
        hold_ms,
    };
    let state = world.state(name)?;
    let signed = Signed::seal(&request, &*key(&state.key)?).map_err(text)?;
    let mut body = grant_body(name, scenario, &grant, job, at);
    body["tier"] = json!(tier);
    body["parent_grant"] = json!(parent);
    body["explanation"] = json!(explanation);
    body["command"] = json!(request.subject.command);
    body["max_ttl_ms"] = json!(request.subject.max_ttl_ms);
    state.hold(body);
    let more = json!({ "request": request.id });
    state.record(at, "grant.pending", &grant, &more);
    state.requests.insert(
        request.id.clone(),
        Asked::new(signed.signed().clone(), grant),
    );
    Ok(request.id.clone())
}

/// A grant that could not be issued.
fn failed_grant(state: &mut BoxState, name: &str, scenario: &Scenario, at: i64) -> DevResult<()> {
    let failed = format!("g_{}", hex(4)?);
    state.hold(grant_body(name, scenario, &failed, "nightly", at));
    state.change(
        &failed,
        &json!({ "state": "failed", "decided_by": "policy" }),
    );
    let more = json!({ "code": "github.unreachable", "error": "GitHub did not answer in time" });
    state.record(at, "grant.failed", &failed, &more);
    Ok(())
}

/// Five days of history: routine work every few hours, one orchestrator's approval a day, and one of each
/// thing the owner should notice.
pub(super) fn fill(world: &mut World, name: &str, at: i64) -> DevResult<()> {
    let state = world.state(name)?;
    let mut serial = 0;
    let mut id = || -> DevResult<String> {
        serial += 1;
        Ok(format!("g_{}{serial:02x}", hex(3)?))
    };
    for hour in (3..120).rev().step_by(4) {
        let start = at - hour * HOUR_MS;
        for i in 0..3 {
            let grant = id()?;
            auto_grant(
                state,
                name,
                automatic(i),
                &grant,
                start + i64::from(i) * 60_000,
            );
            for mint in 1..=4 {
                state.audit(
                    start + mint * 600_000,
                    "lease.minted",
                    &grant,
                    &json!({ "owner": "acme", "token_type": "user" }),
                );
            }
            state.end(
                &grant,
                start + 3 * HOUR_MS,
                &json!({ "reason": "cy run finished" }),
            );
        }
        if hour % 24 == 3 {
            let scenario = scenarios::find("issues").ok_or("no scenario")?;
            let grant = id()?;
            state.hold(grant_body(name, scenario, &grant, scenario.job, start));
            state.record(start, "grant.pending", &grant, &json!({}));
            let why = json!({ "reason": "part of the planned release" });
            state.issue(&grant, start + 240_000, "orchestrator", None, &why);
            state.end(&grant, start + 2 * HOUR_MS, &json!({ "reason": "done" }));
        }
    }
    let scenario = |name| scenarios::find(name).ok_or("no scenario");
    let denied = id()?;
    let start = at - 50 * HOUR_MS;
    state.hold(grant_body(
        name,
        scenario("cluster-admin")?,
        &denied,
        "ops-3",
        start,
    ));
    state.change(
        &denied,
        &json!({ "state": "denied", "decided_by": "policy" }),
    );
    let more = json!({ "decided_by": "policy", "reason": "jobs may not administer clusters" });
    state.record(start, "grant.denied", &denied, &more);
    failed_grant(state, name, scenario("app-work")?, at - 27 * HOUR_MS)?;
    state.audit(
        at - 5 * HOUR_MS,
        "approval.waiting",
        "acme/app",
        &json!({ "kind": "policy.accept", "what": "the policy of acme/app",
                 "where": format!("run `cy policy accept` at a terminal on {name}") }),
    );
    let two = [
        ("workflow", "local-presence", 170),
        ("issues", "orchestrator", 95),
    ];
    for (scenario_name, by, minutes) in two {
        let grant = id()?;
        let start = at - minutes * 60_000;
        let scenario = scenario(scenario_name)?;
        state.hold(grant_body(name, scenario, &grant, scenario.job, start));
        state.record(start, "grant.pending", &grant, &json!({}));
        state.issue(&grant, start + 90_000, by, None, &json!({}));
    }
    for i in 0..4 {
        let grant = id()?;
        auto_grant(
            state,
            name,
            automatic(i),
            &grant,
            at - i64::from(4 - i) * 600_000,
        );
    }
    Ok(())
}

pub(super) fn build(
    world: &mut World,
    name: &str,
    wait: Option<(&str, u32)>,
    lines: &mut Lines,
) -> DevResult<(String, SyncBody, Signed)> {
    let roster = world.roster()?;
    let hub = world.hub.clone();
    let state = world.state(name)?;
    let key = key(&state.key)?;
    settle(state, name, &roster, &key.public_key(), lines)?;
    state.sweep(&key.public_key(), now())?;
    // The hub answers for a take-back while an answer is held, and not later than it counts.
    let held = wait.and_then(|(id, _)| {
        let asked = state.requests.get(id)?;
        Some((asked.held()?.digest(), asked.held_until()? - now()))
    });
    let body = SyncBody {
        v: 1,
        box_name: name.to_owned(),
        time: now(),
        nonce: hex(16)?,
        roster_version: roster.version,
        requests: state
            .requests
            .values()
            .filter(|r| !r.sent)
            .map(|r| r.signed.clone())
            .collect(),
        resolutions: state
            .requests
            .values()
            .filter(|r| !r.resolution_sent)
            .filter_map(|r| r.resolution.clone())
            .collect(),
        grants: state
            .grants
            .values()
            .filter(|g| !g.sent)
            .map(|g| g.body.clone())
            .collect(),
        audit: Audit {
            after: state.acked,
            records: state.unsent.iter().take(BATCH).cloned().collect(),
        },
        commands: state
            .commands
            .values()
            .filter(|c| !c.sent)
            .map(|c| c.result.clone())
            .collect(),
        wait: wait.map(|(request, seconds)| Wait {
            request: request.to_owned(),
            seconds: held
                .as_ref()
                .and_then(|(_, left)| u32::try_from(left / 1000 + 1).ok())
                .map_or(seconds, |left| left.min(seconds)),
            holding: held.map(|(digest, _)| digest),
        }),
        scope: None,
    };
    let signed = Signed::seal(&body, &*key).map_err(text)?;
    Ok((hub, body, signed.signed().clone()))
}

/// Takes the hub's answer: the roster first, then decisions, then commands. Returns whether
/// there is something new to report.
pub(super) fn take(
    world: &mut World,
    name: &str,
    sent: &SyncBody,
    answer: &SyncAnswer,
    refuse: bool,
    lines: &mut Lines,
) -> DevResult<bool> {
    let owner = key(&world.owner)?.public_key();
    if let Some(offered) = &answer.roster {
        let held = world.roster()?.version;
        match accept_roster(offered, &owner, Some(held)) {
            Ok(_) => world.roster = offered.clone(),
            Err(Refusal::Stale { .. }) => {}
            Err(e) => lines.push(format!("{name}: refused a roster: {e}")),
        }
    }
    let roster = world.roster()?;
    let state = world.state(name)?;
    let own = key(&state.key)?.public_key();

    for refused in &answer.refused {
        lines.push(format!(
            "{name}: the hub did not take {}: {}",
            refused
                .request
                .as_ref()
                .or(refused.grant.as_ref())
                .map_or("something", String::as_str),
            refused.message
        ));
        // Without a time to try again the same request would only be refused again.
        if refused.retry_after_ms.is_none()
            && let Some(asked) = refused
                .request
                .as_ref()
                .and_then(|id| state.requests.get_mut(id))
        {
            asked.sent = true;
        }
    }
    for id in &answer.acked.requests {
        if let Some(asked) = state.requests.get_mut(id) {
            asked.sent = true;
        }
    }
    for resolution in &sent.resolutions {
        if let Some(asked) = state.requests.get_mut(&resolution.request)
            && asked.resolution.as_ref() == Some(resolution)
        {
            asked.resolution_sent = true;
        }
    }
    for body in &sent.grants {
        let id = body["id"].as_str().unwrap_or_default();
        if let Some(held) = state.grants.get_mut(id)
            && held.body == *body
        {
            held.sent = true;
        }
    }
    for id in &answer.acked.commands {
        if let Some(done) = state.commands.get_mut(id) {
            done.sent = true;
        }
    }
    state.acked = answer.acked.audit_seq;
    state.unsent.retain(|r| r.seq > answer.acked.audit_seq);

    let mut news = !state.unsent.is_empty();
    for delivery in &answer.decisions {
        if let Some(line) = apply(state, name, &roster, &own, &delivery.signed, refuse)? {
            news = true;
            lines.push(line);
        }
    }
    for signed in &answer.commands {
        news = true;
        if let Some(line) = obey(state, name, &roster, &own, signed) {
            lines.push(line);
        }
    }
    Ok(news)
}

/// Checks one decision as a real box does, and applies it or holds it. `None` for one that is held
/// already.
fn apply(
    state: &mut BoxState,
    name: &str,
    roster: &Verified<Roster>,
    own: &PublicKey,
    signed: &Signed,
    refuse: bool,
) -> DevResult<Option<String>> {
    let at = now();
    // Only to find the stored request; the check below reads the verified body.
    let named: Value = signed
        .body_bytes()
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let id = named["request"].as_str().unwrap_or_default().to_owned();
    let Some(asked) = state.requests.get_mut(&id) else {
        return Ok(Some(format!("{name}: a decision for an unknown request")));
    };
    if asked.answer.as_ref() == Some(signed) {
        return Ok(None);
    }
    if asked.taken_back.contains(&body_digest(signed)) {
        asked.resolution_sent = false;
        return Ok(Some(format!("{name}: that answer to {id} was taken back")));
    }
    let request = asked.open(own)?;
    let held = asked.held();
    let new: Option<Decision> = signed
        .body_bytes()
        .ok()
        .and_then(|b| Decision::parse(&b).ok());
    let follows = held
        .as_ref()
        .zip(new)
        .is_some_and(|(held, new)| new.follows(held));
    let checked = check_decision(
        signed,
        &DecisionContext {
            box_name: name,
            roster,
            request: &request,
            pending: asked.pending() && (held.is_none() || follows),
            // Answered in time: the deadline does not cut a note off.
            now: if follows {
                at.min(request.expires_at - 1)
            } else {
                at
            },
        },
    );
    let accepted = match checked {
        Err(Refusal::Decided) => {
            asked.resolution_sent = false;
            return Ok(Some(format!("{name}: {id} was decided before")));
        }
        Ok(accepted) if !refuse => accepted,
        other => {
            let (code, message) = match other {
                Err(e) => (e.code().to_owned(), e.to_string()),
                Ok(_) => (
                    "test".to_owned(),
                    "refused for testing (--refuse)".to_owned(),
                ),
            };
            let device = named["device"].as_str().map(str::to_owned);
            state.refuse(&id, code, &message, device, at);
            return Ok(Some(format!(
                "{name}: refused a decision for {id}: {message}"
            )));
        }
    };
    let (SignedBy::Device { id: device, .. }, Some(ms)) = (&accepted.by, request.hold_ms) else {
        return Ok(Some(count(state, name, &id, signed, &accepted, at)));
    };
    let decision = &accepted.decision;
    let held = HeldAnswer {
        decision: decision.digest(),
        verb: decision.decision,
        device: device.clone(),
        at,
        until: at + ms,
        note: decision.note.clone(),
    };
    asked.answer = Some(signed.clone());
    asked.waits(&id, at, Some(held), None);
    let grant = asked.grant.clone();
    let more = json!({ "request": id, "grant": grant, "device": device, "decision": signed });
    state.record(at, "approval.held", &grant, &more);
    let what = json!(decision.decision);
    let what = what.as_str().unwrap_or_default();
    Ok(Some(format!("{name}: {id}: holding `{what}` for {ms} ms")))
}

fn body_digest(signed: &Signed) -> String {
    digest(&signed.body_bytes().unwrap_or_default())
}

/// Applies the held answers whose time is over, after checking them once more against the roster
/// of now.
fn settle(
    state: &mut BoxState,
    name: &str,
    roster: &Verified<Roster>,
    own: &PublicKey,
    lines: &mut Lines,
) -> DevResult<()> {
    let at = now();
    let over: Vec<(String, Signed)> = state
        .requests
        .iter()
        .filter(|(_, asked)| asked.held_until().is_some_and(|until| until <= at))
        .filter_map(|(id, asked)| Some((id.clone(), asked.answer.clone()?)))
        .collect();
    for (id, signed) in over {
        let request = state.requests[&id].open(own)?;
        let context = DecisionContext {
            box_name: name,
            roster,
            request: &request,
            pending: true,
            now: at.min(request.expires_at - 1),
        };
        match check_decision(&signed, &context) {
            Ok(accepted) => lines.push(count(state, name, &id, &signed, &accepted, at)),
            Err(e) => {
                state.refuse(&id, e.code().to_owned(), &e.to_string(), None, at);
                lines.push(format!("{name}: refused a decision for {id}: {e}"));
            }
        }
    }
    Ok(())
}

/// Applies a decision for the request `id`.
fn count(
    state: &mut BoxState,
    name: &str,
    id: &str,
    signed: &Signed,
    accepted: &AcceptedDecision,
    at: i64,
) -> String {
    let Some(asked) = state.requests.get_mut(id) else {
        return String::new();
    };
    asked.answer = None;
    let decision = &accepted.decision;
    let (by, device) = match &accepted.by {
        SignedBy::Device { id, .. } => (DecidedBy::Device, Some(id.clone())),
        SignedBy::OwnerKey => (DecidedBy::OwnerKey, None),
    };
    let grant = asked.grant.clone();
    let approved = decision.decision == Verb::Approve;
    asked.resolve(Resolution {
        request: id.to_owned(),
        state: if approved {
            ResolutionState::Approved
        } else {
            ResolutionState::Denied
        },
        decided_by: Some(by),
        device: device.clone(),
        at,
        note: decision.note.clone(),
        refusal: None,
        signed: None,
        held: None,
        undone: None,
    });
    let by = json!(by).as_str().unwrap_or_default().to_owned();
    let mut more = json!({ "request": id, "note": decision.note, "decision": signed });
    if approved {
        if let Some(max) = decision.max_ttl_ms() {
            more["max_ttl_ms"] = json!(max);
        }
        more["scope"] = json!(decision.scope());
        if let Some(allowed) = decision.capabilities() {
            state.leave_out(&grant, allowed, &mut more);
        }
        state.issue(&grant, at, &by, device.as_deref(), &more);
    } else {
        more["decided_by"] = json!(by);
        more["device"] = json!(device);
        state.change(
            &grant,
            &json!({ "state": "denied", "decided_by": by, "device": device, "decided_at": at }),
        );
        state.record(at, "grant.denied", &grant, &more);
    }
    let what = if approved { "approved" } else { "denied" };
    let who = match &accepted.by {
        SignedBy::Device { name, .. } => name.as_str(),
        SignedBy::OwnerKey => "the owner key",
    };
    let note = decision
        .note
        .as_ref()
        .map(|n| format!("; owner says: {n}"))
        .unwrap_or_default();
    format!("{name}: {id} {what} by {who}{note}")
}

/// Checks and applies one command. `None` when it was handled before.
pub(super) fn obey(
    state: &mut BoxState,
    name: &str,
    roster: &Verified<Roster>,
    own: &PublicKey,
    signed: &Signed,
) -> Option<String> {
    let at = now();
    let context = CommandContext {
        box_name: name,
        roster,
        now: at,
    };
    let named: Value = serde_json::from_slice(&signed.body_bytes().ok()?).ok()?;
    let id = named["id"].as_str()?.to_owned();
    let (result, message) =
        match check_command(signed, &context, |id| state.commands.contains_key(id)) {
            Ok(accepted) if accepted.command.command.is_about_a_decision() => {
                about_a_decision(state, roster, own, &accepted, at)
            }
            Ok(accepted) => {
                let more = json!({ "decided_by": "device", "device": accepted.device, "command": id,
                               "reason": "ended from a device" });
                let grant = accepted.command.grant.as_deref().unwrap_or_default();
                let live = state.end(grant, at, &more);
                let result = if live {
                    CommandState::Applied
                } else {
                    CommandState::AlreadyEnded
                };
                (result, None)
            }
            Err(Refusal::Replayed) => {
                state.commands.get_mut(&id)?.sent = false;
                return None;
            }
            Err(Refusal::Expired) => (CommandState::Expired, None),
            Err(e) => (CommandState::Refused, Some(e.to_string())),
        };
    state.commands.insert(
        id.clone(),
        Done {
            result: CommandResult {
                id: id.clone(),
                state: result,
                at,
                message,
            },
            sent: false,
        },
    );
    let text = |key: &str| named[key].as_str().unwrap_or_default();
    let result = json!(result);
    let result = result.as_str().unwrap_or_default();
    let what = match text("command") {
        "grant.end" => format!("end {}", text("grant")),
        other => format!("{other} for {}", text("request")),
    };
    Some(format!("{name}: {what}: {result}"))
}

/// Takes a held answer back, or holds it longer.
fn about_a_decision(
    state: &mut BoxState,
    roster: &Verified<Roster>,
    own: &PublicKey,
    accepted: &AcceptedCommand,
    at: i64,
) -> (CommandState, Option<String>) {
    let refused = |why: String| (CommandState::Refused, Some(why));
    let command = &accepted.command;
    let (id, digest) = command.about_decision().unwrap_or_default();
    let Some(asked) = state.requests.get_mut(id) else {
        return refused("no such request".to_owned());
    };
    let held = asked.held();
    let checked = asked.open(own).and_then(|request| {
        check_decision_command(accepted, roster, &request, held.as_ref()).map_err(text)
    });
    if let Err(why) = checked {
        return refused(why);
    }
    if !asked.pending() {
        return (CommandState::Expired, None);
    }
    let Some(mut kept) = asked.resolution.as_ref().and_then(|r| r.held.clone()) else {
        return refused("this box holds no such answer".to_owned());
    };
    if command.command == CommandKind::DecisionHold {
        kept.until = kept.until.max(kept.at + command.hold_ms.unwrap_or(0));
        asked.waits(id, at, Some(kept), None);
        return (CommandState::Applied, None);
    }
    asked.answer = None;
    asked.taken_back.push(digest.to_owned());
    let device = accepted.device.clone();
    let undone = Undone {
        decision: digest.to_owned(),
        device: device.clone(),
        at,
    };
    asked.waits(id, at, None, Some(undone));
    let grant = asked.grant.clone();
    let more = json!({ "request": id, "grant": grant, "device": device, "decided_by": "device" });
    state.record(at, "approval.undone", &grant, &more);
    (CommandState::Applied, None)
}
