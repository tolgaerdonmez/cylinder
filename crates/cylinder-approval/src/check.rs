//! The checks that decide whether a signed object counts.
//!
//! Each check first finds the signer among the keys it trusts, then verifies the signature, and
//! only then reads the body. Nothing unverified is parsed, except base64url.

use crate::pairing::BoxPairing;
use crate::sync::SyncBody;
use crate::{
    Command, CommandKind, Decision, KeyRole, MIN_TTL_CONSTRAINT_MS, OWNER_DEVICE, PublicKey,
    Refusal, Request, Roster, RosterBox, SKEW_MS, Signed, Verb, Verified,
};

/// Accepts a roster signed by the pinned owner key. `held` is the version already held; pass
/// `None` only for the first roster or to read back a stored one.
///
/// # Errors
/// [`Refusal::Owner`] for another signer, [`Refusal::Stale`] unless the version is higher than
/// `held`, and the refusals of [`Signed::open`].
pub fn accept_roster(
    signed: &Signed,
    owner_key: &PublicKey,
    held: Option<u64>,
) -> Result<Verified<Roster>, Refusal> {
    if signed.key != owner_key.to_string() {
        return Err(Refusal::Owner);
    }
    let roster: Verified<Roster> = signed.open(owner_key)?;
    if roster.owner_key != *owner_key {
        return Err(Refusal::Owner);
    }
    match held {
        Some(held) if roster.version <= held => Err(Refusal::Stale {
            held,
            offered: roster.version,
        }),
        _ => Ok(roster),
    }
}

/// Verifies a request under the key its box has on the roster. A box that reads back its own
/// stored request uses [`Signed::open`] with its own key instead.
///
/// # Errors
/// [`Refusal::Box`] when no box on the roster has the key or the body names another box, and
/// the refusals of [`Signed::open`].
pub fn verify_request(signed: &Signed, roster: &Roster) -> Result<Verified<Request>, Refusal> {
    let sender = roster.box_with_key(&signed.key).ok_or(Refusal::Box)?;
    let request: Verified<Request> = signed.open(&sender.key)?;
    if request.box_name == sender.name {
        Ok(request)
    } else {
        Err(Refusal::Box)
    }
}

/// Verifies the body of a box's sync call. The caller refuses a nonce it has seen, and checks
/// each request in the body with [`verify_request`].
///
/// # Errors
/// [`Refusal::Box`] as in [`verify_request`], [`Refusal::Time`] when the call's time is more
/// than ten minutes from `now`, and the refusals of [`Signed::open`].
pub fn check_sync(
    signed: &Signed,
    roster: &Roster,
    now: i64,
) -> Result<Verified<SyncBody>, Refusal> {
    let sender = roster.box_with_key(&signed.key).ok_or(Refusal::Box)?;
    let sync: Verified<SyncBody> = signed.open(&sender.key)?;
    check_box_call(sender, &sync.box_name, sync.time, now)?;
    Ok(sync)
}

/// Verifies the body of a box's pairing call; `path_id` is the pairing id in the URL. The
/// caller refuses a nonce it has seen, and a box that did not open this pairing.
///
/// # Errors
/// As [`check_sync`], and [`Refusal::Malformed`] when the body names another pairing.
pub fn check_box_pairing(
    signed: &Signed,
    roster: &Roster,
    path_id: &str,
    now: i64,
) -> Result<Verified<BoxPairing>, Refusal> {
    let sender = roster.box_with_key(&signed.key).ok_or(Refusal::Box)?;
    let call: Verified<BoxPairing> = signed.open(&sender.key)?;
    check_box_call(sender, &call.box_name, call.time, now)?;
    if call.pairing != path_id {
        return Err(Refusal::malformed("`pairing` is not the id in the path"));
    }
    Ok(call)
}

/// The rules every call of a box shares: it speaks for itself, and its clock is close.
fn check_box_call(sender: &RosterBox, name: &str, time: i64, now: i64) -> Result<(), Refusal> {
    if name != sender.name {
        Err(Refusal::Box)
    } else if now.saturating_sub(time).saturating_abs() > SKEW_MS {
        Err(Refusal::Time)
    } else {
        Ok(())
    }
}

/// Who signed an accepted decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignedBy {
    /// A device on the roster.
    Device {
        /// Its id.
        id: String,
        /// Its name on the roster.
        name: String,
        /// Which key signed.
        key: KeyRole,
    },
    /// The owner key.
    OwnerKey,
}

/// What a decision is checked against.
#[derive(Debug, Clone, Copy)]
pub struct DecisionContext<'a> {
    /// The box's own name. A hub, which checks for the box, passes the request's.
    pub box_name: &'a str,
    /// The roster held now. Its owner key is the one that may sign decisions.
    pub roster: &'a Verified<Roster>,
    /// The stored request.
    pub request: &'a Verified<Request>,
    /// Whether the request is still pending.
    pub pending: bool,
    /// The time now, unix milliseconds.
    pub now: i64,
}

/// A decision that counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedDecision {
    /// The decision, with its signed bytes for the audit record.
    pub decision: Verified<Decision>,
    /// Who made it.
    pub by: SignedBy,
}

/// Decides whether a decision counts (contract 4.2). The caller applies it and marks the
/// request as decided in one transaction: this function cannot know of a decision made
/// between its call and that write.
///
/// # Errors
/// The first [`Refusal`] in this order: signer, signature, form, device, key, box, request,
/// digest, tier, already decided, expired, time, constraints.
pub fn check_decision(
    signed: &Signed,
    context: &DecisionContext<'_>,
) -> Result<AcceptedDecision, Refusal> {
    let DecisionContext {
        box_name,
        roster,
        request,
        pending,
        now,
    } = *context;
    let device = if signed.key == roster.owner_key.to_string() {
        None
    } else {
        Some(roster.signer(&signed.key).ok_or(Refusal::Device)?)
    };
    let key = match device {
        None => &roster.owner_key,
        Some((device, KeyRole::Auth)) => &device.auth_key,
        Some((device, KeyRole::Decide)) => &device.decide_key,
    };
    let decision: Verified<Decision> = signed.open(key)?;

    if decision.device != device.map_or(OWNER_DEVICE, |(d, _)| d.id.as_str()) {
        return Err(Refusal::Device);
    }
    if decision.decision == Verb::Approve && matches!(device, Some((_, KeyRole::Auth))) {
        return Err(Refusal::Presence);
    }
    if decision.box_name != box_name || request.box_name != box_name {
        return Err(Refusal::Box);
    }
    if decision.request != request.id {
        return Err(Refusal::Request);
    }
    if decision.request_digest != request.digest() {
        return Err(Refusal::Digest);
    }
    if device.is_some_and(|(d, _)| !d.may_decide(request.tier)) {
        return Err(Refusal::Tier);
    }
    if !pending {
        return Err(Refusal::Decided);
    }
    if now >= request.expires_at {
        return Err(Refusal::Expired);
    }
    let earliest = request.created_at.saturating_sub(SKEW_MS);
    let latest = request.expires_at.saturating_add(SKEW_MS);
    if !(earliest..=latest).contains(&decision.decided_at) {
        return Err(Refusal::Time);
    }
    if let Some(max_ttl_ms) = decision.max_ttl_ms()
        && !(MIN_TTL_CONSTRAINT_MS..=request.subject.max_ttl_ms).contains(&max_ttl_ms)
    {
        return Err(Refusal::Constraints);
    }
    if decision.scope().is_some_and(|s| !request.subject.offers(s)) {
        return Err(Refusal::Constraints);
    }
    if decision.capabilities().is_some_and(|c| !request.takes(c)) {
        return Err(Refusal::Constraints);
    }

    let by = device.map_or(SignedBy::OwnerKey, |(d, key)| SignedBy::Device {
        id: d.id.clone(),
        name: d.name.clone(),
        key,
    });
    Ok(AcceptedDecision { decision, by })
}

/// What a command is checked against.
#[derive(Debug, Clone, Copy)]
pub struct CommandContext<'a> {
    /// The box's own name. A hub, which checks for the box, passes the command's.
    pub box_name: &'a str,
    /// The roster held now.
    pub roster: &'a Verified<Roster>,
    /// The time now, unix milliseconds.
    pub now: i64,
}

/// A command that counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedCommand {
    /// The command, with its signed bytes for the audit record.
    pub command: Verified<Command>,
    /// The device's id.
    pub device: String,
    /// The device's name on the roster.
    pub device_name: String,
}

/// Decides whether a command counts (contract 4.3). `handled` says whether a command id was
/// handled before; it is asked only about a command with a good signature.
///
/// # Errors
/// The first [`Refusal`] in this order: signer, signature, form and lifetime, device, box,
/// handled before, expired.
pub fn check_command(
    signed: &Signed,
    context: &CommandContext<'_>,
    handled: impl FnOnce(&str) -> bool,
) -> Result<AcceptedCommand, Refusal> {
    let (device, role) = context.roster.signer(&signed.key).ok_or(Refusal::Device)?;
    let command: Verified<Command> = signed.open(match role {
        KeyRole::Auth => &device.auth_key,
        KeyRole::Decide => &device.decide_key,
    })?;
    if command.device != device.id {
        return Err(Refusal::Device);
    }
    if command.box_name != context.box_name {
        return Err(Refusal::Box);
    }
    if handled(&command.id) {
        return Err(Refusal::Replayed);
    }
    if context.now >= command.expires_at {
        return Err(Refusal::Expired);
    }
    Ok(AcceptedCommand {
        command,
        device: device.id.clone(),
        device_name: device.name.clone(),
    })
}

/// Decides whether an accepted command about a decision counts for `request`, whose decision
/// `held` is held by its box or waits for it (contract 4.3). Whether the hold has ended is the
/// box's to say. Without `held` only who sent it for which request is checked.
///
/// # Errors
/// The first [`Refusal`] in this order: a command that is not about a decision, box, request,
/// tier, digest, and [`Refusal::Hold`] for an approval that should be held longer.
pub fn check_decision_command(
    accepted: &AcceptedCommand,
    roster: &Roster,
    request: &Request,
    held: Option<&Verified<Decision>>,
) -> Result<(), Refusal> {
    let command = &accepted.command;
    let Some((about, digest)) = command.about_decision() else {
        return Err(Refusal::malformed("the command is not about a decision"));
    };
    if request.box_name != command.box_name {
        return Err(Refusal::Box);
    }
    if about != request.id {
        return Err(Refusal::Request);
    }
    if !roster
        .device(&accepted.device)
        .is_some_and(|d| d.may_decide(request.tier))
    {
        return Err(Refusal::Tier);
    }
    let Some(held) = held else {
        return Ok(());
    };
    if digest != held.digest() {
        return Err(Refusal::Digest);
    }
    if command.command == CommandKind::DecisionHold && held.decision != Verb::Deny {
        return Err(Refusal::Hold);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::soft::{P256Key, ed25519_from_seed};
    use crate::sync::Audit;
    use crate::{
        Access, Body, BoxKind, Capability, Constraints, Device, Explanation, Hub, Kind, Platform,
        Presence, Prompt, Requester, Role, Scope, Severity, Signer, Subject, Tier, Verdict,
        device_id,
    };

    const T: i64 = 1_797_175_000_000;
    const HOUR: i64 = 3_600_000;

    fn soft(n: u8) -> P256Key {
        P256Key::from_bytes(&[n; 32]).unwrap()
    }

    fn owner() -> ed25519_dalek::SigningKey {
        ed25519_from_seed(&[100; 32])
    }

    fn box_key() -> ed25519_dalek::SigningKey {
        ed25519_from_seed(&[101; 32])
    }

    /// The device whose auth key is `soft(n)` and whose decide key is `soft(n + 1)`.
    fn device(n: u8, presence: Presence, tiers: &[Tier]) -> Device {
        let auth_key = soft(n).public_key();
        Device {
            id: device_id(&auth_key),
            name: format!("device {n}"),
            platform: Platform::Ios,
            auth_key,
            decide_key: soft(n + 1).public_key(),
            kem_key: None,
            presence,
            tiers: tiers.to_vec(),
            added_at: T,
        }
    }

    fn roster_body() -> Roster {
        Roster {
            v: 1,
            version: 7,
            issued_at: T,
            owner_key: owner().public_key(),
            hub: Hub { urls: vec![] },
            boxes: vec![RosterBox {
                name: "devbox".into(),
                key: box_key().public_key(),
                kind: BoxKind::Linux,
                enforced: true,
            }],
            devices: vec![
                device(1, Presence::Biometry, &[Tier::Word, Tier::Strong]),
                device(3, Presence::Biometry, &[Tier::Word]),
                device(5, Presence::None, &[Tier::Word, Tier::Strong]),
            ],
        }
    }

    fn request_body(tier: Tier) -> Request {
        Request {
            v: 1,
            id: "ar_1".into(),
            kind: Kind::Grant,
            box_name: "devbox".into(),
            tier,
            title: "t".into(),
            requester: Requester {
                role: Role::Orchestrator,
                job: None,
                harness: None,
                parent_grant: None,
                observed: None,
            },
            subject: Subject {
                grant: "g_1".into(),
                profile: None,
                repos: vec![],
                mode: "user".into(),
                idle_ttl_ms: HOUR,
                max_ttl_ms: 24 * HOUR,
                command: None,
                scopes: None,
                once_ttl_ms: None,
                partial: None,
            },
            prompt: Prompt {
                severity: Severity::High,
                capabilities: vec![Capability {
                    capability: "c".into(),
                    verdict: Verdict::Strong,
                    labels: vec![],
                    access: Access::Write,
                    severity: Severity::High,
                    text: "words".into(),
                    plugin: None,
                }],
                risk: vec![],
                explanation: Explanation {
                    what: "what".into(),
                    why: "why".into(),
                },
            },
            created_at: T,
            expires_at: T + HOUR,
            nonce: "0".repeat(32),
            roster_version: 7,
            hold_ms: Some(6000),
        }
    }

    struct World {
        roster: Verified<Roster>,
        request: Verified<Request>,
    }

    impl World {
        fn new(tier: Tier) -> Self {
            Self {
                roster: Signed::seal(&roster_body(), &owner()).unwrap(),
                request: Signed::seal(&request_body(tier), &box_key()).unwrap(),
            }
        }

        fn decision(&self, device: &str, decision: Verb) -> Decision {
            Decision {
                v: 1,
                request: self.request.id.clone(),
                request_digest: self.request.digest(),
                box_name: "devbox".into(),
                decision,
                device: device.into(),
                decided_at: T + 1,
                constraints: None,
                note: None,
            }
        }

        fn check(&self, body: &Decision, key: &dyn Signer) -> Result<AcceptedDecision, Refusal> {
            self.check_at(body, key, T + 2)
        }

        fn check_at(
            &self,
            body: &Decision,
            key: &dyn Signer,
            now: i64,
        ) -> Result<AcceptedDecision, Refusal> {
            let context = DecisionContext {
                box_name: "devbox",
                roster: &self.roster,
                request: &self.request,
                pending: true,
                now,
            };
            check_decision(Signed::seal(body, key).unwrap().signed(), &context)
        }
    }

    fn id(n: u8) -> String {
        device_id(&soft(n).public_key())
    }

    #[test]
    fn a_device_and_the_owner_can_decide() {
        let w = World::new(Tier::Strong);
        let accepted = w
            .check(&w.decision(&id(1), Verb::Approve), &soft(2))
            .unwrap();
        assert_eq!(
            accepted.by,
            SignedBy::Device {
                id: id(1),
                name: "device 1".into(),
                key: KeyRole::Decide
            }
        );
        for key in [soft(1), soft(2)] {
            w.check(&w.decision(&id(1), Verb::Deny), &key).unwrap();
        }
        for verb in [Verb::Approve, Verb::Deny] {
            let accepted = w.check(&w.decision(OWNER_DEVICE, verb), &owner()).unwrap();
            assert_eq!(accepted.by, SignedBy::OwnerKey);
        }
    }

    #[test]
    fn a_word_only_device_cannot_approve_strong() {
        let w = World::new(Tier::Strong);
        for verb in [Verb::Approve, Verb::Deny] {
            let refused = w.check(&w.decision(&id(3), verb), &soft(4));
            assert_eq!(refused, Err(Refusal::Tier));
        }
        let w = World::new(Tier::Word);
        w.check(&w.decision(&id(3), Verb::Approve), &soft(4))
            .unwrap();
    }

    #[test]
    fn a_device_without_presence_never_decides_strong() {
        // Even though this roster lists `strong` for it.
        let w = World::new(Tier::Strong);
        let refused = w.check(&w.decision(&id(5), Verb::Approve), &soft(6));
        assert_eq!(refused, Err(Refusal::Tier));
        let w = World::new(Tier::Word);
        w.check(&w.decision(&id(5), Verb::Approve), &soft(6))
            .unwrap();
    }

    #[test]
    fn a_foreign_owner_key_is_refused() {
        let w = World::new(Tier::Strong);
        let body = w.decision(OWNER_DEVICE, Verb::Approve);
        for foreign in [ed25519_from_seed(&[9; 32]), box_key()] {
            assert_eq!(w.check(&body, &foreign), Err(Refusal::Device));
        }
        // A foreign key that claims to be the owner's.
        let mut signed = Signed::seal(&body, &ed25519_from_seed(&[9; 32]))
            .unwrap()
            .signed()
            .clone();
        signed.key = owner().public_key().to_string();
        let context = DecisionContext {
            box_name: "devbox",
            roster: &w.roster,
            request: &w.request,
            pending: true,
            now: T,
        };
        assert_eq!(check_decision(&signed, &context), Err(Refusal::Signature));
        // A device cannot speak as the owner, nor the owner as a device.
        assert_eq!(w.check(&body, &soft(2)), Err(Refusal::Device));
        let as_device = w.decision(&id(1), Verb::Approve);
        assert_eq!(w.check(&as_device, &owner()), Err(Refusal::Device));
    }

    #[test]
    fn a_wider_constraint_is_refused() {
        let w = World::new(Tier::Strong);
        let check = |max_ttl_ms| {
            let mut body = w.decision(&id(1), Verb::Approve);
            body.constraints = Some(Constraints {
                max_ttl_ms,
                ..Constraints::default()
            });
            w.check(&body, &soft(2))
        };
        for good in [MIN_TTL_CONSTRAINT_MS, HOUR, 24 * HOUR] {
            assert_eq!(check(Some(good)).unwrap().decision.max_ttl_ms(), Some(good));
        }
        check(None).unwrap();
        for bad in [
            i64::MIN,
            0,
            MIN_TTL_CONSTRAINT_MS - 1,
            24 * HOUR + 1,
            i64::MAX,
        ] {
            assert_eq!(check(Some(bad)), Err(Refusal::Constraints));
        }
    }

    #[test]
    fn a_scope_the_request_did_not_offer_is_refused() {
        let check = |offered: Option<&[Scope]>, scope| {
            let mut request = request_body(Tier::Strong);
            if let Some(offered) = offered {
                request.requester.parent_grant = Some("g_0".into());
                let names = offered.iter().map(|s| s.as_str().to_owned());
                request.subject.scopes = Some(names.collect());
                request.subject.once_ttl_ms = Some(HOUR);
            }
            let w = World {
                request: Signed::seal(&request, &box_key()).unwrap(),
                ..World::new(Tier::Strong)
            };
            let mut body = w.decision(&id(1), Verb::Approve);
            body.constraints = Some(Constraints {
                scope,
                ..Constraints::default()
            });
            w.check(&body, &soft(2)).map(|a| a.decision.scope())
        };
        let both = [Scope::Once, Scope::Job];
        for scope in [None, Some(Scope::Once), Some(Scope::Job)] {
            assert_eq!(check(Some(&both), scope), Ok(scope));
        }
        assert_eq!(check(None, None), Ok(None));
        for scope in both {
            assert_eq!(check(None, Some(scope)), Err(Refusal::Constraints));
        }
        let refused = check(Some(&[Scope::Once]), Some(Scope::Job));
        assert_eq!(refused, Err(Refusal::Constraints));
    }

    #[test]
    fn times_at_their_edges() {
        let w = World::new(Tier::Strong);
        let mut body = w.decision(&id(1), Verb::Approve);
        w.check_at(&body, &soft(2), T + HOUR - 1).unwrap();
        for late in [T + HOUR, i64::MAX] {
            assert_eq!(w.check_at(&body, &soft(2), late), Err(Refusal::Expired));
        }
        for (decided_at, good) in [
            (T - SKEW_MS, true),
            (T - SKEW_MS - 1, false),
            (T + HOUR + SKEW_MS, true),
            (T + HOUR + SKEW_MS + 1, false),
            (i64::MIN, false),
            (i64::MAX, false),
        ] {
            body.decided_at = decided_at;
            let expected = if good { Ok(()) } else { Err(Refusal::Time) };
            assert_eq!(w.check(&body, &soft(2)).map(|_| ()), expected);
        }
    }

    #[test]
    fn a_decided_request_stays_decided_after_it_expired() {
        let w = World::new(Tier::Strong);
        let body = Signed::seal(&w.decision(&id(1), Verb::Approve), &soft(2)).unwrap();
        let context = DecisionContext {
            box_name: "devbox",
            roster: &w.roster,
            request: &w.request,
            pending: false,
            now: T + 2 * HOUR,
        };
        let refused = check_decision(body.signed(), &context);
        assert_eq!(refused, Err(Refusal::Decided));
        // A stored request of another box is never decided here.
        let elsewhere = DecisionContext {
            box_name: "mac",
            ..context
        };
        let refused = check_decision(body.signed(), &elsewhere);
        assert_eq!(refused, Err(Refusal::Box));
    }

    #[test]
    fn roster_only_forwards_and_only_from_the_owner() {
        let owner_key = owner().public_key();
        let signed = Signed::seal(&roster_body(), &owner()).unwrap();
        for held in [None, Some(0), Some(6)] {
            accept_roster(signed.signed(), &owner_key, held).unwrap();
        }
        for held in [7, 8, u64::MAX] {
            let refused = accept_roster(signed.signed(), &owner_key, Some(held));
            assert_eq!(refused, Err(Refusal::Stale { held, offered: 7 }));
        }
        let other = ed25519_from_seed(&[9; 32]);
        let refused = accept_roster(signed.signed(), &other.public_key(), None);
        assert_eq!(refused, Err(Refusal::Owner));
        // Signed by the owner, but naming another owner key.
        let mut body = roster_body();
        body.owner_key = other.public_key();
        let signed = Signed::seal(&body, &owner()).unwrap();
        let refused = accept_roster(signed.signed(), &owner_key, None);
        assert_eq!(refused, Err(Refusal::Owner));
    }

    #[test]
    fn an_ambiguous_roster_is_refused() {
        let changes: [fn(&mut Roster); 12] = [
            |r| r.version = 0,
            |r| r.owner_key = soft(9).public_key(),
            |r| r.devices[0].decide_key = r.devices[0].auth_key.clone(),
            |r| r.devices[0].decide_key = r.devices[1].auth_key.clone(),
            |r| r.devices[0].decide_key = box_key().public_key(),
            |r| r.devices[0].kem_key = Some(box_key().public_key()),
            |r| r.devices[0].id = "owner".into(),
            |r| r.devices[0].name = r.devices[1].name.clone(),
            |r| r.devices[0].name = "a\nb".into(),
            |r| r.boxes.push(r.boxes[0].clone()),
            |r| r.boxes[0].key = r.owner_key.clone(),
            |r| r.boxes[0].name = String::new(),
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut body = roster_body();
            change(&mut body);
            let refused = Signed::seal(&body, &owner()).unwrap_err();
            assert_eq!(refused.code(), "malformed", "change {i}");
        }
    }

    #[test]
    fn a_command_is_checked_against_roster_box_time_and_history() {
        let w = World::new(Tier::Word);
        let body = Command {
            v: 1,
            id: "cm_1".into(),
            command: CommandKind::GrantEnd,
            box_name: "devbox".into(),
            grant: Some("g_1".into()),
            request: None,
            decision: None,
            hold_ms: None,
            device: id(1),
            issued_at: T,
            expires_at: T + HOUR,
        };
        let check = |body: &Command, key: &dyn Signer, now, handled| {
            let context = CommandContext {
                box_name: "devbox",
                roster: &w.roster,
                now,
            };
            let signed = Signed::seal(body, key).unwrap();
            check_command(signed.signed(), &context, |_| handled).map(|c| c.device_name)
        };
        for key in [soft(1), soft(2)] {
            assert_eq!(check(&body, &key, T, false), Ok("device 1".to_owned()));
        }
        assert_eq!(check(&body, &soft(1), T, true), Err(Refusal::Replayed));
        assert_eq!(
            check(&body, &soft(1), T + HOUR, false),
            Err(Refusal::Expired)
        );
        for foreign in [&soft(3) as &dyn Signer, &soft(9), &owner()] {
            assert_eq!(check(&body, foreign, T, false), Err(Refusal::Device));
        }
        let mut other = body.clone();
        other.box_name = "mac".into();
        assert_eq!(check(&other, &soft(1), T, false), Err(Refusal::Box));
        for lifetime in [-1, 0, crate::MAX_COMMAND_LIFETIME_MS + 1] {
            let mut bad = body.clone();
            bad.expires_at = T + lifetime;
            assert_eq!(Signed::seal(&bad, &soft(1)), Err(Refusal::Time));
        }
    }

    /// Checks a command of the device `n` about `held`, after `change`.
    fn about(
        w: &World,
        held: &Verified<Decision>,
        kind: CommandKind,
        n: u8,
        key: &dyn Signer,
        change: impl Fn(&mut Command),
    ) -> Result<(), Refusal> {
        let mut body = Command {
            v: 1,
            id: "cm_1".into(),
            command: kind,
            box_name: "devbox".into(),
            grant: None,
            request: Some(w.request.id.clone()),
            decision: Some(held.digest()),
            hold_ms: (kind == CommandKind::DecisionHold).then_some(120_000),
            device: id(n),
            issued_at: T,
            expires_at: T + HOUR,
        };
        change(&mut body);
        let context = CommandContext {
            box_name: "devbox",
            roster: &w.roster,
            now: T,
        };
        let accepted = check_command(Signed::seal(&body, key)?.signed(), &context, |_| false)?;
        check_decision_command(&accepted, &w.roster, &w.request, Some(held))
    }

    fn held(w: &World, verb: Verb) -> Verified<Decision> {
        Signed::seal(&w.decision(&id(1), verb), &soft(2)).unwrap()
    }

    #[test]
    fn an_undo_needs_no_presence_and_may_come_from_another_device() {
        let undo = CommandKind::DecisionUndo;
        let mut roster = roster_body();
        roster
            .devices
            .push(device(7, Presence::Biometry, &[Tier::Word, Tier::Strong]));
        let w = World {
            roster: Signed::seal(&roster, &owner()).unwrap(),
            ..World::new(Tier::Strong)
        };
        for verb in [Verb::Approve, Verb::Deny] {
            let held = held(&w, verb);
            for (n, key) in [(1, soft(1)), (1, soft(2)), (7, soft(7))] {
                assert_eq!(about(&w, &held, undo, n, &key, |_| {}), Ok(()));
            }
        }
    }

    #[test]
    fn an_undo_needs_the_tier_of_the_request() {
        let undo = CommandKind::DecisionUndo;
        let w = World::new(Tier::Strong);
        let strong = held(&w, Verb::Approve);
        // A word device, and one without presence although the roster lists `strong` for it.
        for n in [3, 5] {
            let refused = about(&w, &strong, undo, n, &soft(n), |_| {});
            assert_eq!(refused, Err(Refusal::Tier));
        }
        let w = World::new(Tier::Word);
        let word = held(&w, Verb::Deny);
        assert_eq!(about(&w, &word, undo, 3, &soft(3), |_| {}), Ok(()));
    }

    #[test]
    fn an_undo_from_a_strangers_key_is_refused() {
        let w = World::new(Tier::Word);
        let held = held(&w, Verb::Approve);
        for foreign in [&soft(9) as &dyn Signer, &soft(3), &owner(), &box_key()] {
            let refused = about(&w, &held, CommandKind::DecisionUndo, 1, foreign, |_| {});
            assert_eq!(refused, Err(Refusal::Device));
        }
    }

    #[test]
    fn an_undo_names_the_request_and_the_decision() {
        let undo = CommandKind::DecisionUndo;
        let w = World::new(Tier::Word);
        let approval = held(&w, Verb::Approve);
        let denial = held(&w, Verb::Deny);
        let refused = about(&w, &approval, undo, 1, &soft(1), |c| {
            c.decision = Some(denial.digest());
        });
        assert_eq!(refused, Err(Refusal::Digest));
        let refused = about(&w, &approval, undo, 1, &soft(1), |c| {
            c.request = Some("ar_2".into());
        });
        assert_eq!(refused, Err(Refusal::Request));
        let refused = about(&w, &approval, undo, 1, &soft(1), |c| {
            *c = Command {
                command: CommandKind::GrantEnd,
                grant: Some("g_1".into()),
                request: None,
                decision: None,
                ..c.clone()
            };
        });
        assert_eq!(refused.unwrap_err().code(), "malformed");
    }

    #[test]
    fn only_a_denial_is_held_longer() {
        let w = World::new(Tier::Word);
        let hold = |verb| {
            let held = held(&w, verb);
            about(&w, &held, CommandKind::DecisionHold, 1, &soft(1), |_| {})
        };
        assert_eq!(hold(Verb::Deny), Ok(()));
        assert_eq!(hold(Verb::Approve), Err(Refusal::Hold));
    }

    #[test]
    fn only_a_later_denial_of_the_same_device_follows_a_denial() {
        let w = World::new(Tier::Word);
        let first = w.decision(&id(1), Verb::Deny);
        let later = |change: &dyn Fn(&mut Decision)| {
            let mut d = first.clone();
            d.decided_at += 1;
            d.note = Some("use the reader profile".into());
            change(&mut d);
            d.follows(&first)
        };
        assert!(later(&|_| {}));
        assert!(!later(&|d| d.decided_at -= 1));
        assert!(!later(&|d| d.decision = Verb::Approve));
        assert!(!later(&|d| d.device = id(3)));
        // Not over an approval, and the owner key's are never held.
        let approval = w.decision(&id(1), Verb::Approve);
        let mut denial = first.clone();
        denial.decided_at += 1;
        assert!(!denial.follows(&approval));
        let mut owners = w.decision(OWNER_DEVICE, Verb::Deny);
        let held = owners.clone();
        owners.decided_at += 1;
        assert!(!owners.follows(&held));
    }

    #[test]
    fn a_sync_call_is_checked_against_roster_and_time() {
        let roster = roster_body();
        let mut body = SyncBody {
            v: 1,
            box_name: "devbox".into(),
            time: T,
            nonce: "0".repeat(32),
            roster_version: 7,
            requests: vec![],
            resolutions: vec![],
            grants: vec![],
            audit: Audit::default(),
            commands: vec![],
            wait: None,
            scope: None,
        };
        let check = |body: &SyncBody, key: &dyn Signer, now| {
            let signed = Signed::seal(body, key).unwrap();
            check_sync(signed.signed(), &roster, now).map(|_| ())
        };
        check(&body, &box_key(), T + SKEW_MS).unwrap();
        for now in [T + SKEW_MS + 1, i64::MIN, i64::MAX] {
            assert_eq!(check(&body, &box_key(), now), Err(Refusal::Time));
        }
        assert_eq!(check(&body, &owner(), T), Err(Refusal::Box));
        body.box_name = "mac".into();
        assert_eq!(check(&body, &box_key(), T), Err(Refusal::Box));
    }

    /// Hostile bodies: every truncation, every changed byte and every removed field is refused
    /// or read as something else, and nothing panics.
    #[test]
    fn hostile_bodies_never_panic_or_pass_as_the_original() {
        let w = World::new(Tier::Strong);
        let good = Signed::seal(&w.decision(&id(1), Verb::Approve), &soft(2)).unwrap();
        let bytes = good.bytes();
        let key = soft(2).public_key();
        for i in 0..bytes.len() {
            Decision::parse(&bytes[..i]).unwrap_err();
            for replacement in [0, b'"', b'{', b'9', 0xff, bytes[i] ^ 1] {
                if replacement == bytes[i] {
                    continue;
                }
                let mut changed = bytes.to_vec();
                changed[i] = replacement;
                if let Ok(read) = Decision::parse(&changed) {
                    assert_ne!(read, *good);
                }
            }
            let mut signed = good.signed().clone();
            let mut changed = bytes.to_vec();
            changed[i] ^= 1;
            signed.body_b64 = crate::b64_encode(&changed);
            assert_eq!(
                signed.open::<Decision>(&key).unwrap_err(),
                Refusal::Signature
            );
        }
        let whole: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        for field in whole.as_object().unwrap().keys() {
            let mut less = whole.clone();
            less.as_object_mut().unwrap().remove(field);
            let refused = Decision::parse(less.to_string().as_bytes()).unwrap_err();
            assert_eq!(refused.code(), "malformed", "{field}");
        }
        for text in ["", "null", "[]", "1", "\u{feff}{}", "{}{}", "{\"v\":1}"] {
            Decision::parse(text.as_bytes()).unwrap_err();
        }
        let deep = format!("{{\"v\":1,\"x\":{}", "[".repeat(200_000));
        Decision::parse(deep.as_bytes()).unwrap_err();
        Request::parse(deep.as_bytes()).unwrap_err();
    }
}
