//! Builds and signs the request of a grant that waits for the owner (contract 4.1).
//!
//! Text is cleaned again here, whatever stored it: the contract refuses control, line-separating
//! and bidirectional characters, and a grant must never fail to become a request because of them.

use cylinder_approval::{
    Explanation, Kind, MAX_WHAT_CHARS, MAX_WHY_CHARS, Observed, ObservedVia, Partial, Prompt,
    Request, Requester, Role, Scope, Signed, Subject, Tier, Verified,
};
use serde_json::Value;

use super::refusal_error;
use super::store::Me;
use crate::fsutil;
use crate::grant::{self, Grant, Via};
use crate::kernel::Verdict;
use crate::kernel::prompt::StoredPrompt;
use crate::output::{CyError, CyResult};

/// How many repositories a title names before it counts the rest.
const TITLE_REPOS: usize = 3;

/// `text` as one line the contract accepts: every character it refuses becomes a space.
#[must_use]
pub fn clean(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| {
            let refused = c.is_control()
                || matches!(c,
                    '\u{2028}' | '\u{2029}' | '\u{61c}' | '\u{200e}' | '\u{200f}'
                    | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
            if refused { ' ' } else { c }
        })
        .collect();
    flat.trim().to_owned()
}

/// [`clean`], at most `max` characters, and `fallback` when nothing visible is left.
fn visible(text: &str, max: usize, fallback: &str) -> String {
    let text: String = clean(text).chars().take(max).collect();
    let blank = text.chars().all(|c| {
        c.is_whitespace() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}')
    });
    if blank { fallback.to_owned() } else { text }
}

/// What a grant is, in one line written by cylinder: the profile and the repositories. The job
/// name is the requester's text and stays out.
#[must_use]
pub fn title(grant: &Grant) -> String {
    let profile = visible(&grant.profile, 80, "a grant");
    let repos = &grant.request.repos;
    if repos.is_empty() {
        return profile;
    }
    let named = clean(&repos[..repos.len().min(TITLE_REPOS)].join(", "));
    match repos.len().saturating_sub(TITLE_REPOS) {
        0 => format!("{profile} on {named}"),
        more => format!("{profile} on {named} and {more} more"),
    }
}

/// The stored prompt as the contract has it, with clean text.
fn prompt(stored: &StoredPrompt) -> CyResult<Prompt> {
    let value = serde_json::to_value(stored).map_err(CyError::internal)?;
    let mut prompt: Prompt = serde_json::from_value(value).map_err(CyError::internal)?;
    for c in &mut prompt.capabilities {
        c.text = visible(&c.text, usize::MAX, "a capability cylinder cannot describe");
        for label in &mut c.labels {
            *label = clean(label);
        }
    }
    for risk in &mut prompt.risk {
        risk.text = clean(&risk.text);
    }
    prompt.explanation = Explanation {
        what: visible(
            &prompt.explanation.what,
            MAX_WHAT_CHARS,
            "(no readable text)",
        ),
        why: visible(&prompt.explanation.why, MAX_WHY_CHARS, "(no readable text)"),
    };
    Ok(prompt)
}

fn observed(seen: grant::Observed) -> Observed {
    Observed {
        uid: seen.uid,
        user: seen
            .user
            .map_or_else(|| seen.uid.to_string(), |user| clean(&user)),
        via: match seen.via {
            Via::Lease => ObservedVia::Lease,
            Via::Orchestrator => ObservedVia::Orchestrator,
            Via::Env => ObservedVia::Env,
        },
    }
}

/// Refuses capabilities whose exact text the contract does not allow in a request. Unlike the
/// texts around it, a capability is never changed to fit: the owner approves exactly this string.
///
/// # Errors
///
/// `grant.bad_capability`.
pub fn check_capabilities<'a>(capabilities: impl IntoIterator<Item = &'a String>) -> CyResult<()> {
    match capabilities.into_iter().find(|c| clean(c) != **c) {
        None => Ok(()),
        Some(bad) => Err(CyError::new(
            "grant.bad_capability",
            format!(
                "the capability {} holds control or direction characters, so no request for it can \
                 be signed. Nothing was stored",
                crate::kernel::prompt::quoted(&clean(bad))
            ),
        )
        .exit(crate::output::EXIT_USAGE)
        .hint("fix the profile in cylinder.toml")),
    }
}

/// Builds and signs the request of a pending grant. What a job asks for offers both scopes, and
/// `once_ttl_ms` is how long it lives at most with `once`: every way to use such a grant goes
/// through [`grant::scope`], on this machine and through `cy-priv`. `hold_ms` is how long this box
/// holds a device's decision, 0 for not at all.
///
/// # Errors
///
/// A grant that does not wait for the owner, a capability [`check_capabilities`] refuses, or a
/// request the contract refuses.
pub fn build(
    me: &Me,
    grant: &Grant,
    stored: &StoredPrompt,
    seen: Option<grant::Observed>,
    once_ttl_ms: i64,
    hold_ms: i64,
) -> CyResult<Verified<Request>> {
    let tier = match grant.verdict {
        Verdict::Word => Tier::Word,
        Verdict::Strong => Tier::Strong,
        Verdict::Auto | Verdict::Deny => {
            return Err(CyError::internal(
                "only a grant that needs the owner has a request",
            ));
        }
    };
    check_capabilities(stored.capabilities.iter().map(|c| &c.capability))?;
    let expires_at = grant
        .pending_until
        .ok_or_else(|| CyError::internal("a pending grant without a deadline"))?;
    let from_job = grant.request.parent.is_some();
    let request = Request {
        v: cylinder_approval::VERSION,
        id: format!("ar_{}", fsutil::random_hex(10)),
        kind: Kind::Grant,
        box_name: visible(&me.name, usize::MAX, "box"),
        tier,
        title: title(grant),
        requester: Requester {
            role: match grant.requester {
                crate::kernel::Requester::Job => Role::Job,
                crate::kernel::Requester::Orchestrator => Role::Orchestrator,
            },
            job: Some(clean(&grant.subject)),
            harness: Some(clean(&grant.request.harness)),
            parent_grant: grant.request.parent.as_deref().map(clean),
            observed: seen.map(observed),
        },
        subject: Subject {
            grant: grant.id.clone(),
            profile: Some(clean(&grant.profile)),
            repos: grant.request.repos.iter().map(|r| clean(r)).collect(),
            mode: grant.request.mode.to_string(),
            idle_ttl_ms: grant.request.idle_ttl_ms,
            max_ttl_ms: grant.request.max_ttl_ms,
            command: grant.command.clone(),
            scopes: from_job.then(|| {
                [Scope::Once, Scope::Job]
                    .map(|s| s.as_str().to_owned())
                    .to_vec()
            }),
            once_ttl_ms: from_job.then_some(once_ttl_ms),
            partial: grant.partial.clone().map(|required| Partial { required }),
        },
        prompt: prompt(stored)?,
        created_at: grant.created_at,
        expires_at,
        nonce: fsutil::random_hex(16),
        roster_version: me.roster.version,
        hold_ms: (hold_ms > 0).then_some(hold_ms),
    };
    Signed::seal(&request, &me.key).map_err(refusal_error)
}

/// The capabilities of a grant as `GET /v1/grants` shows them (contract 5.3): from its stored
/// prompt, else worked out from the capability names under the grant's own verdict. `names` is
/// what it has or what was refused; the stored prompt holds both.
pub(super) fn capabilities(grant: &Grant, names: &[String]) -> Value {
    let items = grant::stored_prompt(grant).map_or_else(
        || {
            let decisions: Vec<crate::kernel::Decision> = names
                .iter()
                .map(|c| crate::kernel::Decision {
                    verdict: grant.verdict,
                    capability: Some(c.clone()),
                    floor: None,
                    labels: Vec::new(),
                    reason: None,
                    plugin: grant.plugins.iter().find(|o| o.capability == *c).cloned(),
                })
                .collect();
            crate::kernel::prompt::Prompt::new(&decisions, None, None).capabilities
        },
        |p| {
            let wanted = |c: &crate::kernel::prompt::PromptItem| names.contains(&c.capability);
            p.capabilities.into_iter().filter(wanted).collect()
        },
    );
    serde_json::to_value(items).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaned_text_is_what_the_contract_accepts() {
        for c in [
            '\n', '\t', '\u{85}', '\u{2028}', '\u{61c}', '\u{202e}', '\u{2066}',
        ] {
            assert_eq!(clean(&format!("a{c}b{c}")), "a b");
        }
        assert_eq!(clean("שלום"), "שלום");
        assert_eq!(visible("\u{200b}\n", 9, "x"), "x");
        assert_eq!(visible("abcdef", 3, "x"), "abc");
    }
}
