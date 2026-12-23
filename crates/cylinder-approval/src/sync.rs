//! The body of a box's sync call and the hub's answer (design, "The box sync").

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::keys::is_hex;
use crate::{Body, Domain, JsonText, Refusal, Signed, Verb};

/// The longest wait a sync may ask for.
pub const MAX_WAIT_SECONDS: u32 = 25;

/// Who decided a request (contract 5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DecidedBy {
    /// A device's signature.
    Device,
    /// The owner key's signature.
    OwnerKey,
    /// A presence prompt the box checked itself.
    LocalPresence,
    /// A passphrase the box checked itself.
    LocalPassphrase,
    /// An orchestrator in its own name, for a `word` request; the note is its reason.
    Orchestrator,
    /// The owner's word, relayed by an orchestrator: only in records from before 1.9.
    Quote,
    /// Withdrawn by the requester.
    Requester,
    /// Expired.
    System,
    /// Policy alone.
    Policy,
    /// The guard of an installed plugin, since 1.12. A box says `policy` and names the plugin
    /// beside it, because an older hub refuses a value it does not know.
    Plugin,
}

/// What became of a request on its box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResolutionState {
    /// Still pending: the resolution reports a refused decision.
    Pending,
    /// Approved.
    Approved,
    /// Denied.
    Denied,
    /// Expired.
    Expired,
    /// Withdrawn by the requester.
    Withdrawn,
}

/// A decision the box refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusalReport {
    /// [`Refusal::code`].
    pub code: String,
    /// For people.
    pub message: String,
    /// When.
    pub at: i64,
    /// The device the decision named, if any.
    pub device: Option<String>,
}

/// What happened to a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    /// The request's id.
    pub request: String,
    /// Its state on the box.
    pub state: ResolutionState,
    /// Who decided it.
    pub decided_by: Option<DecidedBy>,
    /// The device, when one decided.
    pub device: Option<String>,
    /// When.
    pub at: i64,
    /// The owner's note, or the reason of an orchestrator that decided.
    pub note: Option<String>,
    /// The last decision the box refused.
    pub refusal: Option<RefusalReport>,
    /// The signed decision, when the owner key made it. The hub has a device's decision already.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed: Option<Signed>,
    /// The decision the box holds, with the state [`ResolutionState::Pending`] (since 1.14). An
    /// older hub reads past a pending resolution without a refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<Held>,
    /// The decision a device took back, with the state [`ResolutionState::Pending`] (since 1.14).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undone: Option<Undone>,
}

/// A device's decision that a box holds. The times are the box's clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    /// Its digest.
    pub decision: String,
    /// Yes or no.
    pub verb: Verb,
    /// The device that decided.
    pub device: String,
    /// When the box took it.
    pub at: i64,
    /// When it counts.
    pub until: i64,
    /// The owner's note.
    pub note: Option<String>,
}

/// A decision that was taken back while a box held it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Undone {
    /// Its digest.
    pub decision: String,
    /// The device that took it back.
    pub device: String,
    /// When, by the box's clock.
    pub at: i64,
}

/// One audit record, as the box stores it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditRecord {
    /// Its number.
    pub seq: i64,
    /// When.
    pub at: i64,
    /// The plugin.
    pub plugin: String,
    /// The action.
    pub action: String,
    /// The subject.
    pub subject: String,
    /// The details, as the exact text the hash covers.
    pub data: JsonText,
    /// The hash of the record before.
    pub prev_hash: String,
    /// Its hash.
    pub hash: String,
}

/// New audit records.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Audit {
    /// The last record the hub acknowledged.
    pub after: i64,
    /// The records after it.
    pub records: Vec<AuditRecord>,
}

/// What a box did with a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandState {
    /// Done.
    Applied,
    /// The grant was over already.
    AlreadyEnded,
    /// Refused.
    Refused,
    /// It came too late.
    Expired,
}

/// The result of a command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandResult {
    /// The command's id.
    pub id: String,
    /// What happened.
    pub state: CommandState,
    /// When.
    pub at: i64,
    /// Why, when it was refused.
    pub message: Option<String>,
}

/// A wait for a decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wait {
    /// The request.
    pub request: String,
    /// At most [`MAX_WAIT_SECONDS`].
    pub seconds: u32,
    /// The digest of the decision the box holds for it (since 1.14): the wait then ends with
    /// another decision or a command about the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holding: Option<String>,
}

/// How much of what waits for the box the answer may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncScope {
    /// Only decisions, and commands about decisions, for requests this body names in `requests`,
    /// `resolutions` or `wait`, and no other command: a job carries the answer, and it must not see
    /// what others asked for.
    Requests,
}

/// What a box hands to the hub, signed by the box key as one body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncBody {
    /// The version, 1.
    pub v: u64,
    /// The box.
    #[serde(rename = "box")]
    pub box_name: String,
    /// When.
    pub time: i64,
    /// 32 hex characters; the hub takes each once.
    pub nonce: String,
    /// The roster version the box holds.
    pub roster_version: u64,
    /// New requests, each signed on its own.
    pub requests: Vec<Signed>,
    /// What happened to requests.
    pub resolutions: Vec<Resolution>,
    /// Changed grants, as rows of `GET /v1/grants` (contract 5.3).
    pub grants: Vec<Value>,
    /// New audit records.
    pub audit: Audit,
    /// Results of commands.
    pub commands: Vec<CommandResult>,
    /// Wait for a decision on this request.
    pub wait: Option<Wait>,
    /// Narrows the answer; absent, it holds everything that waits for the box.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<SyncScope>,
}

impl Body for SyncBody {
    const DOMAIN: Domain = Domain::BoxSync;
    // Audit data may hold any text; requests are checked when they are opened.
    const PLAIN_TEXT: bool = false;

    fn validate(&self) -> Result<(), Refusal> {
        if !is_hex(&self.nonce, 32) {
            Err(Refusal::malformed("`nonce` is not 32 hex characters"))
        } else if self
            .wait
            .as_ref()
            .is_some_and(|w| w.seconds > MAX_WAIT_SECONDS)
        {
            Err(Refusal::malformed("`wait.seconds` is above 25"))
        } else {
            Ok(())
        }
    }
}

/// What the hub stored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Acked {
    /// The last audit record.
    pub audit_seq: i64,
    /// Request ids.
    pub requests: Vec<String>,
    /// Request ids whose resolution was stored.
    pub resolutions: Vec<String>,
    /// Command ids whose result was stored.
    pub commands: Vec<String>,
}

/// A decision on its way to the box.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionDelivery {
    /// The request it is for, as the hub says.
    pub request: String,
    /// The decision.
    pub signed: Signed,
}

/// A request or a grant snapshot the hub did not take.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusedRequest {
    /// The id the request gives itself; `None` when it cannot be read, or for a grant.
    #[serde(default)]
    pub request: Option<String>,
    /// The grant whose snapshot this is about; `None` for a request.
    #[serde(default)]
    pub grant: Option<String>,
    /// An error code of contract 5.2, such as `rate_limited` or `invalid`.
    pub code: String,
    /// For people.
    pub message: String,
    /// When to try again; `None` when the same request will be refused again.
    #[serde(default)]
    pub retry_after_ms: Option<i64>,
}

/// The hub's answer. It is not signed: the box checks each signed object in it, the roster
/// first, then decisions, then commands about decisions, then the others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncAnswer {
    /// What need not be sent again.
    pub acked: Acked,
    /// Requests and grants the hub did not take.
    #[serde(default)]
    pub refused: Vec<RefusedRequest>,
    /// A newer roster, if there is one.
    pub roster: Option<Signed>,
    /// Decisions.
    pub decisions: Vec<DecisionDelivery>,
    /// Commands.
    pub commands: Vec<Signed>,
    /// The hub's clock.
    pub time: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::soft::ed25519_from_seed;

    #[test]
    fn a_sync_body_keeps_the_audit_text_byte_for_byte() {
        let text = r#"{"z": 1.50,"a":[true, null]}"#;
        let body = SyncBody {
            v: 1,
            box_name: "devbox".into(),
            time: 1,
            nonce: "0".repeat(32),
            roster_version: 1,
            requests: vec![],
            resolutions: vec![],
            grants: vec![serde_json::json!({ "id": "g_1" })],
            audit: Audit {
                after: 0,
                records: vec![AuditRecord {
                    seq: 1,
                    at: 1,
                    plugin: "p".into(),
                    action: "a".into(),
                    subject: "s".into(),
                    data: JsonText::new(text.into()).unwrap(),
                    prev_hash: "0".into(),
                    hash: "1".into(),
                }],
            },
            commands: vec![],
            wait: Some(Wait {
                request: "ar_1".into(),
                seconds: MAX_WAIT_SECONDS,
                holding: None,
            }),
            scope: None,
        };
        let key = ed25519_from_seed(&[1; 32]);
        let read = Signed::seal(&body, &key).unwrap();
        assert_eq!(*read, body);
        assert_eq!(read.audit.records[0].data.as_str(), text);

        let mut longer = body;
        longer.wait = Some(Wait {
            request: "ar_1".into(),
            seconds: MAX_WAIT_SECONDS + 1,
            holding: None,
        });
        assert_eq!(Signed::seal(&longer, &key).unwrap_err().code(), "malformed");
    }

    #[test]
    fn an_unknown_scope_is_refused() {
        let body = |scope: &str| {
            format!(
                r#"{{"v":1,"box":"devbox","time":1,"nonce":"{}","roster_version":1,"requests":[],"resolutions":[],"grants":[],"audit":{{"after":0,"records":[]}},"commands":[],"wait":null{scope}}}"#,
                "0".repeat(32)
            )
        };
        let read = |scope: &str| SyncBody::parse(body(scope).as_bytes());
        let full = read("").unwrap();
        assert_eq!(full.scope, None);
        assert_eq!(serde_json::to_string(&full).unwrap(), body(""));
        let scoped = read(r#","scope":"requests""#).unwrap();
        assert_eq!(scoped.scope, Some(SyncScope::Requests));
        for bad in [
            r#""all""#,
            r#""""#,
            "1",
            r#"["requests"]"#,
            r#"{"requests":null}"#,
        ] {
            let refused = read(&format!(r#","scope":{bad}"#)).unwrap_err();
            assert_eq!(refused.code(), "malformed", "{bad}");
        }
    }

    #[test]
    fn the_later_fields_may_be_left_out() {
        let text = r#"{"request":"ar_1","state":"approved","decided_by":"owner-key","device":null,"at":1,"note":null,"refusal":null}"#;
        let read: Resolution = serde_json::from_str(text).unwrap();
        assert_eq!(read.signed, None);
        assert_eq!(serde_json::to_string(&read).unwrap(), text);

        let text = r#"{"acked":{"audit_seq":0,"requests":[],"resolutions":[],"commands":[]},"roster":null,"decisions":[],"commands":[],"time":1}"#;
        let read: SyncAnswer = serde_json::from_str(text).unwrap();
        assert_eq!(read.refused, []);
    }

    /// What a hub from before 1.14 reads of a resolution.
    #[derive(Debug, PartialEq, Deserialize)]
    struct Before {
        request: String,
        state: ResolutionState,
        refusal: Option<RefusalReport>,
    }

    #[test]
    fn a_held_report_reads_as_pending_without_the_new_fields() {
        let mut report = Resolution {
            request: "ar_1".into(),
            state: ResolutionState::Pending,
            decided_by: None,
            device: None,
            at: 1,
            note: None,
            refusal: None,
            signed: None,
            held: Some(Held {
                decision: "sha256:0".into(),
                verb: Verb::Approve,
                device: "dv_1".into(),
                at: 1,
                until: 6001,
                note: None,
            }),
            undone: None,
        };
        let check = |report: &Resolution| {
            let text = serde_json::to_string(report).unwrap();
            assert_eq!(&serde_json::from_str::<Resolution>(&text).unwrap(), report);
            // Pending and no refusal: an older hub changes nothing.
            let before: Before = serde_json::from_str(&text).unwrap();
            assert_eq!(before.state, ResolutionState::Pending);
            assert_eq!(before.refusal, None);
            text
        };
        assert!(check(&report).contains(r#""held":{"decision":"sha256:0","verb":"approve""#));
        report.held = None;
        report.undone = Some(Undone {
            decision: "sha256:0".into(),
            device: "dv_1".into(),
            at: 2,
        });
        assert!(check(&report).contains(r#""undone":{"#));
        report.undone = None;
        let text = check(&report);
        assert!(!text.contains("held") && !text.contains("undone"));

        let wait = |text: &str| serde_json::from_str::<Wait>(text).unwrap().holding;
        assert_eq!(wait(r#"{"request":"ar_1","seconds":1}"#), None);
        let holding = wait(r#"{"request":"ar_1","seconds":1,"holding":"sha256:0"}"#);
        assert_eq!(holding.as_deref(), Some("sha256:0"));
    }

    #[test]
    fn decided_by_names() {
        let name = |by| serde_json::to_value(by).unwrap();
        assert_eq!(name(DecidedBy::OwnerKey), "owner-key");
        assert_eq!(name(DecidedBy::Orchestrator), "orchestrator");
        assert_eq!(name(DecidedBy::LocalPassphrase), "local-passphrase");
    }
}
