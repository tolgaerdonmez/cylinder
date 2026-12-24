//! Writes `vectors/v1`. The keys are derived from public text and sign nothing else.
//!
//! `cargo test -p cylinder-approval --test generate` checks that the files are what this code
//! makes; with `CYLINDER_WRITE_VECTORS=1` it writes them.

// The generator reads as a list of cases; borrowing and splitting would only add noise.
#![allow(
    clippy::needless_pass_by_value,
    clippy::too_many_lines,
    reason = "a generator: long lists of vectors, built from literals"
)]

use std::path::Path;

use cylinder_approval::hubauth::{self, Call, CallAuth};
use cylinder_approval::pairing::{
    BoxPairing, Claim, NewDevice, Offer, PairingAction, RejectReason, Secret, words_input,
};
use cylinder_approval::soft::{P256Key, ed25519_from_seed, has_high_s, other_s};
use cylinder_approval::{
    Access, Body, BoxKind, Capability, Command, CommandKind, Constraints, Decision, Device, Domain,
    Explanation, Hub, Kind, OWNER_DEVICE, Observed, ObservedVia, Partial, Platform, Presence,
    Prompt, Request, Requester, Risk, RiskLevel, Role, Roster, RosterBox, Scope, Severity, Signed,
    Signer, Subject, Tier, Verb, Verdict, Verified, WordsOf, b64_encode, device_id, digest,
};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

const CREATED: i64 = 1_797_175_000_000;
const DECIDED: i64 = 1_797_175_400_000;
const NOW: i64 = 1_797_175_401_000;
const EXPIRES: i64 = 1_797_178_600_000;
const PAIRING: &str = "pr_4b6n5h2k9q0v";

fn secret(name: &str) -> [u8; 32] {
    Sha256::digest(format!("cylinder-approval test vector key: {name}").as_bytes()).into()
}

fn p256(name: &str) -> P256Key {
    P256Key::from_bytes(&secret(name)).unwrap()
}

fn ed25519(name: &str) -> ed25519_dalek::SigningKey {
    ed25519_from_seed(&secret(name))
}

/// The keys named in a file, with their private halves.
fn keys(names: &[&str]) -> Value {
    let all = names.iter().map(|name| {
        let public = if is_ed25519(name) {
            ed25519(name).public_key()
        } else {
            p256(name).public_key()
        };
        let entry = json!({
            "private_b64": b64_encode(&secret(name)),
            "public": public.to_string(),
            "fingerprint": public.fingerprint(),
        });
        ((*name).to_owned(), entry)
    });
    Value::Object(all.collect())
}

fn is_ed25519(name: &str) -> bool {
    name.starts_with("owner") || name.starts_with("box")
}

fn signer(name: &str) -> Box<dyn Signer> {
    if is_ed25519(name) {
        Box::new(ed25519(name))
    } else {
        Box::new(p256(name))
    }
}

fn id(device: &str) -> String {
    device_id(&p256(&format!("{device}_auth")).public_key())
}

fn device(name: &str, platform: Platform, presence: Presence, tiers: &[Tier]) -> Device {
    let key = |role: &str| p256(&format!("{name}_{role}")).public_key();
    Device {
        id: id(name),
        name: name.into(),
        platform,
        auth_key: key("auth"),
        decide_key: key("decide"),
        kem_key: Some(key("kem")),
        presence,
        tiers: tiers.to_vec(),
        added_at: 1_797_170_000_000,
    }
}

fn roster(version: u64) -> Roster {
    let both = [Tier::Word, Tier::Strong];
    let a_box = |name: &str, kind, enforced| RosterBox {
        name: name.into(),
        key: ed25519(&format!("box_{name}")).public_key(),
        kind,
        enforced,
    };
    Roster {
        v: 1,
        version,
        issued_at: 1_797_170_000_000,
        owner_key: ed25519("owner").public_key(),
        hub: Hub {
            urls: vec!["https://mac.example-tailnet.ts.net:8443".into()],
        },
        boxes: vec![
            a_box("mac", BoxKind::Macos, false),
            a_box("devbox", BoxKind::Linux, true),
        ],
        devices: vec![
            device("phone", Platform::Ios, Presence::Biometry, &both),
            device("tablet", Platform::Ios, Presence::None, &[Tier::Word]),
        ],
    }
}

/// The request of contract 4.1.
fn request() -> Request {
    let capability = "github:acme/lib#contents=write";
    let risk = |text: &str| Risk {
        level: RiskLevel::Warn,
        text: format!("{text}: {capability}"),
    };
    Request {
        v: 1,
        id: "ar_5h2k9q0v7c3m1x8d4b6n".into(),
        kind: Kind::Grant,
        box_name: "devbox".into(),
        tier: Tier::Strong,
        title: "github-worker on acme/lib".into(),
        requester: Requester {
            role: Role::Job,
            job: Some("fix-123".into()),
            harness: Some("claude-code".into()),
            parent_grant: Some("g_7c1e".into()),
            observed: Some(Observed {
                uid: 1001,
                user: "worker".into(),
                via: ObservedVia::Lease,
            }),
        },
        subject: Subject {
            grant: "g_91ab".into(),
            profile: Some("github-worker".into()),
            repos: vec!["acme/lib".into()],
            mode: "user".into(),
            idle_ttl_ms: 86_400_000,
            max_ttl_ms: 604_800_000,
            command: None,
            scopes: None,
            once_ttl_ms: None,
            partial: None,
        },
        prompt: Prompt {
            severity: Severity::High,
            capabilities: vec![Capability {
                capability: capability.into(),
                verdict: Verdict::Strong,
                labels: vec!["release".into()],
                access: Access::Write,
                severity: Severity::High,
                text: "Change code in acme/lib".into(),
                plugin: None,
            }],
            risk: vec![risk("write access"), risk("labelled release")],
            explanation: Explanation {
                what: "Push the parser fix to a branch in acme/lib and open a pull request".into(),
                why: "The release build fails on empty input. The fix belongs in acme/lib, and \
                      this job can only write to acme/app."
                    .into(),
            },
        },
        created_at: CREATED,
        expires_at: EXPIRES,
        nonce: "5f1c0a9e2b7d4c61a8f03e5d7b9c1a2f".into(),
        roster_version: 7,
        hold_ms: None,
    }
}

/// A request with the fields that may be null set to null, from an orchestrator on the Mac.
fn word_request() -> Request {
    let mut r = request();
    r.id = "ar_1x8d4b6n5h2k9q0v7c3m".into();
    r.box_name = "mac".into();
    r.tier = Tier::Word;
    r.requester = Requester {
        role: Role::Orchestrator,
        job: None,
        harness: None,
        parent_grant: None,
        observed: None,
    };
    r.subject.profile = None;
    r.prompt.severity = Severity::Elevated;
    let capability = &mut r.prompt.capabilities[0];
    capability.verdict = Verdict::Word;
    capability.labels = vec![];
    capability.severity = Severity::Elevated;
    r.prompt.risk.truncate(1);
    r.prompt.explanation.what = "Größe prüfen und \"push\" – 修正 שלום 🚀".into();
    r
}

/// The request of contract 1.9: a job names a command and the owner picks a scope.
fn job_request() -> Request {
    let mut r = request();
    r.id = "ar_9q0v7c3m1x8d4b6n5h2k".into();
    r.subject.max_ttl_ms = 18_000_000;
    r.subject.command = Some(
        ["git", "push", "origin", "fix-empty-input"]
            .map(str::to_owned)
            .to_vec(),
    );
    r.subject.scopes = Some(vec!["once".into(), "job".into()]);
    r.subject.once_ttl_ms = Some(3_600_000);
    r
}

fn sealed_job_request() -> Verified<Request> {
    Signed::seal(&job_request(), &ed25519("box_devbox")).unwrap()
}

const WRITE_LIB: &str = "github:acme/lib#contents=write";
const META_LIB: &str = "github:acme/lib#metadata=read";
const ISSUES_LIB: &str = "github:acme/lib#issues=write";
const READ_APP: &str = "github:acme/app#contents=read";
const META_APP: &str = "github:acme/app#metadata=read";
const SECRET: &str = "secret:acme/ops/agent/registry-token#read";

/// The request of contract 1.11: two repositories and a secret, of which the owner picks.
fn partial_request() -> Request {
    let mut r = request();
    r.id = "ar_4h7t2k9d0s6f3g8j1l5m".into();
    r.title = "worker on acme/app, acme/lib".into();
    r.subject.repos = vec!["acme/app".into(), "acme/lib".into()];
    r.prompt.capabilities = [
        (READ_APP, Access::Read, "Read code in acme/app"),
        (META_APP, Access::Read, "See acme/app"),
        (WRITE_LIB, Access::Write, "Change code in acme/lib"),
        (
            ISSUES_LIB,
            Access::Write,
            "Open and change issues in acme/lib",
        ),
        (META_LIB, Access::Read, "See acme/lib"),
        (
            SECRET,
            Access::Read,
            "Read the secret `registry-token` of acme/ops",
        ),
    ]
    .map(|(capability, access, text)| Capability {
        capability: capability.into(),
        verdict: Verdict::Strong,
        labels: vec![],
        access,
        severity: if access == Access::Write {
            Severity::High
        } else {
            Severity::Normal
        },
        text: text.into(),
        plugin: None,
    })
    .to_vec();
    r.subject.partial = Some(Partial {
        required: vec![META_APP.into(), META_LIB.into()],
    });
    r
}

const JOIN: &str = "tailscale:agent-ci#join";

fn warns(text: &str) -> Risk {
    Risk {
        level: RiskLevel::Warn,
        text: text.to_owned(),
    }
}

/// The request of contract 1.13: access that an installed plugin hands to one run.
fn plugin_request() -> Request {
    let mut r = request();
    r.id = "ar_7p3w9x1z5q8r2t6v0b4n".into();
    r.title = "tailnet-ci".into();
    r.subject.profile = Some("tailnet-ci".into());
    r.subject.repos = vec![];
    r.prompt.capabilities = vec![Capability {
        capability: JOIN.into(),
        verdict: Verdict::Strong,
        labels: vec![],
        access: Access::Write,
        severity: Severity::High,
        text: "Plugin tailscale: Join your tailnet as a device with the tag agent-ci".into(),
        plugin: Some(WordsOf {
            name: "tailscale".into(),
            version: "1.0.0".into(),
        }),
    }];
    r.prompt.risk = vec![
        warns(&format!("write access: {JOIN}")),
        warns(&format!(
            "from the plugin tailscale 1.0.0; cylinder cannot check what it does: {JOIN}"
        )),
    ];
    r.prompt.explanation = Explanation {
        what: "Run the integration tests against the staging database".into(),
        why: "The database can only be reached on the tailnet, and this machine is not on it"
            .into(),
    };
    r
}

/// The same beside a capability of cylinder's own, with one that the job keeps.
fn plugin_partial_request() -> Request {
    const TOKEN: &str = "vault-door:staging#token=read";
    let mut r = plugin_request();
    r.id = "ar_2c6d0f4g8h1j5k9l3m7n".into();
    r.title = "tailnet-ci on acme/lib".into();
    r.subject.repos = vec!["acme/lib".into()];
    let own = request().prompt.capabilities;
    r.prompt.capabilities.splice(0..0, own);
    r.prompt.capabilities.push(Capability {
        capability: TOKEN.into(),
        verdict: Verdict::Strong,
        labels: vec![],
        access: Access::Read,
        severity: Severity::High,
        text: "Plugin vault-door: Read the tokens of staging".into(),
        plugin: Some(WordsOf {
            name: "vault-door".into(),
            version: "0.3.1".into(),
        }),
    });
    r.prompt.risk.push(warns(&format!(
        "from the plugin vault-door 0.3.1; cylinder cannot check what it does: {TOKEN}"
    )));
    r.prompt.risk.push(Risk {
        level: RiskLevel::Danger,
        text: format!(
            "cannot be taken back: the job keeps what the plugin vault-door hands it: {TOKEN}"
        ),
    });
    r.subject.partial = Some(Partial::default());
    r
}

fn sealed_partial_request() -> Verified<Request> {
    Signed::seal(&partial_request(), &ed25519("box_devbox")).unwrap()
}

/// An approval of [`partial_request`] that allows only `allowed`.
fn partly(device: &str, allowed: &[&str]) -> Decision {
    let r = sealed_partial_request();
    Decision {
        request: r.id.clone(),
        request_digest: r.digest(),
        constraints: Some(Constraints {
            capabilities: Some(allowed.iter().map(|c| (*c).to_owned()).collect()),
            ..Constraints::default()
        }),
        ..decision(device, Verb::Approve)
    }
}

/// An approval of [`job_request`].
fn scoped(device: &str, constraints: Option<Constraints>) -> Decision {
    let r = sealed_job_request();
    Decision {
        request: r.id.clone(),
        request_digest: r.digest(),
        constraints,
        ..decision(device, Verb::Approve)
    }
}

fn sealed_request() -> Verified<Request> {
    Signed::seal(&request(), &ed25519("box_devbox")).unwrap()
}

fn decision(device: &str, verb: Verb) -> Decision {
    let r = sealed_request();
    Decision {
        v: 1,
        request: r.id.clone(),
        request_digest: r.digest(),
        box_name: "devbox".into(),
        decision: verb,
        device: device.into(),
        decided_at: DECIDED,
        constraints: None,
        note: None,
    }
}

fn command() -> Command {
    Command {
        v: 1,
        id: "cm_8d4b6n5h2k9q0v7c3m1x".into(),
        command: CommandKind::GrantEnd,
        box_name: "devbox".into(),
        grant: Some("g_91ab".into()),
        request: None,
        decision: None,
        hold_ms: None,
        device: id("phone"),
        issued_at: DECIDED,
        expires_at: 1_797_176_000_000,
    }
}

/// The request of contract 1.14: its box holds a decision for six seconds.
fn hold_request() -> Request {
    let mut r = request();
    r.id = "ar_3n8b1v5z7m2k4j6h9g0f".into();
    r.hold_ms = Some(6000);
    r
}

fn sealed_hold_request() -> Verified<Request> {
    Signed::seal(&hold_request(), &ed25519("box_devbox")).unwrap()
}

/// A decision about [`hold_request`].
fn held(verb: Verb) -> Decision {
    let r = sealed_hold_request();
    Decision {
        request: r.id.clone(),
        request_digest: r.digest(),
        ..decision(&id("phone"), verb)
    }
}

/// The key that signs an answer without a prompt where it may.
fn answers_with(verb: Verb) -> &'static str {
    match verb {
        Verb::Approve => "phone_decide",
        Verb::Deny => "phone_auth",
    }
}

fn sealed_held(verb: Verb) -> Verified<Decision> {
    Signed::seal(&held(verb), &p256(answers_with(verb))).unwrap()
}

/// A command about the decision `verb` of [`held`], two seconds after it.
fn about(kind: CommandKind, verb: Verb) -> Command {
    let at = DECIDED + 2000;
    let (id_, hold_ms, expires_at) = match kind {
        CommandKind::DecisionHold => ("cm_0v7c3m1x8d4b6n5h2k9q", Some(120_000), at + 600_000),
        _ => ("cm_3m1x8d4b6n5h2k9q0v7c", None, at + 86_400_000),
    };
    Command {
        id: id_.into(),
        command: kind,
        grant: None,
        request: Some(hold_request().id),
        decision: Some(sealed_held(verb).digest()),
        hold_ms,
        issued_at: at,
        expires_at,
        ..command()
    }
}

/// Signs any bytes, valid or not.
fn sign_raw(domain: Domain, key: &str, body: &[u8]) -> Signed {
    let key = signer(key);
    Signed {
        body_b64: b64_encode(body),
        sig: b64_encode(&key.sign(&domain.signing_bytes(body))),
        key: key.public_key().to_string(),
    }
}

fn positive(name: &str, note: &str, domain: Domain, key: &str, body: &[u8]) -> Value {
    json!({
        "name": name,
        "note": note,
        "signer": key,
        "domain": domain.as_str(),
        "body": String::from_utf8(body.to_vec()).unwrap(),
        "body_sha256": digest(body),
        "signed_bytes_b64": b64_encode(&domain.signing_bytes(body)),
        "signed": sign_raw(domain, key, body),
    })
}

fn body_case<T: Body>(name: &str, note: &str, key: &str, body: &T) -> Value {
    // Refuses to make a positive vector from an invalid body.
    let sealed = Signed::seal(body, &*signer(key)).unwrap();
    positive(name, note, T::DOMAIN, key, sealed.bytes())
}

/// What the cases of a file are checked against, unless a case says otherwise.
fn context() -> Value {
    json!({
        "box": "devbox",
        "now": NOW,
        "pending": true,
        "handled": false,
        "held_roster_version": 6,
        "owner_key": ed25519("owner").public_key().to_string(),
        "roster": sign_raw(Domain::Roster, "owner", &serde_json::to_vec(&roster(7)).unwrap()),
        "request": sealed_request().signed(),
        "pairing": PAIRING,
    })
}

fn request_file() -> Value {
    let mut newer = serde_json::to_value(request()).unwrap();
    newer["prompt"]["later"] = json!({ "field": [1, 2] });
    newer["later"] = "a field this version does not know".into();
    json!({
        "description": "Requests, signed by a box key. `body_sha256` is the request_digest.",
        "keys": keys(&["owner", "box_devbox", "box_mac"]),
        "context": context(),
        "cases": [
            body_case("strong", "The request of contract 4.1.", "box_devbox", &request()),
            body_case("word", "Null fields, and text beyond ASCII.", "box_mac", &word_request()),
            positive(
                "unknown_fields", "Unknown fields in a request are ignored.",
                Domain::Request, "box_devbox", newer.to_string().as_bytes()
            ),
        ],
    })
}

fn job_request_file() -> Value {
    let mut no_command = job_request();
    no_command.subject.command = None;
    let mut later = serde_json::to_value(job_request()).unwrap();
    later["subject"]["scopes"] = json!(["once", "job", "week"]);
    json!({
        "description": "Requests from a job, which offer scopes (contract 1.9).",
        "keys": keys(&["owner", "box_devbox"]),
        "context": context(),
        "cases": [
            body_case("command", "With the command the job names.", "box_devbox", &job_request()),
            body_case("no_command", "One run of any command.", "box_devbox", &no_command),
            positive(
                "unknown_scope", "A scope this version does not know is not offered to the owner.",
                Domain::Request, "box_devbox", later.to_string().as_bytes()
            ),
        ],
    })
}

fn approve_scope_file() -> Value {
    let phone = id("phone");
    let pick = |scope, max_ttl_ms| {
        Some(Constraints {
            max_ttl_ms,
            scope,
            capabilities: None,
        })
    };
    let mut context = context();
    context["request"] = json!(sealed_job_request().signed());
    json!({
        "description": "Approvals of the job's request in `context`, one per scope. No scope \
                        counts as `once`.",
        "keys": keys(&["owner", "box_devbox", "phone_auth", "phone_decide"]),
        "context": context,
        "cases": [
            body_case(
                "once", "Only this run.", "phone_decide",
                &scoped(&phone, pick(Some(Scope::Once), None))
            ),
            body_case(
                "job", "Until the job ends, two hours at most.", "phone_decide",
                &scoped(&phone, pick(Some(Scope::Job), Some(7_200_000)))
            ),
            body_case("no_scope", "Counts as `once`.", "phone_decide", &scoped(&phone, None)),
            body_case(
                "owner_key", "Signed by the owner key.", "owner",
                &scoped(OWNER_DEVICE, pick(Some(Scope::Job), None))
            ),
        ],
    })
}

fn partial_request_file() -> Value {
    let mut nothing_required = partial_request();
    nothing_required
        .prompt
        .capabilities
        .retain(|c| [WRITE_LIB, SECRET].contains(&c.capability.as_str()));
    nothing_required.subject.partial = Some(Partial::default());
    json!({
        "description": "Requests that can be approved in part (contract 1.11).",
        "keys": keys(&["owner", "box_devbox"]),
        "context": context(),
        "cases": [
            body_case(
                "two_repositories", "`metadata=read` comes along with the rest of its repository.",
                "box_devbox", &partial_request()
            ),
            body_case(
                "nothing_required", "Every capability can be picked alone.", "box_devbox",
                &nothing_required
            ),
        ],
    })
}

fn plugin_request_file() -> Value {
    json!({
        "description": "Requests for access that installed plugins stand behind (contract 1.13). \
                        The words after `Plugin <name>:` are the plugin's; everything else is \
                        cylinder's.",
        "keys": keys(&["owner", "box_devbox"]),
        "context": context(),
        "cases": [
            body_case(
                "for_one_run", "One capability of a plugin.", "box_devbox", &plugin_request()
            ),
            body_case(
                "beside_github", "Two plugins beside a capability of cylinder's own; each can be \
                 picked, and one cannot be taken back.",
                "box_devbox", &plugin_partial_request()
            ),
        ],
    })
}

fn approve_partial_file() -> Value {
    let phone = id("phone");
    let mut noted = partly(&phone, &[WRITE_LIB, META_LIB]);
    noted.note = Some("only the code in acme/lib".into());
    let mut context = context();
    context["request"] = json!(sealed_partial_request().signed());
    let all = [SECRET, META_LIB, ISSUES_LIB, WRITE_LIB, META_APP, READ_APP];
    let mut whole = partly(&phone, &[]);
    whole.constraints = None;
    json!({
        "description": "Approvals of the request in `context` that allow some of its capabilities. \
                        What a decision does not list is refused.",
        "keys": keys(&["owner", "box_devbox", "phone_auth", "phone_decide"]),
        "context": context,
        "cases": [
            body_case("one_repository", "acme/app is left out whole.", "phone_decide", &noted),
            body_case(
                "secret_only", "No GitHub access, so no `metadata=read` either.", "phone_decide",
                &partly(&phone, &[SECRET])
            ),
            body_case(
                "all_listed", "The same as no list; the order does not count.", "phone_decide",
                &partly(&phone, &all)
            ),
            body_case("no_list", "All of them.", "phone_decide", &whole),
            body_case(
                "owner_key", "Signed by the owner key.", "owner",
                &partly(OWNER_DEVICE, &[READ_APP, META_APP])
            ),
        ],
    })
}

fn approve_file() -> Value {
    let phone = id("phone");
    let mut full = decision(&phone, Verb::Approve);
    full.constraints = Some(Constraints {
        max_ttl_ms: Some(3_600_000),
        ..Constraints::default()
    });
    full.note = Some("ok for today".into());
    let plain = decision(&phone, Verb::Approve);

    // One body, one key, both forms of `s`.
    let mut low = body_case("low_s", "`s` in the lower half.", "phone_decide", &plain);
    let mut high = low.clone();
    high["name"] = "high_s".into();
    high["note"] = "The same signature with `s` replaced by `n - s`: not normalized, valid.".into();
    let body = serde_json::to_vec(&plain).unwrap();
    let one = p256("phone_decide").sign(&Domain::Decision.signing_bytes(&body));
    let other = other_s(&one).unwrap();
    let (low_sig, high_sig) = if has_high_s(&one) {
        (other, one)
    } else {
        (one, other)
    };
    assert!(has_high_s(&high_sig) && !has_high_s(&low_sig));
    low["signed"]["sig"] = b64_encode(&low_sig).into();
    high["signed"]["sig"] = b64_encode(&high_sig).into();

    json!({
        "description": "Decisions that approve the request in `context`.",
        "keys": keys(&["owner", "box_devbox", "phone_auth", "phone_decide"]),
        "context": context(),
        "cases": [
            body_case("full", "All fields.", "phone_decide", &full),
            low,
            high,
            body_case(
                "owner_key", "Signed by the owner key.", "owner",
                &decision(OWNER_DEVICE, Verb::Approve)
            ),
        ],
    })
}

fn deny_file() -> Value {
    let phone = id("phone");
    let mut noted = decision(&phone, Verb::Deny);
    noted.note = Some("use the reader profile".into());
    json!({
        "description": "Decisions that deny the request in `context`.",
        "keys": keys(&["owner", "box_devbox", "phone_auth", "phone_decide"]),
        "context": context(),
        "cases": [
            body_case("auth_key", "Deny needs no presence. With a note.", "phone_auth", &noted),
            body_case(
                "decide_key", "The decide key may deny too.", "phone_decide",
                &decision(&phone, Verb::Deny)
            ),
            body_case(
                "owner_key", "Signed by the owner key.", "owner",
                &decision(OWNER_DEVICE, Verb::Deny)
            ),
        ],
    })
}

fn command_file() -> Value {
    json!({
        "description": "The grant.end command.",
        "keys": keys(&["owner", "box_devbox", "phone_auth", "phone_decide"]),
        "context": context(),
        "cases": [
            body_case("auth_key", "Contract 4.3.", "phone_auth", &command()),
            body_case("decide_key", "The decide key counts too.", "phone_decide", &command()),
        ],
    })
}

/// The file's context with [`hold_request`] and the decision a command is about.
fn hold_context(verb: Option<Verb>) -> Value {
    let mut context = context();
    context["request"] = json!(sealed_hold_request().signed());
    if let Some(verb) = verb {
        context["now"] = (DECIDED + 3000).into();
        context["decision"] = json!(sealed_held(verb).signed());
    }
    context
}

fn hold_request_file() -> Value {
    let mut noted = held(Verb::Deny);
    noted.decided_at += 30_000;
    noted.note = Some("use the reader profile".into());
    let mut second = body_case(
        "deny_with_a_note",
        "The same device again, thirty seconds later: takes the place of the held denial.",
        "phone_auth",
        &noted,
    );
    second["object"] = "decision".into();
    let mut answers = [Verb::Approve, Verb::Deny].map(|verb| {
        let (name, note) = match verb {
            Verb::Approve => ("approve", "Held for six seconds before it counts."),
            Verb::Deny => ("deny", "Held as well. The auth key is enough."),
        };
        let mut case = body_case(name, note, answers_with(verb), &held(verb));
        case["object"] = "decision".into();
        case
    });
    let mut asked = body_case(
        "request",
        "`hold_ms` says that the box holds a decision.",
        "box_devbox",
        &hold_request(),
    );
    asked["object"] = "request".into();
    let mut longest = hold_request();
    longest.hold_ms = Some(30_000);
    let mut longest = body_case(
        "request_thirty_seconds",
        "The longest a box holds.",
        "box_devbox",
        &longest,
    );
    longest["object"] = "request".into();
    let [approve, deny] = &mut answers;
    json!({
        "description": "A request whose box holds decisions (contract 1.14), and the decisions \
                        about it. `object` says what a case is.",
        "keys": keys(&["owner", "box_devbox", "phone_auth", "phone_decide"]),
        "context": hold_context(None),
        "cases": [asked, longest, approve, deny, second],
    })
}

fn undo_file() -> Value {
    let undo = CommandKind::DecisionUndo;
    let mut of_denial = body_case(
        "of_a_denial",
        "The auth key takes a denial back.",
        "phone_auth",
        &about(undo, Verb::Deny),
    );
    of_denial["context"] = json!({ "decision": sealed_held(Verb::Deny).signed() });
    json!({
        "description": "The decision.undo command (contract 1.14). `context.decision` is the \
                        decision it takes back; `decision` in the body is the digest of its \
                        bytes.",
        "keys": keys(&["owner", "box_devbox", "phone_auth", "phone_decide"]),
        "context": hold_context(Some(Verb::Approve)),
        "cases": [
            body_case(
                "of_an_approval", "The auth key takes an approval back, without a prompt.",
                "phone_auth", &about(undo, Verb::Approve)
            ),
            of_denial,
            body_case(
                "decide_key", "The decide key counts too.", "phone_decide",
                &about(undo, Verb::Approve)
            ),
        ],
    })
}

fn hold_file() -> Value {
    let hold = about(CommandKind::DecisionHold, Verb::Deny);
    let mut shortest = hold.clone();
    shortest.hold_ms = Some(1000);
    json!({
        "description": "The decision.hold command (contract 1.14). `context.decision` is the \
                        denial it keeps longer.",
        "keys": keys(&["owner", "box_devbox", "phone_auth", "phone_decide"]),
        "context": hold_context(Some(Verb::Deny)),
        "cases": [
            body_case("two_minutes", "The longest.", "phone_auth", &hold),
            body_case(
                "one_second", "The shortest: valid, and changes nothing for a box that holds \
                 six seconds.",
                "phone_auth", &shortest
            ),
        ],
    })
}

fn roster_file() -> Value {
    let mut first = roster(7);
    first.boxes.truncate(1);
    first.devices.clear();
    let mut no_kem = roster(8);
    no_kem.devices[0].kem_key = None;
    json!({
        "description": "Rosters, signed by the owner key. All are newer than the version held in \
                        `context`. A device's id is `dv_` and the fingerprint of its auth key.",
        "keys": keys(&[
            "owner", "box_mac", "box_devbox", "phone_auth", "phone_decide", "phone_kem",
            "tablet_auth", "tablet_decide", "tablet_kem"
        ]),
        "context": context(),
        "cases": [
            body_case("two_devices", "Contract 4.4.", "owner", &roster(7)),
            body_case("no_devices", "One box and no device.", "owner", &first),
            body_case("no_kem_key", "A device without a kem_key.", "owner", &no_kem),
        ],
    })
}

fn offer() -> Offer {
    Offer {
        id: PAIRING.into(),
        secret: Secret(secret("pairing secret")),
        owner: ed25519("owner").public_key().fingerprint(),
        expires_at: 1_797_176_000_000,
        hub: "https://mac.example-tailnet.ts.net:8443".into(),
    }
}

fn box_pairing(action: PairingAction) -> BoxPairing {
    BoxPairing {
        v: 1,
        box_name: "mac".into(),
        time: DECIDED,
        nonce: "0c4e1f7a9b2d4c61a8f03e5d7b9c1a2f".into(),
        pairing: PAIRING.into(),
        action,
        expires_at: None,
        wait_s: None,
        reason: None,
    }
}

fn open_pairing() -> BoxPairing {
    BoxPairing {
        expires_at: Some(DECIDED + 600_000),
        ..box_pairing(PairingAction::Open)
    }
}

fn poll_pairing() -> BoxPairing {
    BoxPairing {
        wait_s: Some(25),
        ..box_pairing(PairingAction::Poll)
    }
}

fn reject_pairing() -> BoxPairing {
    BoxPairing {
        reason: Some(RejectReason::Declined),
        ..box_pairing(PairingAction::Reject)
    }
}

fn box_pairing_file() -> Value {
    json!({
        "description": "The body of POST /v1/box/pairings/{id}, signed by the box key. \
                        `context.pairing` is the id in the path.",
        "keys": keys(&["owner", "box_mac"]),
        "context": context(),
        "cases": [
            body_case("open", "An offer for ten minutes.", "box_mac", &open_pairing()),
            body_case("poll", "Waits up to 25 seconds.", "box_mac", &poll_pairing()),
            body_case("reject", "The owner said no.", "box_mac", &reject_pairing()),
        ],
    })
}

fn negative_box_pairings(n: &mut Negative) {
    let p = "box_pairing";
    let good = || {
        let bytes = serde_json::to_vec(&open_pairing()).unwrap();
        sign_raw(Domain::BoxPairing, "box_mac", &bytes)
    };
    n.add(
        p,
        "bad_signature",
        "signature",
        break_signature(good()),
        json!({}),
    );
    let as_sync = sign_raw(
        Domain::BoxSync,
        "box_mac",
        &serde_json::to_vec(&open_pairing()).unwrap(),
    );
    n.add(p, "signed_as_a_sync", "signature", as_sync, json!({}));
    n.add(
        p,
        "another_id_in_the_path",
        "malformed",
        good(),
        json!({ "pairing": "pr_other" }),
    );
    let late = json!({ "now": DECIDED + 600_001 });
    n.add(p, "eleven_minutes_late", "time", good(), late);
    let mut case = |name, refusal, key, body: BoxPairing, change: &dyn Fn(&mut Value)| {
        n.changed(p, (name, refusal, key), &body, change);
    };
    let mac = "box_mac";
    case(
        "unknown_box_key",
        "box",
        "box_stranger",
        open_pairing(),
        &|_| {},
    );
    case(
        "another_boxs_name",
        "box",
        "box_devbox",
        open_pairing(),
        &|_| {},
    );
    case(
        "open_without_expires_at",
        "malformed",
        mac,
        open_pairing(),
        &|b| {
            b["expires_at"] = Value::Null;
        },
    );
    case("open_with_wait_s", "malformed", mac, open_pairing(), &|b| {
        b["wait_s"] = 0.into();
    });
    case(
        "open_for_too_long",
        "malformed",
        mac,
        open_pairing(),
        &|b| {
            b["expires_at"] = (DECIDED + 600_001).into();
        },
    );
    case(
        "open_already_over",
        "malformed",
        mac,
        open_pairing(),
        &|b| {
            b["expires_at"] = DECIDED.into();
        },
    );
    case(
        "poll_without_wait_s",
        "malformed",
        mac,
        poll_pairing(),
        &|b| {
            b["wait_s"] = Value::Null;
        },
    );
    case("poll_too_long", "malformed", mac, poll_pairing(), &|b| {
        b["wait_s"] = 26.into();
    });
    case(
        "poll_with_a_reason",
        "malformed",
        mac,
        poll_pairing(),
        &|b| {
            b["reason"] = "declined".into();
        },
    );
    case(
        "reject_without_a_reason",
        "malformed",
        mac,
        reject_pairing(),
        &|b| {
            b["reason"] = Value::Null;
        },
    );
    case(
        "reject_with_expires_at",
        "malformed",
        mac,
        reject_pairing(),
        &|b| {
            b["expires_at"] = (DECIDED + 1).into();
        },
    );
    case(
        "reject_with_an_unknown_reason",
        "malformed",
        mac,
        reject_pairing(),
        &|b| {
            b["reason"] = "bored".into();
        },
    );
    case("field_left_out", "malformed", mac, reject_pairing(), &|b| {
        b.as_object_mut().unwrap().remove("wait_s");
    });
    case("unknown_action", "malformed", mac, open_pairing(), &|b| {
        b["action"] = "confirm".into();
    });
    case("unknown_field", "malformed", mac, open_pairing(), &|b| {
        b["secret"] = "x".into();
    });
}

fn claim(platform: Platform, presence: Presence, kem: bool) -> Claim {
    let device = NewDevice {
        name: "phone".into(),
        platform,
        model: Some("iPhone17,1".into()),
        kem_key: kem.then(|| p256("phone_kem").public_key()),
        presence,
    };
    Claim::new(&offer(), device, &p256("phone_auth"), &p256("phone_decide")).unwrap()
}

fn pairing_file() -> Value {
    let case = |name: &str, c: Claim| {
        let bytes = c.bytes(PAIRING);
        json!({
            "name": name,
            "claim": c,
            "claim_bytes": String::from_utf8(bytes.clone()).unwrap(),
            "signed_bytes_b64": b64_encode(&Domain::Pair.signing_bytes(&bytes)),
            "device_id": c.device_id(),
            "words_input": words_input(&c.auth_key, &c.decide_key, c.kem_key.as_ref()),
            "words": c.words(),
        })
    };
    let offer = offer();
    json!({
        "description": "An offer link and claims on it. The MAC is over the claim bytes, the \
                        signatures over `signed_bytes_b64`.",
        "keys": keys(&["owner", "phone_auth", "phone_decide", "phone_kem"]),
        "offer": {
            "link": offer.link(),
            "id": offer.id,
            "secret": b64_encode(&offer.secret.0),
            "owner": offer.owner,
            "expires_at": offer.expires_at,
            "hub": offer.hub,
        },
        "cases": [
            case("with_kem_key", claim(Platform::Ios, Presence::Biometry, true)),
            case("without_kem_key", claim(Platform::Macos, Presence::Passcode, false)),
        ],
    })
}

fn call_case(name: &str, note: &str, call: &Call<'_>, until: Option<i64>, now: i64) -> Value {
    let auth = CallAuth::sign(
        call,
        &id("phone"),
        &p256("phone_auth"),
        DECIDED,
        [7; 16],
        until,
    );
    let headers: serde_json::Map<String, Value> = auth
        .headers()
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.into()))
        .collect();
    let signed = hubauth::signing_bytes(call, auth.time, &auth.nonce, until);
    json!({
        "name": name,
        "note": note,
        "method": call.method,
        "target": call.target,
        "body": String::from_utf8(call.body.to_vec()).unwrap(),
        "now": now,
        "signed_bytes": String::from_utf8(signed).unwrap(),
        "headers": headers,
    })
}

const SUMMARY: Call<'_> = Call {
    method: "GET",
    target: "/v1/summary?since=10231&wait=300",
    body: b"",
};

fn auth_file() -> Value {
    let list = Call {
        method: "GET",
        target: "/v1/requests?state=pending&include=signed",
        body: b"",
    };
    let sealed = Signed::seal(&command(), &p256("phone_auth")).unwrap();
    let posted = serde_json::to_vec(sealed.signed()).unwrap();
    let post = Call {
        method: "POST",
        target: "/v1/commands",
        body: &posted,
    };
    json!({
        "description": "Signed API calls (contract 5.1), checked at `now`.",
        "keys": keys(&["phone_auth"]),
        "cases": [
            call_case("get", "No body: the hash of the empty string.", &list, None, NOW),
            call_case("post", "The hash covers the body bytes as sent.", &post, None, NOW),
            call_case(
                "summary_valid_until", "Cy-Valid-Until: good, and repeatable, 50 minutes later.",
                &SUMMARY, Some(DECIDED + 3_600_000), DECIDED + 3_000_000
            ),
        ],
    })
}

/// Collects the cases of `negative.json`.
struct Negative(Vec<Value>);

impl Negative {
    fn add(&mut self, object: &str, name: &str, refusal: &str, signed: Signed, context: Value) {
        self.0.push(json!({
            "object": object,
            "name": name,
            "refusal": refusal,
            "signed": signed,
            "context": context,
        }));
    }

    /// `body` with `change`, signed properly by `key`: only the change is wrong.
    fn changed<T: Body>(
        &mut self,
        object: &str,
        (name, refusal, key): (&str, &str, &str),
        body: &T,
        change: impl Fn(&mut Value),
    ) {
        let mut value = serde_json::to_value(body).unwrap();
        change(&mut value);
        let signed = sign_raw(T::DOMAIN, key, value.to_string().as_bytes());
        self.add(object, name, refusal, signed, json!({}));
    }
}

fn break_signature(mut signed: Signed) -> Signed {
    let mut sig = cylinder_approval::b64_decode(&signed.sig).unwrap();
    sig[40] ^= 1;
    signed.sig = b64_encode(&sig);
    signed
}

fn negative_decisions(n: &mut Negative) {
    let phone = id("phone");
    let approve = decision(&phone, Verb::Approve);
    let deny = decision(&phone, Verb::Deny);
    let bytes = serde_json::to_vec(&approve).unwrap();
    let good = || sign_raw(Domain::Decision, "phone_decide", &bytes);
    let d = "decision";

    n.add(
        d,
        "bad_signature",
        "signature",
        break_signature(good()),
        json!({}),
    );
    let wrong_domain = sign_raw(Domain::Command, "phone_decide", &bytes);
    n.add(
        d,
        "signed_for_another_domain",
        "signature",
        wrong_domain,
        json!({}),
    );
    let mut renamed = good();
    renamed.key = p256("phone_auth").public_key().to_string();
    n.add(
        d,
        "names_another_key_of_the_device",
        "signature",
        renamed,
        json!({}),
    );
    let mut padded = good();
    padded.body_b64.push('=');
    n.add(d, "padded_base64", "malformed", padded, json!({}));
    n.add(d, "expired", "expired", good(), json!({ "now": EXPIRES }));
    n.add(
        d,
        "already_decided",
        "decided",
        good(),
        json!({ "pending": false }),
    );
    n.add(
        d,
        "for_another_box_than_this",
        "box",
        good(),
        json!({ "box": "mac" }),
    );

    let decide = "phone_decide";
    let mut case = |name, refusal, key, body: &Decision, change: &dyn Fn(&mut Value)| {
        n.changed(d, (name, refusal, key), body, change);
    };
    case(
        "auth_key_for_approve",
        "presence",
        "phone_auth",
        &approve,
        &|_| {},
    );
    case(
        "unknown_device",
        "device",
        "stranger_decide",
        &approve,
        &|_| {},
    );
    case("another_devices_id", "device", decide, &approve, &|b| {
        b["device"] = id("tablet").into();
    });
    case(
        "foreign_owner_key",
        "device",
        "owner_other",
        &approve,
        &|b| {
            b["device"] = "owner".into();
        },
    );
    case(
        "device_claims_to_be_owner",
        "device",
        decide,
        &approve,
        &|b| {
            b["device"] = "owner".into();
        },
    );
    case(
        "tier_not_allowed",
        "tier",
        "tablet_decide",
        &approve,
        &|b| {
            b["device"] = id("tablet").into();
        },
    );
    case("wrong_digest", "digest", decide, &approve, &|b| {
        b["request_digest"] = digest(b"other bytes").into();
    });
    case("another_request", "request", decide, &approve, &|b| {
        b["request"] = "ar_other".into();
    });
    case("wrong_box", "box", decide, &approve, &|b| {
        b["box"] = "mac".into();
    });
    case(
        "decided_before_the_request",
        "time",
        decide,
        &approve,
        &|b| {
            b["decided_at"] = (CREATED - 600_001).into();
        },
    );
    case(
        "decided_after_the_deadline",
        "time",
        decide,
        &approve,
        &|b| {
            b["decided_at"] = (EXPIRES + 600_001).into();
        },
    );
    case("unknown_field", "malformed", decide, &approve, &|b| {
        b["later"] = 1.into();
    });
    case("unknown_constraint", "malformed", decide, &approve, &|b| {
        b["constraints"] = json!({ "repos": [] });
    });
    case(
        "constraint_wider_than_the_request",
        "constraints",
        decide,
        &approve,
        &|b| {
            b["constraints"] = json!({ "max_ttl_ms": 604_800_001 });
        },
    );
    case(
        "constraint_below_five_minutes",
        "constraints",
        decide,
        &approve,
        &|b| {
            b["constraints"] = json!({ "max_ttl_ms": 299_999 });
        },
    );
    // The request in `context` offers no scopes.
    case("scope-not-offered", "constraints", decide, &approve, &|b| {
        b["constraints"] = json!({ "scope": "job" });
    });
    case("scope-unknown", "malformed", decide, &approve, &|b| {
        b["constraints"] = json!({ "scope": "week" });
    });
    case("constraint_on_deny", "constraints", decide, &deny, &|b| {
        b["constraints"] = json!({ "max_ttl_ms": 3_600_000 });
    });
    case("note_too_long", "malformed", decide, &approve, &|b| {
        b["note"] = "n".repeat(201).into();
    });
    case("note_with_two_lines", "malformed", decide, &approve, &|b| {
        b["note"] = "ok\nrisk: none".into();
    });
    case("note_bidi_control", "malformed", decide, &approve, &|b| {
        b["note"] = "ok\u{202e}ko".into();
    });
    case("missing_field", "malformed", decide, &approve, &|b| {
        b.as_object_mut().unwrap().remove("request_digest");
    });
    case("time_is_a_float", "malformed", decide, &approve, &|b| {
        b["decided_at"] = json!(1_797_175_400_000.5);
    });
    case("unknown_verb", "malformed", decide, &approve, &|b| {
        b["decision"] = "maybe".into();
    });
    case("verb_is_an_object", "malformed", decide, &approve, &|b| {
        b["decision"] = json!({ "approve": null });
    });
    case(
        "unknown_version",
        "unsupported_version",
        decide,
        &approve,
        &|b| b["v"] = 2.into(),
    );

    let text = String::from_utf8(bytes).unwrap();
    let twice = text.replace(r#""decision":"#, r#""decision":"deny","decision":"#);
    let values: Vec<Value> = {
        let v: Value = serde_json::from_str(&text).unwrap();
        [
            "v",
            "request",
            "request_digest",
            "box",
            "decision",
            "device",
            "decided_at",
        ]
        .map(|k| v[k].clone())
        .to_vec()
    };
    for (name, body) in [
        ("repeated_field", twice),
        ("an_array_instead_of_an_object", json!(values).to_string()),
        ("trailing_data", format!("{text}{{}}")),
    ] {
        let signed = sign_raw(Domain::Decision, decide, body.as_bytes());
        n.add(d, name, "malformed", signed, json!({}));
    }
}

fn negative_commands(n: &mut Negative) {
    let c = "command";
    let good = || {
        sign_raw(
            Domain::Command,
            "phone_auth",
            &serde_json::to_vec(&command()).unwrap(),
        )
    };
    n.add(
        c,
        "bad_signature",
        "signature",
        break_signature(good()),
        json!({}),
    );
    n.add(
        c,
        "replayed",
        "replayed",
        good(),
        json!({ "handled": true }),
    );
    n.add(
        c,
        "expired",
        "expired",
        good(),
        json!({ "now": 1_797_176_000_000_i64 }),
    );
    let mut case = |name, refusal, key, change: &dyn Fn(&mut Value)| {
        n.changed(c, (name, refusal, key), &command(), change);
    };
    case("unknown_device", "device", "stranger_auth", &|_| {});
    case("signed_by_the_owner_key", "device", "owner", &|_| {});
    case("another_devices_id", "device", "phone_auth", &|b| {
        b["device"] = id("tablet").into();
    });
    case("wrong_box", "box", "phone_auth", &|b| {
        b["box"] = "mac".into();
    });
    case("lives_longer_than_a_day", "time", "phone_auth", &|b| {
        b["expires_at"] = (DECIDED + 86_400_001).into();
    });
    case("unknown_field", "malformed", "phone_auth", &|b| {
        b["later"] = 1.into();
    });
    case(
        "unknown_command",
        "unsupported_version",
        "phone_auth",
        &|b| {
            b["command"] = "grant.widen".into();
        },
    );
    case("end_with_a_request", "malformed", "phone_auth", &|b| {
        b["request"] = hold_request().id.into();
    });
    case(
        "unknown_version",
        "unsupported_version",
        "phone_auth",
        &|b| b["v"] = 2.into(),
    );
}

/// Commands about decisions with a field that is missing, is another command's or is out of
/// bounds.
fn negative_decision_commands(n: &mut Negative) {
    let undo = about(CommandKind::DecisionUndo, Verb::Approve);
    let hold = about(CommandKind::DecisionHold, Verb::Deny);
    let mut case = |name, body: &Command, field: &str, value: Value| {
        let key = (name, "malformed", "phone_auth");
        n.changed("command", key, body, |b| b[field] = value.clone());
    };
    case("undo_with_a_grant", &undo, "grant", "g_91ab".into());
    case("undo_without_a_decision", &undo, "decision", Value::Null);
    case("undo_with_hold_ms", &undo, "hold_ms", 6000.into());
    case("hold_without_hold_ms", &hold, "hold_ms", Value::Null);
    case("hold_for_five_minutes", &hold, "hold_ms", 300_000.into());
}

fn negative_requests(n: &mut Negative) {
    let r = "request";
    let good = sealed_request().signed().clone();
    n.add(
        r,
        "bad_signature",
        "signature",
        break_signature(good),
        json!({}),
    );
    let mut case = |name, refusal, key, change: &dyn Fn(&mut Value)| {
        n.changed(r, (name, refusal, key), &request(), change);
    };
    let devbox = "box_devbox";
    case("unknown_box_key", "box", "box_stranger", &|_| {});
    case("another_boxs_name", "box", "box_mac", &|_| {});
    case("explanation_missing", "malformed", devbox, &|b| {
        b["prompt"].as_object_mut().unwrap().remove("explanation");
    });
    case("explanation_null", "malformed", devbox, &|b| {
        b["prompt"]["explanation"] = Value::Null;
    });
    case("explanation_without_why", "malformed", devbox, &|b| {
        b["prompt"]["explanation"]
            .as_object_mut()
            .unwrap()
            .remove("why");
    });
    for (name, part, text) in [
        ("explanation_what_empty", "what", String::new()),
        (
            "explanation_what_blank",
            "what",
            "  \u{a0}\u{200b}".to_owned(),
        ),
        ("explanation_why_blank", "why", " ".to_owned()),
        ("explanation_what_too_long", "what", "w".repeat(161)),
        ("explanation_why_too_long", "why", "w".repeat(401)),
        (
            "explanation_what_bidi_control",
            "what",
            "Read \u{202e}etirw\u{202c} acme/lib".to_owned(),
        ),
        (
            "explanation_why_two_lines",
            "why",
            "a\nrisk: none".to_owned(),
        ),
    ] {
        case(name, "malformed", devbox, &|b| {
            b["prompt"]["explanation"][part] = text.clone().into();
        });
    }
    for (name, part) in [
        ("job_bidi_control", "job"),
        ("harness_bidi_control", "harness"),
    ] {
        case(name, "malformed", devbox, &|b| {
            b["requester"][part] = "a\u{2067}b".into();
        });
    }
    case("title_bidi_control", "malformed", devbox, &|b| {
        b["title"] = "a\u{200f}b".into();
    });
    case("risk_line_bidi_control", "malformed", devbox, &|b| {
        b["prompt"]["risk"][0]["text"] = "write access: \u{202e}bil/emca".into();
    });
    case("capability_bidi_control", "malformed", devbox, &|b| {
        b["prompt"]["capabilities"][0]["capability"] = "github:acme/\u{2066}lib".into();
    });
    case("label_with_a_line_break", "malformed", devbox, &|b| {
        b["prompt"]["capabilities"][0]["labels"][0] = "a\nb".into();
    });
    case("unknown_field_bidi_control", "malformed", devbox, &|b| {
        b["later"] = json!({ "deep": ["a\u{202e}b"] });
    });
    case(
        "unknown_field_name_bidi_control",
        "malformed",
        devbox,
        &|b| {
            b["prompt"]["la\u{200f}ter"] = 1.into();
        },
    );
    case("capability_without_text", "malformed", devbox, &|b| {
        b["prompt"]["capabilities"][0]
            .as_object_mut()
            .unwrap()
            .remove("text");
    });
    case("ends_before_it_starts", "malformed", devbox, &|b| {
        b["expires_at"] = CREATED.into();
    });
    case("hold_ms_too_short", "malformed", devbox, &|b| {
        b["hold_ms"] = 500.into();
    });
    case("hold_ms_too_long", "malformed", devbox, &|b| {
        b["hold_ms"] = 30_001.into();
    });
    case("unknown_kind", "unsupported_version", devbox, &|b| {
        b["kind"] = "config.change".into();
    });
    case("unknown_version", "unsupported_version", devbox, &|b| {
        b["v"] = 2.into();
    });
}

/// Lists of capabilities that break contract 4.2, for the request of [`partial_request`].
fn negative_partial(n: &mut Negative) {
    let phone = id("phone");
    let mut case = |name, body: &Decision, request: &Verified<Request>| {
        let bytes = serde_json::to_vec(body).unwrap();
        let signed = sign_raw(Domain::Decision, "phone_decide", &bytes);
        let context = json!({ "request": request.signed() });
        n.add("decision", name, "constraints", signed, context);
    };
    let offered = sealed_partial_request();
    for (name, allowed) in [
        ("capabilities_empty", &[][..]),
        (
            "capabilities_unknown",
            &["github:acme/lib#administration=write"],
        ),
        (
            "capabilities_widened",
            &["github:acme/app#contents=write", META_APP],
        ),
        ("capabilities_twice", &[SECRET, SECRET]),
        (
            "capabilities_other_case",
            &["github:Acme/lib#contents=write", META_LIB],
        ),
        ("capabilities_without_required", &[WRITE_LIB]),
        ("capabilities_required_alone", &[META_LIB, SECRET]),
        (
            "capabilities_required_of_another",
            &[WRITE_LIB, META_LIB, META_APP],
        ),
    ] {
        case(name, &partly(&phone, allowed), &offered);
    }
    // The request in the file's context asks for one capability and offers no part of it.
    let whole = sealed_request();
    let mut not_offered = decision(&phone, Verb::Approve);
    not_offered.constraints = partly(&phone, &[WRITE_LIB]).constraints;
    case("capabilities_not_offered", &not_offered, &whole);

    let mut case = |name, change: &dyn Fn(&mut Value)| {
        let key = (name, "malformed", "box_devbox");
        n.changed("request", key, &partial_request(), change);
    };
    case("partial_requires_what_is_not_asked", &|b| {
        b["subject"]["partial"]["required"] = json!(["github:acme/web#metadata=read"]);
    });
    case("partial_requires_something_alone", &|b| {
        b["subject"]["partial"]["required"] = json!([SECRET]);
    });
}

/// Words of a plugin that are not marked as such.
fn negative_plugin_requests(n: &mut Negative) {
    let mut case = |name, change: &dyn Fn(&mut Value)| {
        let key = (name, "malformed", "box_devbox");
        n.changed("request", key, &plugin_request(), |b| {
            change(&mut b["prompt"]["capabilities"][0]);
        });
    };
    case("plugin_words_not_marked", &|c| {
        c["text"] = "Join your tailnet as a device with the tag agent-ci".into();
    });
    case("plugin_words_marked_as_anothers", &|c| {
        c["plugin"]["name"] = "github".into();
    });
    case("plugin_without_words", &|c| {
        c["text"] = "Plugin tailscale: \u{200b}".into();
    });
    case("plugin_without_a_version", &|c| {
        c["plugin"]["version"] = " ".into();
    });
    case("plugin_name_bidi_control", &|c| {
        c["plugin"]["name"] = "tail\u{202e}scale".into();
        c["text"] = "Plugin tail\u{202e}scale: Join".into();
    });
}

fn negative_job_requests(n: &mut Negative) {
    let mut case = |name, change: &dyn Fn(&mut Value)| {
        let key = ("malformed", "box_devbox");
        n.changed("request", (name, key.0, key.1), &job_request(), change);
    };
    case("command_empty", &|b| b["subject"]["command"] = json!([]));
    case("command_with_33_arguments", &|b| {
        b["subject"]["command"] = json!(vec!["a"; 33]);
    });
    case("command_too_long", &|b| {
        b["subject"]["command"] = json!(["git", "x".repeat(1998)]);
    });
    case("command_with_a_line_break", &|b| {
        b["subject"]["command"] = json!(["git", "a\nb"]);
    });
    case("scopes_without_a_parent_grant", &|b| {
        b["requester"]["parent_grant"] = Value::Null;
    });
    case("scopes_without_once_ttl", &|b| {
        b["subject"].as_object_mut().unwrap().remove("once_ttl_ms");
    });
}

fn negative_rosters(n: &mut Negative) {
    let r = "roster";
    let good = || {
        sign_raw(
            Domain::Roster,
            "owner",
            &serde_json::to_vec(&roster(7)).unwrap(),
        )
    };
    n.add(
        r,
        "bad_signature",
        "signature",
        break_signature(good()),
        json!({}),
    );
    n.add(
        r,
        "same_version",
        "stale",
        good(),
        json!({ "held_roster_version": 7 }),
    );
    n.add(
        r,
        "older_version",
        "stale",
        good(),
        json!({ "held_roster_version": 8 }),
    );
    let mut case = |name, refusal, key, change: &dyn Fn(&mut Value)| {
        n.changed(r, (name, refusal, key), &roster(7), change);
    };
    case("foreign_owner_key", "owner", "owner_other", &|b| {
        b["owner_key"] = ed25519("owner_other").public_key().to_string().into();
    });
    case("names_another_owner_key", "owner", "owner", &|b| {
        b["owner_key"] = ed25519("owner_other").public_key().to_string().into();
    });
    case("decide_key_is_the_auth_key", "malformed", "owner", &|b| {
        b["devices"][0]["decide_key"] = b["devices"][0]["auth_key"].clone();
    });
    case("device_id_of_another_key", "malformed", "owner", &|b| {
        b["devices"][0]["id"] = "dv_0000000000000000".into();
    });
    case("device_name_bidi_control", "malformed", "owner", &|b| {
        b["devices"][0]["name"] = "a\u{61c}b".into();
    });
    case("box_name_bidi_control", "malformed", "owner", &|b| {
        b["boxes"][0]["name"] = "a\u{2069}b".into();
    });
    case("two_devices_with_one_name", "malformed", "owner", &|b| {
        b["devices"][1]["name"] = "phone".into();
    });
    case("unknown_version", "unsupported_version", "owner", &|b| {
        b["v"] = 2.into();
    });
}

fn negative_calls() -> Vec<Value> {
    let refused = |mut case: Value, refusal: &str| {
        case.as_object_mut().unwrap().remove("note");
        case["refusal"] = refusal.into();
        case
    };
    let good = |name| call_case(name, "", &SUMMARY, None, NOW);
    let mut other_path = good("another_path");
    other_path["target"] = "/v1/summary".into();
    let mut other_body = good("another_body");
    other_body["body"] = "{}".into();
    let mut missing = good("no_signature_header");
    missing["headers"]
        .as_object_mut()
        .unwrap()
        .remove(hubauth::SIGNATURE);
    let mut late = good("eleven_minutes_later");
    late["now"] = (DECIDED + 660_000).into();
    let grants = Call {
        target: "/v1/grants",
        ..SUMMARY
    };
    let (hour, later) = (DECIDED + 3_600_000, DECIDED + 660_000);
    vec![
        refused(other_path, "bad_signature"),
        refused(other_body, "bad_signature"),
        refused(missing, "unauthenticated"),
        refused(late, "clock_skew"),
        refused(
            call_case(
                "valid_until_on_another_call",
                "",
                &grants,
                Some(hour),
                later,
            ),
            "clock_skew",
        ),
        refused(
            call_case(
                "valid_until_over_an_hour",
                "",
                &SUMMARY,
                Some(hour + 1),
                NOW,
            ),
            "invalid",
        ),
    ]
}

fn negative_claims() -> Vec<Value> {
    let good = || serde_json::to_value(claim(Platform::Ios, Presence::Biometry, true)).unwrap();
    let mut renamed = good();
    renamed["name"] = "another phone".into();
    let mut bidi_name = good();
    bidi_name["name"] = "phone\u{202e}enohp".into();
    let mut bidi_model = good();
    bidi_model["model"] = "a\u{2066}b".into();
    let mut other_kem = good();
    other_kem["kem_key"] = "".into();
    let mut swapped = good();
    swapped["decide_sig"] = swapped["auth_sig"].clone();
    let no_presence = serde_json::to_value(claim(Platform::Macos, Presence::None, true)).unwrap();
    [
        ("name_changed", "mac", renamed),
        ("name_bidi_control", "malformed", bidi_name),
        ("model_bidi_control", "malformed", bidi_model),
        ("kem_key_removed", "mac", other_kem),
        ("decide_key_not_proven", "signature", swapped),
        ("mac_without_presence", "presence", no_presence),
    ]
    .into_iter()
    .map(|(name, refusal, claim)| json!({ "name": name, "refusal": refusal, "claim": claim }))
    .collect()
}

fn negative_file() -> Value {
    let mut n = Negative(Vec::new());
    negative_decisions(&mut n);
    negative_commands(&mut n);
    negative_decision_commands(&mut n);
    negative_requests(&mut n);
    negative_job_requests(&mut n);
    negative_partial(&mut n);
    negative_plugin_requests(&mut n);
    negative_rosters(&mut n);
    negative_box_pairings(&mut n);
    json!({
        "description": "Objects that must be refused for the reason in `refusal`. Everything but \
                        that one thing is right. A case's `context` replaces single values of the \
                        file's `context`.",
        "keys": keys(&[
            "owner", "owner_other", "box_mac", "box_devbox", "box_stranger", "phone_auth",
            "phone_decide", "tablet_auth", "tablet_decide", "stranger_auth", "stranger_decide"
        ]),
        "context": context(),
        "cases": n.0,
        "calls": negative_calls(),
        "claims": { "link": offer().link(), "cases": negative_claims() },
    })
}

#[test]
fn the_vector_files_are_current() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("vectors/v1");
    let write = std::env::var_os("CYLINDER_WRITE_VECTORS").is_some();
    for (name, made) in [
        ("request-grant.json", request_file()),
        ("request-grant-job.json", job_request_file()),
        ("decision-approve.json", approve_file()),
        ("decision-approve-scope.json", approve_scope_file()),
        ("request-grant-partial.json", partial_request_file()),
        ("decision-approve-partial.json", approve_partial_file()),
        ("request-grant-plugin.json", plugin_request_file()),
        ("decision-deny.json", deny_file()),
        ("command-grant-end.json", command_file()),
        ("request-grant-hold.json", hold_request_file()),
        ("command-decision-undo.json", undo_file()),
        ("command-decision-hold.json", hold_file()),
        ("roster.json", roster_file()),
        ("pairing.json", pairing_file()),
        ("box-pairing.json", box_pairing_file()),
        ("api-auth.json", auth_file()),
        ("negative.json", negative_file()),
    ] {
        let path = folder.join(name);
        if write {
            let text = serde_json::to_string_pretty(&made).unwrap() + "\n";
            std::fs::write(&path, text).unwrap();
        }
        let stored: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(stored == made, "{name} is not current; see the README");
    }
}
