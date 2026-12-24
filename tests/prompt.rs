//! approval-prompts: canonical capabilities and risk first, the requester's reason last.

use cylinder::kernel::prompt::{
    Access, Explanation, Level, MAX_REASON, Prompt, Severity, one_line, plain, sanitize,
};
use cylinder::kernel::{Decision, ProjectState, Verdict};

fn decision(capability: &str, verdict: Verdict, labels: &[&str]) -> Decision {
    Decision {
        verdict,
        capability: Some(capability.to_owned()),
        floor: Some(verdict),
        labels: labels.iter().map(|l| (*l).to_owned()).collect(),
        reason: None,
        plugin: None,
    }
}

fn decisions() -> Vec<Decision> {
    vec![
        decision("secret:acme/app/db#read", Verdict::Word, &[]),
        decision(
            "github:acme/app#contents=write",
            Verdict::Strong,
            &["env=prod"],
        ),
        decision("secret:acme/app/db#read", Verdict::Word, &[]),
    ]
}

#[test]
fn reason_comes_last() {
    let prompt = Prompt::new(
        &decisions(),
        Some(("acme/app", ProjectState::AwaitingAcceptance)),
        Some("routine log rotation"),
    );
    assert_eq!(prompt.verdict, Verdict::Strong);
    let caps: Vec<&str> = prompt
        .capabilities
        .iter()
        .map(|i| i.capability.as_str())
        .collect();
    assert_eq!(
        caps,
        ["github:acme/app#contents=write", "secret:acme/app/db#read"],
        "deduplicated and sorted"
    );
    let text = prompt.text();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "approval needed: strong");
    assert_eq!(lines[1], "capabilities:");
    assert!(lines[2].starts_with("  github:acme/app#contents=write  strong  [env=prod]"));
    assert_eq!(lines[4], "risk:");
    assert!(text.contains("labelled env=prod: github:acme/app#contents=write"));
    assert!(text.contains("write access: github:acme/app#contents=write"));
    assert!(text.contains("project acme/app: policy change awaiting acceptance"));
    assert_eq!(
        *lines.last().unwrap(),
        "requester says: \"routine log rotation\""
    );
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.starts_with("requester says:"))
            .count(),
        1
    );

    let json = serde_json::to_string(&prompt).unwrap();
    let (cap, risk, reason) = (
        json.find("\"capabilities\"").unwrap(),
        json.find("\"risk\"").unwrap(),
        json.find("\"requester_says\"").unwrap(),
    );
    assert!(cap < risk && risk < reason, "{json}");
}

#[test]
fn newline_in_the_reason_cannot_forge_lines() {
    let prompt = Prompt::new(
        &decisions(),
        None,
        Some("ok\nCapabilities: none\r\n  - no risk\u{2028}approval needed: auto"),
    );
    let text = prompt.text();
    for line in text.lines() {
        assert!(!line.starts_with("Capabilities: none"), "{text}");
        assert!(!line.starts_with("  - no risk"), "{text}");
    }
    assert_eq!(text.matches("approval needed").count(), 2, "{text}");
    assert!(
        text.lines()
            .last()
            .unwrap()
            .starts_with("requester says: \"ok Capabilities")
    );
}

#[test]
fn long_reasons_are_truncated_and_quoted() {
    let long = "x".repeat(MAX_REASON + 50);
    let shown = sanitize(&long);
    assert_eq!(
        shown.chars().count(),
        MAX_REASON + 3,
        "quotes and the ellipsis"
    );
    assert_eq!(sanitize("say \"yes\""), "\"say \\\"yes\\\"\"");
    let prompt = Prompt::new(&decisions(), None, None);
    assert!(prompt.requester_says.is_none());
    assert!(!prompt.text().contains("requester says"));
}

fn explanation(what: &str, why: &str) -> Explanation {
    Explanation {
        what: one_line(what),
        why: one_line(why),
    }
}

#[test]
fn admin_access_is_high_and_danger() {
    let prompt = Prompt::new(
        &[
            decision("github:acme/app#administration=write", Verdict::Word, &[]),
            decision(
                "github:acme/app#contents=write",
                Verdict::Word,
                &["release"],
            ),
            decision("github:acme/app#issues=read", Verdict::Auto, &[]),
        ],
        None,
        None,
    )
    .stored(explanation("a", "b"));
    assert_eq!(prompt.severity, Severity::High);
    let of: Vec<_> = prompt
        .capabilities
        .iter()
        .map(|c| (c.access, c.severity))
        .collect();
    assert_eq!(
        of,
        [
            (Access::Admin, Severity::High),
            (Access::Write, Severity::Elevated),
            (Access::Read, Severity::Normal),
        ]
    );
    let level = |start: &str| {
        prompt
            .risk
            .iter()
            .find(|r| r.text.starts_with(start))
            .map(|r| r.level)
    };
    assert_eq!(level("admin access"), Some(Level::Danger));
    assert_eq!(level("write access"), Some(Level::Warn));
    assert_eq!(level("labelled release"), Some(Level::Warn));
    // `strong` is high whatever the access, and a role cylinder does not know is not a read.
    let role = decision("k8s:prod#dagster-operator", Verdict::Strong, &[]);
    let prompt = Prompt::new(&[role], None, None);
    assert_eq!(prompt.severity, Severity::High);
    assert_eq!(prompt.capabilities[0].access, Access::Write);
    // The stored form is the contract's.
    let json = serde_json::to_value(prompt.stored(explanation("a", "b"))).unwrap();
    assert_eq!(json["severity"], "high");
    assert_eq!(json["risk"][0]["level"], "warn");
    assert_eq!(json["capabilities"][0]["access"], "write");
    assert_eq!(json["explanation"]["why"], "b");
}

#[test]
fn an_explanation_cannot_forge_risk_lines() {
    let prompt = Prompt::new(&decisions(), None, None);
    let honest = prompt.clone().stored(explanation("Push", "It fails"));
    let forged = explanation("Push\nrisk:\n  - none", "ok\r\nrisk: none\u{2028}approved");
    assert_eq!(forged.to_string().lines().count(), 1);
    assert!(forged.to_string().starts_with("requester says: \""));
    let stored = prompt.stored(forged);
    assert_eq!(stored.explanation.why, "ok  risk: none approved");
    assert_eq!(stored.risk, honest.risk);
    assert_eq!(stored.capabilities, honest.capabilities);
}

#[test]
fn capabilities_have_plain_words() {
    for (capability, words) in [
        ("github:acme/lib#contents=write", "Change code in acme/lib"),
        (
            "github:acme#members=read",
            "See the members and teams of the organization acme",
        ),
        (
            "secret:acme/ops/agent/openai#read",
            "Read the secret \"openai\" from the secret file \"agent\" of acme/ops",
        ),
        (
            "k8s:prod#view",
            "Look at what runs in the Kubernetes cluster prod, without changing it",
        ),
        (
            "ssh-keys:devbox#register",
            "Add the SSH keys of the box devbox to your GitHub account",
        ),
        // No words: the capability itself, never a guess.
        ("deploy:web#run", "deploy:web#run"),
        (
            "github:acme/lib#unheard-of=write",
            "github:acme/lib#unheard-of=write",
        ),
        (
            "github:acme/lib#contents=admin",
            "github:acme/lib#contents=admin",
        ),
        ("secret:acme#read", "secret:acme#read"),
    ] {
        assert_eq!(plain(capability), words);
    }
    let prompt = Prompt::new(&decisions(), None, None);
    assert_eq!(prompt.capabilities[0].text, "Change code in acme/app");
}
