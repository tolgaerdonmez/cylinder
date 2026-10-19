//! approval-prompts: canonical capabilities and risk first, the requester's reason last.

use cylinder::kernel::prompt::{MAX_REASON, Prompt, sanitize};
use cylinder::kernel::{Decision, ProjectState, Verdict};

fn decision(capability: &str, verdict: Verdict, labels: &[&str]) -> Decision {
    Decision {
        verdict,
        capability: Some(capability.to_owned()),
        floor: Some(verdict),
        labels: labels.iter().map(|l| (*l).to_owned()).collect(),
        reason: None,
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
