//! project-policy: layers, labels, project resources, acceptance and the stricter-of rule.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cylinder::kernel::{
    Approval, DecideArgs, FactorRecord, Kernel, KernelConfig, KernelError, Layers, PolicyDecide,
    ProjectState, Rule, RuleSet, Verdict, builtin,
};
use cylinder::policy::{Owner, ProjectView};
use cylinder::project::acceptance::{self, AcceptError};
use cylinder::project::{self, ProjectId, ProjectInputs, ProjectSource};
use cylinder::scope::{ProjectExt, ProjectScope};
use cylinder_core::{Cause, Next, On, PluginSpec, Runtime, Service, Store};
use futures::future::BoxFuture;

const CAP: &str = "github:acme/app#contents=write";

/// The kernel over the locked built-in rules and the owner's, without a requester's table.
fn kernel(owner: &Owner) -> Kernel {
    Kernel::new(
        owner.kernel.clone(),
        Layers {
            builtin: builtin::rules(),
            owner: owner.rules.clone(),
            project: None,
        },
    )
}

fn inputs(policy: Option<&str>, manifest: Option<&str>) -> ProjectInputs {
    ProjectInputs {
        commit: "c0ffee".to_owned(),
        policy: policy.map(str::to_owned),
        manifest: manifest.map(str::to_owned),
        stale: None,
    }
}

fn owner(policy: &str, config: &str) -> Owner {
    Owner::from_sources(
        Some(("cylinder.toml", config)),
        Some(("policy.toml", policy)),
    )
    .unwrap()
}

fn rule(capability: &str, verdict: &str) -> String {
    format!("[[rule]]\ncapability = \"{capability}\"\nverdict = \"{verdict}\"\n")
}

/// The verdict for `capability` decided for `project` with current and accepted inputs.
async fn verdict(
    owner: &Owner,
    project: &str,
    current: &ProjectInputs,
    accepted: Option<&ProjectInputs>,
    capability: &str,
) -> Verdict {
    let id = ProjectId::parse(project).unwrap();
    let layer = project::layer(&id, &Ok(current.clone()), accepted);
    let rt = Runtime::new();
    kernel(owner)
        .with_project(layer)
        .decide(&rt.ctx(), capability)
        .await
        .verdict
}

#[test]
fn owner_rule_replaces_builtin() {
    let layers = Layers {
        builtin: RuleSet::of(vec![Rule::new("github:*", Verdict::Word)]),
        owner: RuleSet::of(vec![Rule::new("github:acme/*", Verdict::Auto)]),
        project: None,
    };
    assert_eq!(layers.floor(CAP), Verdict::Auto);
}

#[test]
fn malformed_owner_policy_is_located() {
    let err = Owner::from_sources(
        None,
        Some((
            "policy.toml",
            "[[rule]]\ncapability = \"github:*\"\nverdict = \"sometimes\"\n",
        )),
    )
    .unwrap_err();
    assert_eq!(err.file.as_deref(), Some("policy.toml"));
    assert_eq!(err.line, Some(3), "{err}");
    let bad_label = Owner::from_sources(
        Some((
            "cylinder.toml",
            "[[label]]\ncapability = \"*\"\nlabels = [\"prod\"]\n",
        )),
        None,
    )
    .unwrap_err();
    assert!(bad_label.message.contains("key=value"), "{bad_label}");
    assert_eq!(bad_label.line, Some(3));
}

#[tokio::test]
async fn label_rule_outranks_a_specific_rule() {
    let owner = owner(
        &format!(
            "{}[[rule]]\ncapability = \"*\"\nverdict = \"strong\"\nlabels = [\"env=prod\"]\n",
            rule(CAP, "auto")
        ),
        "[[label]]\ncapability = \"github:acme/app#*\"\nlabels = [\"env=prod\"]\n",
    );
    let rt = Runtime::new();
    let d = kernel(&owner).decide(&rt.ctx(), CAP).await;
    assert_eq!(d.verdict, Verdict::Strong);
    assert_eq!(d.labels, ["env=prod"]);
    let other = kernel(&owner)
        .decide(&rt.ctx(), "github:acme/other#contents=write")
        .await;
    assert_eq!(other.verdict, Verdict::Strong, "unmatched → fallback");
}

#[tokio::test]
async fn labels_from_both_files() {
    let owner = owner(
        &rule("deploy:*", "auto"),
        "[[label]]\ncapability = \"deploy:*\"\nlabels = [\"team=ops\"]\n",
    );
    let current = inputs(
        None,
        Some("[[label]]\ncapability = \"deploy:acme/app/*\"\nlabels = [\"env=prod\"]\n"),
    );
    let id = ProjectId::parse("acme/app").unwrap();
    let layer = project::layer(&id, &Ok(current.clone()), Some(&current));
    let rt = Runtime::new();
    let d = kernel(&owner)
        .with_project(layer)
        .decide(&rt.ctx(), "deploy:acme/app/web#run")
        .await;
    assert_eq!(d.labels, ["env=prod", "team=ops"]);
    assert_eq!(d.verdict, Verdict::Strong, "the built-in production lock");
}

#[tokio::test]
async fn production_label_is_strong_unless_unlocked_explicitly() {
    let config = "[[label]]\ncapability = \"deploy:acme/shop#*\"\nlabels = [\"env=prod\"]\n";
    let broad = owner(&rule("deploy:*", "auto"), config);
    let rt = Runtime::new();
    let cap = "deploy:acme/shop#run";
    assert_eq!(
        kernel(&broad).decide(&rt.ctx(), cap).await.verdict,
        Verdict::Strong
    );
    assert_eq!(
        kernel(&broad)
            .decide(&rt.ctx(), "deploy:acme/blog#run")
            .await
            .verdict,
        Verdict::Auto
    );
    let unlocked = owner(
        &format!(
            "{}[[rule]]\ncapability = \"deploy:*\"\nverdict = \"word\"\nlabels = [\"env=prod\"]\n",
            rule("deploy:*", "auto")
        ),
        config,
    );
    assert_eq!(
        kernel(&unlocked).decide(&rt.ctx(), cap).await.verdict,
        Verdict::Word
    );
}

#[tokio::test]
async fn other_repository_ignores_the_project_layer() {
    let owner = owner(&rule("github:*#contents=write", "word"), "");
    let accepted = inputs(Some(&rule("github:*#contents=write", "strong")), None);
    let mine = verdict(&owner, "acme/app", &accepted, Some(&accepted), CAP).await;
    let other = verdict(
        &owner,
        "acme/app",
        &accepted,
        Some(&accepted),
        "github:acme/other#contents=write",
    )
    .await;
    let prefix_trick = verdict(
        &owner,
        "acme/app",
        &accepted,
        Some(&accepted),
        "github:acme/app-evil#contents=write",
    )
    .await;
    assert_eq!(
        (mine, other, prefix_trick),
        (Verdict::Strong, Verdict::Word, Verdict::Word)
    );
    // Declared resources extend the project's reach once accepted.
    let wider = inputs(
        Some(&rule("github:*#contents=write", "strong")),
        Some("[project]\nresources = [\"acme/other\"]\n"),
    );
    assert_eq!(
        verdict(
            &owner,
            "acme/app",
            &wider,
            Some(&wider),
            "github:acme/other#contents=write"
        )
        .await,
        Verdict::Strong
    );
}

#[tokio::test]
async fn looser_rule_ignored_before_acceptance() {
    let owner = owner(&rule(CAP, "strong"), "");
    let current = inputs(Some(&rule(CAP, "auto")), None);
    assert_eq!(
        verdict(&owner, "acme/app", &current, None, CAP).await,
        Verdict::Strong
    );
}

#[tokio::test]
async fn stricter_rule_applies_immediately() {
    let owner = owner(&rule(CAP, "auto"), "");
    let current = inputs(Some(&rule(CAP, "word")), None);
    assert_eq!(
        verdict(&owner, "acme/app", &current, None, CAP).await,
        Verdict::Word
    );
    // Even while an older, looser content is accepted.
    let accepted = inputs(Some(&rule(CAP, "auto")), None);
    assert_eq!(
        verdict(&owner, "acme/app", &current, Some(&accepted), CAP).await,
        Verdict::Word
    );
}

#[tokio::test]
async fn unaccepted_labels_only_tighten() {
    // An owner rule makes `env=dev` capabilities `auto`; an unaccepted label cannot select it.
    let owner = owner(
        &format!(
            "{}[[rule]]\ncapability = \"*\"\nverdict = \"auto\"\nlabels = [\"env=dev\"]\n",
            rule(CAP, "word")
        ),
        "",
    );
    let current = inputs(
        None,
        Some("[[label]]\ncapability = \"github:acme/app#*\"\nlabels = [\"env=dev\"]\n"),
    );
    assert_eq!(
        verdict(&owner, "acme/app", &current, None, CAP).await,
        Verdict::Word
    );
    assert_eq!(
        verdict(&owner, "acme/app", &current, Some(&current), CAP).await,
        Verdict::Word,
        "accepted or not, a label loosens nothing"
    );
}

#[tokio::test]
async fn an_accepted_rule_loosens_nothing() {
    let owner = owner(&rule(CAP, "strong"), "");
    let current = inputs(Some(&rule(CAP, "auto")), None);
    assert_eq!(
        verdict(&owner, "acme/app", &current, Some(&current), CAP).await,
        Verdict::Strong
    );
}

#[tokio::test]
async fn locked_rule_wins() {
    let owner = owner(&format!("{}locked = true\n", rule(CAP, "strong")), "");
    let current = inputs(Some(&rule(CAP, "auto")), None);
    assert_eq!(
        verdict(&owner, "acme/app", &current, Some(&current), CAP).await,
        Verdict::Strong
    );
}

#[tokio::test]
async fn deleting_a_stricter_rule_changes_nothing() {
    let owner = owner(&rule(CAP, "auto"), "");
    let accepted = inputs(Some(&rule(CAP, "strong")), None);
    let current = inputs(Some("# the strict rule is gone\n"), None);
    assert_eq!(
        verdict(&owner, "acme/app", &current, Some(&accepted), CAP).await,
        Verdict::Strong
    );
    let deleted_file = inputs(None, None);
    assert_eq!(
        verdict(&owner, "acme/app", &deleted_file, Some(&accepted), CAP).await,
        Verdict::Strong
    );
}

#[tokio::test]
async fn stripping_the_production_label_keeps_strong() {
    let owner = owner(&rule("github:*", "auto"), "");
    let labelled = "[[label]]\ncapability = \"github:acme/app#*\"\nlabels = [\"env=prod\"]\n";
    let accepted = inputs(None, Some(labelled));
    let current = inputs(None, Some("# no labels\n"));
    assert_eq!(
        verdict(&owner, "acme/app", &accepted, Some(&accepted), CAP).await,
        Verdict::Strong
    );
    assert_eq!(
        verdict(&owner, "acme/app", &current, Some(&accepted), CAP).await,
        Verdict::Strong
    );
    // Narrowing the project's resources is a loosening too.
    let other = "github:acme/other#contents=write";
    let wide = inputs(
        Some(&rule("github:*", "strong")),
        Some("[project]\nresources = [\"acme/other\"]\n"),
    );
    let narrowed = inputs(Some(&rule("github:*", "strong")), None);
    assert_eq!(
        verdict(&owner, "acme/app", &narrowed, Some(&narrowed), other).await,
        Verdict::Auto
    );
    assert_eq!(
        verdict(&owner, "acme/app", &narrowed, Some(&wide), other).await,
        Verdict::Strong
    );
}

#[tokio::test]
async fn syntax_error_denies() {
    let owner = owner(&rule("*", "auto"), "");
    let id = ProjectId::parse("acme/app").unwrap();
    let broken = inputs(Some("[[rule]]\ncapability = \"x\"\nverdict = \n"), None);
    let layer = project::layer(&id, &Ok(broken), None);
    assert_eq!(layer.state(), ProjectState::Malformed);
    let rt = Runtime::new();
    let d = kernel(&owner)
        .with_project(layer)
        .decide(&rt.ctx(), CAP)
        .await;
    assert_eq!(d.verdict, Verdict::Deny);
    let reason = d.reason.unwrap();
    assert!(
        reason.contains("acme/app@c0ffee:.cylinder/policy.toml:3"),
        "{reason}"
    );

    let bad_manifest = inputs(None, Some("[project]\nresources = [\"$(x)\"]\n"));
    let layer = project::layer(&id, &Ok(bad_manifest), None);
    assert_eq!(layer.state(), ProjectState::Malformed);
    let unresolved = project::layer(&id, &Err("cannot fetch".to_owned()), None);
    assert_eq!(
        kernel(&owner)
            .with_project(unresolved)
            .decide(&rt.ctx(), CAP)
            .await
            .verdict,
        Verdict::Deny
    );
}

fn factor() -> Approval {
    Approval {
        factor: Some(FactorRecord {
            factor: "test-factor".to_owned(),
            verified_at: 1,
        }),
        reason: None,
    }
}

#[tokio::test]
async fn acceptance_needs_a_factor_and_takes_effect() {
    let store = Store::in_memory().unwrap();
    let id = ProjectId::parse("acme/app").unwrap();
    let current = inputs(Some(&rule(CAP, "auto")), None);
    let cause = Cause::new("kernel");

    let refused = acceptance::accept(&store, &cause, &id, &current, &Approval::default());
    assert!(matches!(
        refused,
        Err(AcceptError::Approval(KernelError::MissingFactor))
    ));
    assert!(acceptance::load(&store, &id).unwrap().is_none());
    let audit_rows = |store: &Store| -> i64 {
        store
            .raw()
            .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(audit_rows(&store), 0);

    let broken = inputs(Some("[[rule]]\n"), None);
    assert!(matches!(
        acceptance::accept(&store, &cause, &id, &broken, &factor()),
        Err(AcceptError::Malformed(_))
    ));

    let accepted = acceptance::accept(&store, &cause, &id, &current, &factor()).unwrap();
    assert_eq!(accepted.hash, current.hash());
    let loaded = acceptance::load(&store, &id).unwrap().unwrap();
    assert_eq!(loaded, accepted);
    assert_eq!(acceptance::list(&store).unwrap(), std::slice::from_ref(&id));
    let (action, subject, data): (String, String, String) = store
        .raw()
        .query_row(
            "SELECT action, subject, data FROM audit ORDER BY seq DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (action.as_str(), subject.as_str()),
        ("policy.accept", "acme/app")
    );
    assert!(data.contains(&current.hash()), "{data}");

    let owner = owner(&rule(CAP, "auto"), "");
    assert_eq!(
        verdict(&owner, "acme/app", &current, Some(&loaded.inputs()), CAP).await,
        Verdict::Auto
    );
}

#[tokio::test]
async fn acceptance_rolls_back_when_audit_fails() {
    let store = Store::in_memory().unwrap();
    store
        .raw()
        .execute_batch(
            "CREATE TRIGGER no_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
    let id = ProjectId::parse("acme/app").unwrap();
    let current = inputs(Some(&rule(CAP, "auto")), None);
    let err = acceptance::accept(&store, &Cause::new("kernel"), &id, &current, &factor());
    assert!(matches!(err, Err(AcceptError::Store(_))));
    assert!(acceptance::load(&store, &id).unwrap().is_none());
}

#[tokio::test]
async fn plugin_capability_tiered_per_project() {
    let owner = owner(&rule("deploy-box:*#run", "auto"), "");
    let web = inputs(Some(&rule("deploy-box:*#run", "word")), None);
    let api = inputs(None, None);
    // A plugin-defined provider sees the parsed capability, never the raw string.
    let seen = Arc::new(AtomicUsize::new(0));
    let rt = Runtime::new();
    let s = seen.clone();
    rt.ctx().on_waterfall::<PolicyDecide, _, _>(
        On::first(),
        move |a: DecideArgs, next: Next<PolicyDecide>| {
            assert_eq!(a.capability.provider(), "deploy-box");
            s.fetch_add(1, Ordering::SeqCst);
            next(a)
        },
    );
    let decide = |project: &str, current: ProjectInputs, cap: &'static str| {
        let id = ProjectId::parse(project).unwrap();
        let kernel = kernel(&owner).with_project(project::layer(&id, &Ok(current), None));
        let ctx = rt.ctx();
        async move { kernel.decide(&ctx, cap).await.verdict }
    };
    assert_eq!(
        decide("acme/web", web, "deploy-box:acme/web/box-1#run").await,
        Verdict::Word
    );
    assert_eq!(
        decide("acme/api", api, "deploy-box:acme/api/box-1#run").await,
        Verdict::Auto
    );
    assert_eq!(seen.load(Ordering::SeqCst), 2);
}

/// A `project-source` returning fixed inputs per project.
struct Fixed(Vec<(&'static str, ProjectInputs)>);

impl ProjectSource for Fixed {
    fn known(&self, _: &ProjectId) -> bool {
        true
    }

    fn resolve(
        &self,
        project: &ProjectId,
        _offline: bool,
    ) -> BoxFuture<'static, Result<ProjectInputs, String>> {
        let found = self
            .0
            .iter()
            .find(|(name, _)| *name == project.as_str())
            .map(|(_, i)| i.clone())
            .ok_or_else(|| format!("unknown project {project}"));
        Box::pin(async move { found })
    }
}

#[tokio::test]
async fn custom_source_and_project_scopes() {
    let owner = owner(&rule("github:*", "word"), "");
    let rt = Runtime::new();
    let source = Arc::new(Fixed(vec![
        ("acme/a", inputs(Some(&rule("github:*", "strong")), None)),
        ("acme/b", inputs(None, None)),
    ]));
    rt.ctx()
        .load(
            PluginSpec::new("fixed-source", move |ctx| {
                let source = source.clone();
                async move {
                    ctx.provide(
                        &<dyn ProjectSource>::key(),
                        source as Arc<dyn ProjectSource>,
                    )?;
                    Ok(())
                }
            })
            .provides("project-source"),
        )
        .await
        .ready()
        .unwrap();
    let source = rt.ctx().service::<dyn ProjectSource>().unwrap();
    let kernel: Kernel = kernel(&owner);
    let mut scopes = Vec::new();
    for name in ["acme/a", "acme/b"] {
        let id = ProjectId::parse(name).unwrap();
        let view = ProjectView::resolve(&*source, None, &id, false)
            .await
            .unwrap();
        scopes.push(ProjectScope::open(&rt.ctx(), &kernel, &view).unwrap());
    }
    let (a, b) = (&scopes[0], &scopes[1]);
    assert_eq!(a.ctx().project().unwrap().name(), "acme/a");
    assert_eq!(b.ctx().project().unwrap().name(), "acme/b");
    assert_eq!(a.ctx().project().unwrap().commit(), Some("c0ffee"));
    assert_eq!(
        a.ctx().project().unwrap().state(),
        ProjectState::AwaitingAcceptance
    );
    assert_eq!(
        b.ctx().project().unwrap().state(),
        ProjectState::NoProjectPolicy
    );
    assert!(rt.ctx().project().is_none(), "isolated per project");
    assert_eq!(
        a.decide("github:acme/a#contents=write").await.verdict,
        Verdict::Strong
    );
    assert_eq!(
        b.decide("github:acme/b#contents=write").await.verdict,
        Verdict::Word
    );

    // A plain kernel without the owner layer still decides, for comparison.
    let bare = Kernel::new(KernelConfig::default(), Layers::default());
    assert_eq!(bare.decide(&rt.ctx(), CAP).await.verdict, Verdict::Strong);
}

/// A project is the same whatever the case of its name: what it tightens and what was accepted.
#[tokio::test]
async fn a_project_is_known_in_any_case() {
    let own = owner(&rule("github:acme/*", "auto"), "");
    let strict = inputs(Some(&rule(CAP, "strong")), None);
    for name in ["Acme/App", "acme/app", "acme/app.git"] {
        assert_eq!(
            verdict(&own, name, &strict, None, CAP).await,
            Verdict::Strong,
            "{name}"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("s.db")).unwrap();
    let (old, new) = (
        ProjectId::parse("Acme/App").unwrap(),
        ProjectId::parse("acme/app").unwrap(),
    );
    assert_eq!(old, new);
    let cause = Cause::new("kernel");
    acceptance::accept(&store, &cause, &old, &strict, &factor()).unwrap();
    assert!(acceptance::load(&store, &new).unwrap().is_some());
    let loose = inputs(Some(&rule(CAP, "word")), None);
    acceptance::accept(&store, &cause, &new, &loose, &factor()).unwrap();
    let held = acceptance::load(&store, &old).unwrap().unwrap();
    assert_eq!(held.hash, loose.hash());
    assert_eq!(acceptance::list(&store).unwrap().len(), 1);
}
