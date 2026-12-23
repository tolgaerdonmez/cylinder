//! kernel-invariants: rules no plugin can bypass.

use std::collections::BTreeMap;

use cylinder::kernel::{
    Approval, FactorRecord, Kernel, KernelConfig, KernelError, Layers, ProjectLayer, ProjectRules,
    Rule, RuleSet, Verdict,
};

fn rule(capability: &str, verdict: Verdict, locked: bool) -> Rule {
    let rule = Rule::new(capability, verdict);
    if locked { rule.locked() } else { rule }
}

/// Owner rules, and project `acme/app` rules either accepted as they are or never accepted.
fn layers(owner: Vec<Rule>, project: Option<(Vec<Rule>, bool)>) -> Layers {
    Layers {
        builtin: RuleSet::default(),
        owner: RuleSet::of(owner),
        project: project.map(|(rules, accepted)| {
            let current = ProjectRules {
                rules: RuleSet::of(rules),
                resources: Vec::new(),
                hash: "current".to_owned(),
                present: true,
            };
            ProjectLayer {
                name: "acme/app".to_owned(),
                accepted: accepted.then(|| current.clone()),
                candidate: Ok(current),
            }
        }),
    }
}

fn kernel(layers: Layers) -> Kernel {
    Kernel::new(KernelConfig::default(), layers)
}

fn factor() -> FactorRecord {
    FactorRecord {
        factor: "tty-passphrase".to_owned(),
        verified_at: 1,
    }
}

const CAP: &str = "github:acme/app#contents=write";

#[test]
fn hostile_resource_rejected() {
    let k = kernel(Layers::default());
    let d = k.decide("deploy-box:$(curl x|sh)#run");
    assert_eq!(d.verdict, Verdict::Deny);
    assert!(d.reason.unwrap().contains("invalid capability"));
    for bad in [
        "github:acme/app",
        "x:#r",
        "GitHub:a#r",
        "github:a#Write",
        &format!("p:{}#r", "a".repeat(257)),
    ] {
        assert_eq!(k.decide(bad).verdict, Verdict::Deny, "{bad}");
    }
}

#[test]
fn unmatched_capability_gets_the_strong_fallback() {
    assert_eq!(Layers::default().floor(CAP), Verdict::Strong);
}

#[test]
fn owner_rule_replaces_builtin() {
    let l = Layers {
        builtin: RuleSet::of(vec![rule("github:*", Verdict::Word, false)]),
        owner: RuleSet::of(vec![rule("github:acme/*", Verdict::Auto, false)]),
        project: None,
    };
    assert_eq!(l.floor(CAP), Verdict::Auto);
    assert_eq!(l.floor("github:other/x#contents=write"), Verdict::Word);
}

#[test]
fn looser_project_rule_ignored() {
    let l = layers(
        vec![rule(CAP, Verdict::Strong, false)],
        Some((vec![rule(CAP, Verdict::Auto, false)], false)),
    );
    assert_eq!(l.floor(CAP), Verdict::Strong);
}

#[test]
fn stricter_project_rule_applies() {
    let l = layers(
        vec![rule(CAP, Verdict::Auto, false)],
        Some((vec![rule(CAP, Verdict::Word, false)], false)),
    );
    assert_eq!(l.floor(CAP), Verdict::Word);
}

#[test]
fn accepted_project_rule_loosens_nothing() {
    let l = layers(
        vec![rule(CAP, Verdict::Strong, false)],
        Some((vec![rule(CAP, Verdict::Auto, false)], true)),
    );
    assert_eq!(l.floor(CAP), Verdict::Strong);
}

#[test]
fn locked_rule_wins() {
    let l = layers(
        vec![rule(CAP, Verdict::Strong, true)],
        Some((vec![rule(CAP, Verdict::Auto, false)], true)),
    );
    assert_eq!(l.floor(CAP), Verdict::Strong);
}

#[test]
fn most_specific_rule_wins_within_a_layer() {
    let set = RuleSet::of(vec![
        rule("github:*", Verdict::Word, false),
        rule("github:acme/app#*", Verdict::Auto, false),
    ]);
    assert_eq!(set.best(CAP).unwrap().verdict, Verdict::Auto);
}

#[test]
fn rule_files_parse_and_errors_are_located() {
    let set = RuleSet::from_toml(
        "policy.toml",
        "[[rule]]\ncapability = \"github:*\"\nverdict = \"word\"\nlocked = true\n",
    )
    .unwrap();
    assert_eq!(set.rules, [rule("github:*", Verdict::Word, true)]);
    let err = RuleSet::from_toml(
        "policy.toml",
        "[[rule]]\ncapability = \"x\"\nverdict = \"maybe\"\n",
    )
    .unwrap_err();
    assert_eq!(
        (err.file.as_deref(), err.line),
        (Some("policy.toml"), Some(3))
    );
}

#[test]
fn unlisted_account_denied() {
    let config = KernelConfig {
        accounts: BTreeMap::from([("github".to_owned(), vec!["acme".to_owned()])]),
    };
    let k = Kernel::new(
        config,
        layers(vec![rule("github:*", Verdict::Auto, false)], None),
    );
    assert_eq!(k.decide(CAP).verdict, Verdict::Auto);
    let d = k.decide("github:other/repo#contents=write");
    assert_eq!(d.verdict, Verdict::Deny);
    assert!(d.reason.unwrap().contains("allowlist"));
    // Providers without an allowlist are not restricted by it.
    assert_ne!(k.decide("k8s:other/ns#view").verdict, Verdict::Deny);
}

#[test]
fn strong_without_factor_refused() {
    let none = Approval::default();
    assert_eq!(
        Kernel::check_approval(Verdict::Strong, &none),
        Err(KernelError::MissingFactor)
    );
    let with_factor = Approval {
        factor: Some(factor()),
        reason: None,
    };
    assert_eq!(
        Kernel::check_approval(Verdict::Strong, &with_factor),
        Ok(())
    );
    assert_eq!(
        Kernel::check_approval(Verdict::Word, &none),
        Err(KernelError::MissingReason)
    );
    let reasoned = Approval {
        factor: None,
        reason: Some("part of the release".to_owned()),
    };
    assert_eq!(Kernel::check_approval(Verdict::Word, &reasoned), Ok(()));
    assert_eq!(
        Kernel::check_approval(Verdict::Deny, &with_factor),
        Err(KernelError::Denied)
    );
    assert_eq!(Kernel::check_approval(Verdict::Auto, &none), Ok(()));
}

#[test]
fn word_accepts_an_owner_factor() {
    let with_factor = Approval {
        factor: Some(factor()),
        reason: None,
    };
    assert_eq!(Kernel::check_approval(Verdict::Word, &with_factor), Ok(()));
    // A blank reason alone is still nothing, and `strong` takes no reason.
    let reason = |q: &str| Approval {
        factor: None,
        reason: Some(q.to_owned()),
    };
    assert_eq!(
        Kernel::check_approval(Verdict::Word, &reason("  ")),
        Err(KernelError::MissingReason)
    );
    assert_eq!(
        Kernel::check_approval(Verdict::Strong, &reason("yes")),
        Err(KernelError::MissingFactor)
    );
}

/// The keys that let a plugin replace a part of cylinder are refused by name, so that nobody
/// believes one is in force.
#[test]
fn the_replacement_keys_are_gone() {
    for key in [
        "allow_policy_replacement = false",
        "policy_provider = \"mine\"",
        "approvals_provider = \"mine\"",
    ] {
        let err = toml::from_str::<KernelConfig>(key).unwrap_err().to_string();
        let name = key.split(' ').next().unwrap();
        assert!(err.contains(&format!("`[kernel] {name}` is gone")), "{err}");
    }
    let config: KernelConfig = toml::from_str("accounts = { github = [\"acme\"] }").unwrap();
    assert_eq!(config.accounts["github"], ["acme"]);
    assert!(toml::from_str::<KernelConfig>("other = 1").is_err());
}
