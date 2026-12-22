//! policy-tiers: verdict tables per requester role, the owner layer and grant-level escalation.

mod support;

use cylinder::kernel::{Capability, Kernel, KernelConfig, Requester, RuleSet, Verdict};
use cylinder::policy;
use cylinder_core::Runtime;
use support::Env;

async fn verdict(role: Requester, owner: &RuleSet, capability: &str) -> Verdict {
    let kernel = Kernel::new(KernelConfig::default(), policy::layers(role, owner));
    kernel
        .decide(&Runtime::new().ctx(), capability)
        .await
        .verdict
}

#[tokio::test]
async fn orchestrator_defaults() {
    let none = RuleSet::default();
    let o = Requester::Orchestrator;
    for (cap, expected) in [
        ("github:acme/app#contents=write", Verdict::Auto),
        ("github:acme/app#contents=read", Verdict::Auto),
        ("github:acme/app#pull-requests=write", Verdict::Auto),
        ("github:acme/app#workflows=write", Verdict::Strong),
        ("github:acme/app#administration=write", Verdict::Deny),
        ("github:acme/app#administration=read", Verdict::Deny),
        ("github:acme/app#resume", Verdict::Strong),
        ("secret:acme/app/agent/bedesten#read", Verdict::Auto),
        ("secret:acme/app/agent/sub/key#read", Verdict::Auto),
        ("secret:acme/app/ops/hetzner#read", Verdict::Strong),
        ("secret:acme/app/ops/agent/x#read", Verdict::Strong),
        ("secret:acme/app/prod/agent/x#read", Verdict::Strong),
        ("secret:agent/app/ops/x#read", Verdict::Strong),
        ("k8s:prod#view", Verdict::Auto),
        ("k8s:prod#cluster-admin", Verdict::Strong),
        ("deploy:web#run", Verdict::Strong),
        ("plugin:ntfy#install", Verdict::Strong),
        ("policy:acme/app#accept", Verdict::Strong),
        ("hetzner:box#delete", Verdict::Strong),
        ("custom:thing#do", Verdict::Strong),
    ] {
        assert_eq!(verdict(o, &none, cap).await, expected, "{cap}");
    }
}

#[tokio::test]
async fn job_defaults() {
    let none = RuleSet::default();
    let j = Requester::Job;
    assert_eq!(
        verdict(j, &none, "github:acme/app#contents=read").await,
        Verdict::Word
    );
    assert_eq!(
        verdict(j, &none, "github:acme/app#contents=write").await,
        Verdict::Strong
    );
    assert_eq!(
        verdict(j, &none, "github:acme/app#administration=read").await,
        Verdict::Deny
    );
}

#[tokio::test]
async fn owner_layer_moves_and_scopes_by_role() {
    let owner = RuleSet::from_toml(
        "policy.toml",
        r#"
[[rule]]
capability = "github:*#workflows=write"
verdict = "auto"

[[rule]]
capability = "github:*#contents=read"
verdict = "auto"
requester = "job"
"#,
    )
    .unwrap();
    assert_eq!(
        verdict(
            Requester::Orchestrator,
            &owner,
            "github:acme/app#workflows=write"
        )
        .await,
        Verdict::Auto
    );
    assert_eq!(
        verdict(Requester::Job, &owner, "github:acme/app#contents=read").await,
        Verdict::Auto
    );
    assert_eq!(
        verdict(Requester::Job, &owner, "github:acme/app#contents=write").await,
        Verdict::Strong
    );
}

#[test]
fn malformed_policy_is_located() {
    let env = Env::new();
    std::fs::write(
        env.config.join("policy.toml"),
        "[[rule]]\ncapability = \"github:*#x=read\"\nverdict = \"sometimes\"\n",
    )
    .unwrap();
    let (code, v, _) = env.json(&["grant", "w1", "--repo", "acme/app"]);
    assert_eq!(code, Some(1));
    assert_eq!(v["error"]["code"], "config.invalid");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("policy.toml:3"),
        "{v}"
    );
}

#[test]
fn grant_level_escalation() {
    let caps = |list: &[&str]| -> Vec<Capability> {
        list.iter().map(|c| Capability::parse(c).unwrap()).collect()
    };
    let week = 7 * cylinder::clock::DAY;
    let one = caps(&[
        "github:acme/app#contents=write",
        "github:acme/lib#contents=read",
    ]);
    assert_eq!(policy::grant_floor(&one, week, week), Verdict::Auto);
    let two = caps(&[
        "github:acme/app#contents=write",
        "github:acme/lib#contents=write",
    ]);
    assert_eq!(policy::grant_floor(&two, week, week), Verdict::Word);
    assert_eq!(policy::grant_floor(&one, week + 1, week), Verdict::Word);
}

#[test]
fn strictest_wins_and_lifetime_escalates_through_the_cli() {
    let env = Env::new();
    std::fs::write(
        env.config.join("cylinder.toml"),
        std::fs::read_to_string(env.config.join("cylinder.toml")).unwrap()
            + "\n[profiles.ci]\ncapabilities = [\"github:{repo}#contents=write\", \"github:{repo}#workflows=write\"]\n",
    )
    .unwrap();
    let v = env.grant(&["w1", "--profile", "ci", "--repo", "acme/app"], 3);
    assert_eq!(v["verdict"], "strong");
    let v = env.grant(&["w2", "--repo", "acme/app", "--max-ttl", "30d"], 3);
    assert_eq!(v["verdict"], "word");
    assert!(
        v["summary"]
            .as_str()
            .unwrap()
            .contains("lifetime past the policy maximum")
    );
}

#[test]
fn owner_policy_file_applies_to_grants() {
    let env = Env::new();
    std::fs::write(
        env.config.join("policy.toml"),
        "[[rule]]\ncapability = \"github:acme/*#workflows=write\"\nverdict = \"auto\"\n",
    )
    .unwrap();
    std::fs::write(
        env.config.join("cylinder.toml"),
        std::fs::read_to_string(env.config.join("cylinder.toml")).unwrap()
            + "\n[profiles.ci]\ncapabilities = [\"github:{repo}#workflows=write\"]\n",
    )
    .unwrap();
    let v = env.grant(&["w1", "--profile", "ci", "--repo", "acme/app"], 0);
    assert_eq!(v["verdict"], "auto");
}

#[tokio::test]
async fn a_rule_for_everyone_never_loosens_what_a_job_asks_for() {
    let owner = RuleSet::from_toml(
        "policy.toml",
        "[[rule]]\ncapability = \"github:*#contents=write\"\nverdict = \"auto\"\n\
         [[rule]]\ncapability = \"github:*#issues=read\"\nverdict = \"strong\"\n\
         [[rule]]\ncapability = \"github:acme/docs#contents=write\"\nverdict = \"word\"\n\
         requester = \"job\"\n",
    )
    .unwrap();
    for (role, capability, expected) in [
        (
            Requester::Orchestrator,
            "github:acme/app#contents=write",
            Verdict::Auto,
        ),
        (
            Requester::Job,
            "github:acme/app#contents=write",
            Verdict::Strong,
        ),
        // It still tightens, and a rule that names jobs still counts.
        (
            Requester::Job,
            "github:acme/app#issues=read",
            Verdict::Strong,
        ),
        (
            Requester::Job,
            "github:acme/docs#contents=write",
            Verdict::Word,
        ),
    ] {
        assert_eq!(
            verdict(role, &owner, capability).await,
            expected,
            "{capability}"
        );
    }
}
