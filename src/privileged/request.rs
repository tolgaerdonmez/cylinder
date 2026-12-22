//! The `cy-priv` request and response (K-3a).
//!
//! A request is one JSON object on stdin, at most [`MAX_REQUEST`] bytes ([`MAX_SYNC`] for
//! `sync-in`, which carries what the hub answered): `{"v": 1, "op": …}` and the fields that op
//! defines, nothing else. Before it is parsed, every string in it is checked not to look like a
//! path ([`scan`]; the arguments of a `command` may); after, every field is validated by its type ([`Op::validate`]). No field is
//! ever used as a filesystem path.
//!
//! The response is one JSON object on stdout: `{"ok": true, "outcome", "data", "text"}` or
//! `{"ok": false, "error": {"code", "message", "hint"}, "exit"}`.

use cylinder_approval::{Scope, Signed};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::github::Mode;
use crate::output::{CyError, CyResult, EXIT_USAGE, Outcome, Report};

/// The request format version.
pub const VERSION: u64 = 1;
/// The largest request read, in bytes, but for `sync-in`.
pub const MAX_REQUEST: usize = 1 << 20;
/// The largest `sync-in`: the hub takes sync bodies of 8 MiB and the carrier answers of 8 MiB, and
/// both travel here in base64.
pub const MAX_SYNC: usize = 24 << 20;

/// The field that holds a command's arguments, as [`scan`] names them.
const COMMAND: &str = "command[";

fn bad(message: impl Into<String>) -> CyError {
    CyError::new("priv.bad_request", message).exit(EXIT_USAGE)
}

/// A request to wait for at the hub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitOn {
    /// The approval request (`ar_…`).
    pub request: String,
    /// How long the hub may hold the call.
    pub seconds: u32,
}

/// One `cy-priv` operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Op {
    /// Request a grant (orchestrator).
    Grant {
        /// The job.
        subject: String,
        /// The profile.
        #[serde(default = "default_profile")]
        profile: String,
        /// `owner/name` repositories.
        #[serde(default)]
        repos: Vec<String>,
        /// The agent harness.
        #[serde(default)]
        harness: Option<String>,
        /// A maximum lifetime such as `3d`.
        #[serde(default)]
        max_ttl: Option<String>,
        /// `user` or `app-bot`.
        #[serde(default)]
        mode: Option<Mode>,
        /// What the requester wants to do; left out when absent, so that an older `cy-priv`
        /// still takes the request.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        what: Option<String>,
        /// Why it needs the access.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
    },
    /// Ask for a grant from inside another one (job).
    Request {
        /// The grant the job runs under.
        parent: String,
        /// That grant's lease.
        lease: String,
        /// The profile.
        #[serde(default = "default_profile")]
        profile: String,
        /// `owner/name` repositories.
        #[serde(default)]
        repos: Vec<String>,
        /// The agent harness.
        #[serde(default)]
        harness: Option<String>,
        /// A maximum lifetime such as `3d`.
        #[serde(default)]
        max_ttl: Option<String>,
        /// `user` or `app-bot`.
        #[serde(default)]
        mode: Option<Mode>,
        /// What the job wants to do.
        #[serde(default)]
        what: Option<String>,
        /// Why it needs the access.
        #[serde(default)]
        why: Option<String>,
        /// The command it needs the access for.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        command: Vec<String>,
    },
    /// Look once whether a pending grant was decided, and issue it when it was approved; the
    /// caller does the waiting (orchestrator, or the job that asked for it).
    WaitState {
        /// The grant.
        grant: String,
        /// The grant the job runs under.
        #[serde(default)]
        parent: Option<String>,
        /// The lease of `parent`.
        #[serde(default)]
        lease: Option<String>,
    },
    /// Deny a pending grant (orchestrator).
    Deny {
        /// The grant.
        grant: String,
        /// A note for the requester.
        #[serde(default)]
        note: Option<String>,
    },
    /// Build a signed sync body for the hub (orchestrator, syncer, or a job for its own requests).
    SyncOut {
        /// The grant the job runs under.
        #[serde(default)]
        parent: Option<String>,
        /// The lease of `parent`.
        #[serde(default)]
        lease: Option<String>,
        /// Hold the call at the hub until this request is decided.
        #[serde(default)]
        wait: Option<WaitOn>,
        /// Try a hub that was away just now.
        #[serde(default)]
        retry: bool,
    },
    /// Take what the hub answered (orchestrator, syncer, or the job that carried the call).
    SyncIn {
        /// The grant the job runs under.
        #[serde(default)]
        parent: Option<String>,
        /// The lease of `parent`.
        #[serde(default)]
        lease: Option<String>,
        /// The body `sync-out` signed.
        sent: Signed,
        /// The hub's answer, base64url; left out when the hub gave none.
        #[serde(default)]
        answer: Option<String>,
    },
    /// Issue an approved grant (orchestrator).
    Resume {
        /// The grant.
        grant: String,
    },
    /// Show a grant (orchestrator, or the job with its lease).
    Show {
        /// The grant.
        grant: String,
        /// The lease of the grant, or of `parent` when that is given.
        #[serde(default)]
        lease: Option<String>,
        /// The grant the job runs under, for a grant that job asked for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
    },
    /// List grants (orchestrator).
    List {},
    /// End a grant (orchestrator, or the job with its lease).
    End {
        /// The grant.
        grant: String,
        /// The lease of the grant, or of `parent` when that is given.
        #[serde(default)]
        lease: Option<String>,
        /// The grant the job runs under, for a grant that job asked for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
    },
    /// Start a worker under a grant: slide it, take note of `--end-on-exit`, hand out the
    /// workspace environment and the run lock (orchestrator, or the job with its lease).
    Run {
        /// The grant.
        grant: String,
        /// The job's lease.
        #[serde(default)]
        lease: Option<String>,
        /// End the grant when the worker exits.
        #[serde(default)]
        end_on_exit: bool,
        /// The caller holds the run lock and starts its command next: this uses the run of a
        /// grant for one run.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        start: bool,
        /// With `start`, the command; empty takes the one the grant names.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        command: Vec<String>,
    },
    /// The token for one account of a grant (job).
    Mint {
        /// The grant.
        grant: String,
        /// The job's lease.
        lease: String,
        /// The account.
        owner: String,
        /// The repository the token is for, when known.
        #[serde(default)]
        repo: Option<String>,
    },
    /// Record pushed refs (job; the pre-push hook).
    Pushed {
        /// The grant.
        grant: String,
        /// The job's lease.
        lease: String,
        /// The hook's input lines.
        refs: String,
    },
    /// A job's granted secret values of one project (job).
    Decrypt {
        /// The grant.
        grant: String,
        /// The job's lease.
        lease: String,
        /// The project (`owner/repo`).
        project: String,
    },
    /// Approve a pending grant: with a reason (orchestrator) or the owner's passphrase at the
    /// terminal.
    Approve {
        /// The grant.
        grant: String,
        /// Why the orchestrator approves a `word` grant, in its own name.
        #[serde(default, alias = "quote")]
        reason: Option<String>,
        /// How long a job gets what it asked for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<Scope>,
        /// The capabilities that are allowed; the others are refused.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        only: Option<Vec<String>>,
    },
    /// Accept a project's policy (owner's passphrase at the terminal).
    Accept {
        /// The project (`owner/repo`).
        project: String,
    },
    /// The lifecycle backstop (anyone).
    Gc {},
    /// Health report (anyone).
    Doctor {
        /// Skip the calls to GitHub.
        #[serde(default)]
        offline: bool,
    },
    /// This box's age recipient, creating its identity if needed (anyone).
    Identity {},
    /// This box's App and user token, never their values (anyone).
    Status {},
    /// A request signed by the owner signing key ([`crate::boxes::Body`]).
    Signed {
        /// The body JSON, hex.
        body: String,
        /// The ed25519 signature over the body bytes, hex.
        signature: String,
    },
}

fn default_profile() -> String {
    "github-worker".to_owned()
}

/// Refuses any string that looks like a path: absolute, starting with `~`, with a `..`
/// segment, or with a NUL. The arguments of a `command` may name paths: a command is stored,
/// compared and audited, never opened or started by `cy-priv`.
///
/// # Errors
///
/// `priv.bad_request` naming the field.
pub fn scan(value: &Value, at: &str) -> CyResult<()> {
    match value {
        Value::String(s) => {
            let looks_like_path = s.contains('\0')
                || !at.starts_with(COMMAND)
                    && (s.starts_with('/')
                        || s.starts_with('~')
                        || s.split(['/', '\\']).any(|seg| seg == ".."));
            if looks_like_path {
                return Err(bad(format!(
                    "`{at}` looks like a path; requests carry no paths"
                )));
            }
            Ok(())
        }
        Value::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(i, v)| scan(v, &format!("{at}[{i}]"))),
        Value::Object(map) => map.iter().try_for_each(|(k, v)| {
            scan(&Value::String(k.clone()), at)?;
            scan(v, if at.is_empty() { k } else { at })
        }),
        _ => Ok(()),
    }
}

/// Parses a request: size, JSON, version, path scan, schema and field validation.
///
/// # Errors
///
/// `priv.bad_request` (exit 2).
pub fn parse(bytes: &[u8]) -> CyResult<Op> {
    let larger = |max: usize| bad(format!("the request is larger than {max} bytes"));
    if bytes.len() > MAX_SYNC {
        return Err(larger(MAX_SYNC));
    }
    let mut value: Value =
        serde_json::from_slice(bytes).map_err(|e| bad(format!("the request is not JSON: {e}")))?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| bad("the request is not a JSON object"))?;
    if bytes.len() > MAX_REQUEST && object.get("op").and_then(Value::as_str) != Some("sync-in") {
        return Err(larger(MAX_REQUEST));
    }
    match object.remove("v").and_then(|v| v.as_u64()) {
        Some(VERSION) => {}
        _ => return Err(bad(format!("the request needs \"v\": {VERSION}"))),
    }
    scan(&value, "")?;
    let op: Op = serde_json::from_value(value).map_err(|e| bad(e.to_string()))?;
    op.validate()?;
    Ok(op)
}

/// Serializes a request with its version.
#[must_use]
pub fn encode(op: &Op) -> Vec<u8> {
    let mut value = serde_json::to_value(op).unwrap_or(Value::Null);
    if let Some(object) = value.as_object_mut() {
        object.insert("v".to_owned(), json!(VERSION));
    }
    serde_json::to_vec(&value).unwrap_or_default()
}

/// A grant id: `g_` and 16 lowercase hex characters.
///
/// # Errors
///
/// `priv.bad_request`.
pub fn check_grant(id: &str) -> CyResult<()> {
    let ok = id
        .strip_prefix("g_")
        .is_some_and(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    if ok {
        Ok(())
    } else {
        Err(bad(format!("`{id}` is not a grant id")))
    }
}

/// An approval request id: `ar_` and lowercase letters or digits.
fn check_request(id: &str) -> CyResult<()> {
    let ok = id.strip_prefix("ar_").is_some_and(|r| {
        (1..=64).contains(&r.len())
            && r.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    });
    if ok {
        Ok(())
    } else {
        Err(bad(format!("`{id}` is not an approval request id")))
    }
}

/// A job's proof: its grant and that grant's lease, both or neither.
fn check_job(parent: Option<&String>, lease: Option<&String>) -> CyResult<()> {
    match (parent, lease) {
        (Some(parent), Some(lease)) => {
            check_grant(parent)?;
            check_lease(lease)
        }
        (None, None) => Ok(()),
        _ => Err(bad("`parent` and `lease` go together")),
    }
}

/// A lease: 64 hex characters.
///
/// # Errors
///
/// `priv.bad_request`.
pub fn check_lease(lease: &str) -> CyResult<()> {
    if lease.len() == 64 && lease.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(bad("the lease is not 64 hex characters"))
    }
}

fn check_owner(owner: &str) -> CyResult<()> {
    let ok = !owner.is_empty()
        && owner.len() <= 39
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(bad(format!("`{owner}` is not a GitHub account name")))
    }
}

fn check_repo(repo: &str) -> CyResult<()> {
    let (owner, name) = repo
        .split_once('/')
        .ok_or_else(|| bad(format!("`{repo}` is not an owner/name repository")))?;
    check_owner(owner)?;
    let ok = !name.is_empty()
        && name.len() <= 100
        && name != "."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(bad(format!("`{repo}` is not an owner/name repository")))
    }
}

fn check_name(what: &str, name: &str) -> CyResult<()> {
    cylinder_core::Name::new(name)
        .map(|_| ())
        .map_err(|e| bad(format!("{what}: {e}")))
}

fn check_hex(what: &str, text: &str) -> CyResult<()> {
    if !text.is_empty()
        && text.len().is_multiple_of(2)
        && text.bytes().all(|b| b.is_ascii_hexdigit())
    {
        Ok(())
    } else {
        Err(bad(format!("`{what}` is not hex")))
    }
}

impl Op {
    /// The op's name.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Grant { .. } => "grant",
            Self::Request { .. } => "request",
            Self::WaitState { .. } => "wait-state",
            Self::Deny { .. } => "deny",
            Self::SyncOut { .. } => "sync-out",
            Self::SyncIn { .. } => "sync-in",
            Self::Resume { .. } => "resume",
            Self::Show { .. } => "show",
            Self::List {} => "list",
            Self::End { .. } => "end",
            Self::Run { .. } => "run",
            Self::Mint { .. } => "mint",
            Self::Pushed { .. } => "pushed",
            Self::Decrypt { .. } => "decrypt",
            Self::Approve { .. } => "approve",
            Self::Accept { .. } => "accept",
            Self::Gc {} => "gc",
            Self::Doctor { .. } => "doctor",
            Self::Identity {} => "identity",
            Self::Status {} => "status",
            Self::Signed { .. } => "signed",
        }
    }

    /// Validates every field by its type.
    ///
    /// # Errors
    ///
    /// `priv.bad_request` naming the field.
    #[allow(clippy::too_many_lines)] // one match: each op and the check of its fields
    pub fn validate(&self) -> CyResult<()> {
        let lease = |l: Option<&String>| l.map_or(Ok(()), |l| check_lease(l));
        // `what` and `why` are flattened and limited where they are stored, by the same code as
        // `cy grant`.
        let wanted =
            |profile: &str, repos: &[String], harness: Option<&String>, ttl: Option<&String>| {
                check_name("profile", profile)?;
                repos.iter().try_for_each(|r| check_repo(r))?;
                if let Some(h) = harness {
                    check_name("harness", h)?;
                }
                ttl.map_or(Ok(()), |t| {
                    crate::clock::parse_duration(t).map(drop).map_err(bad)
                })
            };
        match self {
            Self::Grant {
                subject,
                profile,
                repos,
                harness,
                max_ttl,
                ..
            } => {
                check_name("subject", subject)?;
                wanted(profile, repos, harness.as_ref(), max_ttl.as_ref())
            }
            Self::Request {
                parent,
                lease,
                profile,
                repos,
                harness,
                max_ttl,
                ..
            } => {
                check_job(Some(parent), Some(lease))?;
                wanted(profile, repos, harness.as_ref(), max_ttl.as_ref())
            }
            Self::Resume { grant } | Self::Approve { grant, .. } | Self::Deny { grant, .. } => {
                check_grant(grant)
            }
            Self::WaitState {
                grant,
                parent,
                lease,
            }
            | Self::Show {
                grant,
                parent: parent @ Some(_),
                lease,
            }
            | Self::End {
                grant,
                parent: parent @ Some(_),
                lease,
            } => {
                check_grant(grant)?;
                check_job(parent.as_ref(), lease.as_ref())
            }
            Self::SyncOut {
                parent,
                lease,
                wait,
                ..
            } => {
                check_job(parent.as_ref(), lease.as_ref())?;
                wait.as_ref().map_or(Ok(()), |w| check_request(&w.request))
            }
            // The body and the answer are checked as signed objects.
            Self::SyncIn { parent, lease, .. } => check_job(parent.as_ref(), lease.as_ref()),
            Self::Show {
                grant, lease: l, ..
            }
            | Self::End {
                grant, lease: l, ..
            }
            | Self::Run {
                grant, lease: l, ..
            } => {
                check_grant(grant)?;
                lease(l.as_ref())
            }
            Self::Mint {
                grant,
                lease: l,
                owner,
                repo,
            } => {
                check_grant(grant)?;
                check_lease(l)?;
                check_owner(owner)?;
                repo.as_deref().map_or(Ok(()), check_repo)
            }
            Self::Pushed {
                grant, lease: l, ..
            } => {
                check_grant(grant)?;
                check_lease(l)
            }
            Self::Decrypt {
                grant,
                lease: l,
                project,
            } => {
                check_grant(grant)?;
                check_lease(l)?;
                check_repo(project)
            }
            Self::Accept { project } => check_repo(project),
            Self::Signed { body, signature } => {
                check_hex("body", body)?;
                check_hex("signature", signature)
            }
            Self::List {}
            | Self::Gc {}
            | Self::Doctor { .. }
            | Self::Identity {}
            | Self::Status {} => Ok(()),
        }
    }
}

fn outcome_name(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Ok => "ok",
        Outcome::Problems => "problems",
        Outcome::Pending => "pending",
        Outcome::Denied => "denied",
    }
}

/// The response for a report.
#[must_use]
pub fn report_response(report: &Report) -> Value {
    json!({
        "ok": true,
        "outcome": outcome_name(report.outcome),
        "data": report.json,
        "text": report.text,
    })
}

/// The response for an error.
#[must_use]
pub fn error_response(e: &CyError) -> Value {
    json!({
        "ok": false,
        "error": { "code": e.code, "message": e.message, "hint": e.hint },
        "exit": e.exit,
    })
}

/// Keeps an error code from a response for the life of the process (error codes are a small,
/// fixed set; a client process ends right after rendering one).
fn intern(code: &str) -> &'static str {
    Box::leak(code.to_owned().into_boxed_str())
}

/// Turns a response back into the report or error it carried.
///
/// # Errors
///
/// The carried error, or `priv.bad_response` when the response is malformed.
pub fn read_response(value: &Value) -> CyResult<Report> {
    let malformed = || CyError::new("priv.bad_response", "cy-priv answered something unexpected");
    match value.get("ok").and_then(Value::as_bool) {
        Some(true) => {
            let outcome = match value.get("outcome").and_then(Value::as_str) {
                Some("ok") => Outcome::Ok,
                Some("problems") => Outcome::Problems,
                Some("pending") => Outcome::Pending,
                Some("denied") => Outcome::Denied,
                _ => return Err(malformed()),
            };
            Ok(Report::with(
                outcome,
                value.get("data").cloned().unwrap_or(Value::Null),
                value
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            ))
        }
        Some(false) => {
            let error = value.get("error").ok_or_else(malformed)?;
            let mut e = CyError::new(
                intern(
                    error
                        .get("code")
                        .and_then(Value::as_str)
                        .unwrap_or("priv.error"),
                ),
                error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            )
            .exit(
                value
                    .get("exit")
                    .and_then(Value::as_u64)
                    .and_then(|n| u8::try_from(n).ok())
                    .unwrap_or(crate::output::EXIT_ERROR),
            );
            e.hint = error.get("hint").and_then(Value::as_str).map(str::to_owned);
            Err(e)
        }
        None => Err(malformed()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_str(s: &str) -> CyResult<Op> {
        parse(s.as_bytes())
    }

    #[test]
    fn a_mint_request_parses() {
        let op = parse_str(&format!(
            r#"{{"v":1,"op":"mint","grant":"g_0123456789abcdef","lease":"{}","owner":"acme"}}"#,
            "a".repeat(64)
        ))
        .unwrap();
        assert_eq!(op.name(), "mint");
    }

    #[test]
    fn version_unknown_fields_and_ops_are_refused() {
        for bad in [
            r#"{"op":"gc"}"#,
            r#"{"v":2,"op":"gc"}"#,
            r#"{"v":1,"op":"gc","state_dir":"x"}"#,
            r#"{"v":1,"op":"format-disk"}"#,
            "[1]",
            "not json",
        ] {
            let e = parse_str(bad).unwrap_err();
            assert_eq!(e.code, "priv.bad_request", "{bad}");
            assert_eq!(e.exit, EXIT_USAGE);
        }
    }

    #[test]
    fn paths_are_refused_in_any_field() {
        for bad in [
            r#"{"v":1,"op":"resume","grant":"/etc/passwd"}"#,
            r#"{"v":1,"op":"grant","subject":"../x"}"#,
            r#"{"v":1,"op":"grant","subject":"w1","repos":["acme/../x"]}"#,
            r#"{"v":1,"op":"approve","grant":"g_0123456789abcdef","quote":"~/.ssh/id"}"#,
        ] {
            let e = parse_str(bad).unwrap_err();
            assert!(e.message.contains("path"), "{bad}: {}", e.message);
        }
    }

    #[test]
    fn fields_are_validated_by_type() {
        for bad in [
            r#"{"v":1,"op":"resume","grant":"g_xyz"}"#,
            r#"{"v":1,"op":"grant","subject":"w 1"}"#,
            r#"{"v":1,"op":"grant","subject":"w1","repos":["acme"]}"#,
            r#"{"v":1,"op":"grant","subject":"w1","max_ttl":"forever"}"#,
            r#"{"v":1,"op":"accept","project":"acme"}"#,
            r#"{"v":1,"op":"signed","body":"xyz","signature":"00"}"#,
        ] {
            assert_eq!(
                parse_str(bad).unwrap_err().code,
                "priv.bad_request",
                "{bad}"
            );
        }
    }

    #[test]
    fn oversized_requests_are_refused() {
        let big = format!(r#"{{"v":1,"op":"gc","x":"{}"}}"#, "a".repeat(MAX_REQUEST));
        assert!(parse_str(&big).unwrap_err().message.contains("larger"));
        // What the hub answered may be larger, up to a limit of its own.
        let sync = |n: usize| {
            format!(
                r#"{{"v":1,"op":"sync-in","sent":{{"body_b64":"","sig":"","key":""}},"answer":"{}"}}"#,
                "a".repeat(n)
            )
        };
        assert_eq!(parse_str(&sync(MAX_REQUEST)).unwrap().name(), "sync-in");
        assert!(
            parse_str(&sync(MAX_SYNC))
                .unwrap_err()
                .message
                .contains("larger")
        );
    }

    #[test]
    fn a_job_names_its_grant_and_its_lease() {
        let (g, l) = ("g_0123456789abcdef", "a".repeat(64));
        for op in ["wait-state", "show", "end"] {
            let ask =
                |more: &str| parse_str(&format!(r#"{{"v":1,"op":"{op}","grant":"{g}"{more}}}"#));
            ask("").unwrap();
            ask(&format!(r#","parent":"{g}","lease":"{l}""#)).unwrap();
            for bad in [
                format!(r#","parent":"{g}""#),
                format!(r#","parent":"nope","lease":"{l}""#),
                format!(r#","parent":"{g}","lease":"short""#),
            ] {
                assert_eq!(ask(&bad).unwrap_err().code, "priv.bad_request", "{op}{bad}");
            }
        }
        assert!(parse_str(r#"{"v":1,"op":"request","profile":"p"}"#).is_err());
    }

    #[test]
    fn encode_round_trips() {
        let op = Op::End {
            grant: "g_0123456789abcdef".to_owned(),
            lease: None,
            parent: None,
        };
        assert_eq!(parse(&encode(&op)).unwrap(), op);
    }

    #[test]
    fn responses_round_trip() {
        let report = Report::with(Outcome::Pending, json!({ "a": 1 }), "waiting");
        let back = read_response(&report_response(&report)).unwrap();
        assert_eq!(back.outcome, Outcome::Pending);
        assert_eq!(back.json, json!({ "a": 1 }));
        let e = CyError::new("grant.not_found", "no grant")
            .hint("list them")
            .exit(4);
        let back = read_response(&error_response(&e)).unwrap_err();
        assert_eq!((back.code, back.exit), ("grant.not_found", 4));
        assert_eq!(back.hint.as_deref(), Some("list them"));
    }
}
