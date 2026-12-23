//! resolved-project-inputs: project files come only from a default-branch commit cylinder
//! resolves itself.

mod fixture;

use std::collections::BTreeMap;

use cylinder::kernel::{Kernel, Layers, Verdict, builtin};
use cylinder::policy::{Owner, ProjectView};
use cylinder::project::git::{GitSource, redact};
use cylinder::project::{ProjectId, ProjectSource};
use cylinder_core::Runtime;
use fixture::{CAP, Project, git, rule};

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

fn id() -> ProjectId {
    ProjectId::parse("acme/app").unwrap()
}

fn source(project: &Project, url: &str) -> GitSource {
    GitSource::new(
        project.state().join("projects"),
        BTreeMap::from([(id(), url.to_owned())]),
    )
}

async fn decide(source: &GitSource, owner_policy: &str) -> Verdict {
    let owner = Owner::from_sources(None, Some(("policy.toml", owner_policy))).unwrap();
    let view = ProjectView::resolve(source, None, &id(), false)
        .await
        .unwrap();
    let rt = Runtime::new();
    kernel(&owner)
        .with_project(view.layer)
        .decide(&rt.ctx(), CAP)
        .await
        .verdict
}

#[tokio::test]
async fn worker_branch_and_local_refs_have_no_effect() {
    let project = Project::new("main", &rule(CAP, "strong"));
    let main = git(&project.work, &["rev-parse", "HEAD"]);
    // The worker loosens the policy on its branch, pushes the branch and moves its local
    // `origin/main` to that commit; the worktree holds the loose file too.
    git(&project.work, &["checkout", "--quiet", "-b", "loosen"]);
    project.commit_policy(&rule(CAP, "auto"), "loosen");
    git(&project.work, &["push", "--quiet", "origin", "loosen"]);
    git(
        &project.work,
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );

    let source = source(&project, &project.url());
    let inputs = source.resolve(&id(), false).await.unwrap();
    assert_eq!(inputs.commit, main);
    assert_eq!(inputs.policy.as_deref(), Some(rule(CAP, "strong").as_str()));
    assert!(inputs.stale.is_none());
    assert_eq!(decide(&source, &rule(CAP, "auto")).await, Verdict::Strong);
}

#[tokio::test]
async fn default_branch_is_asked_from_the_remote() {
    let project = Project::new("trunk", &rule(CAP, "word"));
    let source = source(&project, &project.url());
    let inputs = source.resolve(&id(), false).await.unwrap();
    assert_eq!(inputs.policy.as_deref(), Some(rule(CAP, "word").as_str()));
    assert!(inputs.manifest.is_none());
}

#[tokio::test]
async fn pushed_default_branch_change_needs_acceptance() {
    let project = Project::new("main", &rule(CAP, "strong"));
    project.commit_policy(&rule(CAP, "auto"), "loosen main");
    git(&project.work, &["push", "--quiet", "origin", "main"]);
    let source = source(&project, &project.url());
    let inputs = source.resolve(&id(), false).await.unwrap();
    assert_eq!(inputs.policy.as_deref(), Some(rule(CAP, "auto").as_str()));
    // Nothing accepted: the looser rule is ignored.
    assert_eq!(decide(&source, &rule(CAP, "strong")).await, Verdict::Strong);
}

#[tokio::test]
async fn symlinked_policy_file_is_refused() {
    let project = Project::new("main", &rule(CAP, "strong"));
    std::fs::write(project.work.join("elsewhere.toml"), rule(CAP, "auto")).unwrap();
    std::fs::remove_file(project.work.join(".cylinder/policy.toml")).unwrap();
    std::os::unix::fs::symlink(
        "../elsewhere.toml",
        project.work.join(".cylinder/policy.toml"),
    )
    .unwrap();
    git(&project.work, &["add", "-A"]);
    git(&project.work, &["commit", "--quiet", "-m", "symlink"]);
    git(&project.work, &["push", "--quiet", "origin", "main"]);
    let source = source(&project, &project.url());
    let err = source.resolve(&id(), false).await.unwrap_err();
    assert!(err.contains("not a regular file"), "{err}");
    let view = ProjectView::resolve(&source, None, &id(), false)
        .await
        .unwrap();
    let owner = Owner::from_sources(None, Some(("policy.toml", &rule(CAP, "auto")))).unwrap();
    let rt = Runtime::new();
    let d = kernel(&owner)
        .with_project(view.layer)
        .decide(&rt.ctx(), CAP)
        .await;
    assert_eq!(d.verdict, Verdict::Deny);
}

#[tokio::test]
async fn unreachable_remote_falls_back_to_the_last_fetched_commit() {
    let project = Project::new("main", &rule(CAP, "strong"));
    let first = source(&project, &project.url())
        .resolve(&id(), false)
        .await
        .unwrap();
    let gone = project.root.path().join("gone.git");
    let offline = source(&project, gone.to_str().unwrap());
    let again = offline.resolve(&id(), false).await.unwrap();
    assert_eq!(again.commit, first.commit);
    assert_eq!(again.policy, first.policy);
    assert!(again.stale.unwrap().contains("cannot fetch"));
    let cached = offline.resolve(&id(), true).await.unwrap();
    assert_eq!(cached.commit, first.commit);
}

#[tokio::test]
async fn unreachable_remote_without_a_cached_commit_denies() {
    let project = Project::new("main", &rule(CAP, "strong"));
    let gone = project.root.path().join("gone.git");
    let source = source(&project, gone.to_str().unwrap());
    let err = source.resolve(&id(), false).await.unwrap_err();
    assert!(err.contains("cannot fetch"), "{err}");
    assert!(
        source.resolve(&id(), true).await.is_err(),
        "offline, never fetched"
    );
    assert_eq!(decide(&source, &rule(CAP, "auto")).await, Verdict::Deny);
}

#[test]
fn canonical_url_and_redaction() {
    let source = GitSource::new(std::path::PathBuf::from("/x"), BTreeMap::new());
    assert_eq!(source.url(&id()), "https://github.com/acme/app.git");
    assert_eq!(
        redact("https://x-access-token:ghs_SECRET@example.com/acme/app.git"),
        "https://***@example.com/acme/app.git"
    );
    assert_eq!(redact("/plain/path"), "/plain/path");
}

/// A remote that takes the connection and never says anything.
fn silent() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let open: Vec<_> = listener.incoming().collect();
        drop(open);
    });
    url
}

/// Several projects are asked at the same time, and none longer than the limit: then what was
/// fetched last counts, and a project that was never fetched is unresolved.
#[tokio::test]
async fn a_remote_that_hangs_costs_one_limit() {
    use cylinder::project::git::ANSWER_WITHIN;
    let project = Project::new("main", &rule(CAP, "deny"));
    let before = source(&project, &project.url())
        .resolve(&id(), false)
        .await
        .unwrap();
    let silent = silent();
    let others = ["acme/one", "acme/two", "acme/three"].map(|n| ProjectId::parse(n).unwrap());
    let urls = others
        .iter()
        .chain([&id()])
        .map(|id| (id.clone(), format!("{silent}/{id}.git")))
        .collect();
    let hanging = GitSource::new(project.state().join("projects"), urls);
    let start = std::time::Instant::now();
    let (known, unknown) = futures::future::join(
        hanging.resolve(&id(), false),
        futures::future::join_all(others.iter().map(|id| hanging.resolve(id, false))),
    )
    .await;
    let took = start.elapsed();
    assert!(took >= ANSWER_WITHIN, "{took:?}");
    assert!(took < ANSWER_WITHIN * 2, "one after another: {took:?}");
    let known = known.unwrap();
    assert_eq!(known.commit, before.commit);
    assert_eq!(known.policy, before.policy);
    assert!(known.stale.unwrap().contains("no answer within 5 s"));
    for result in unknown {
        let why = result.unwrap_err();
        assert!(why.contains("no earlier commit"), "{why}");
    }
}

/// The first fetch leaves out the history; later ones follow the branch, also when it is rewritten,
/// and nothing is downloaded while it stays.
#[tokio::test]
async fn later_fetches_follow_the_default_branch() {
    let project = Project::new("main", &rule(CAP, "word"));
    project.commit_policy(&rule(CAP, "strong"), "second");
    git(&project.work, &["push", "--quiet", "origin", "main"]);
    let source = source(&project, &project.url());
    let read = async || source.resolve(&id(), false).await.unwrap();
    let first = read().await;
    assert_eq!(first.policy.as_deref(), Some(&*rule(CAP, "strong")));
    assert_eq!(read().await, first);
    for verdict in ["deny", "auto"] {
        project.commit_policy(&rule(CAP, verdict), verdict);
        git(&project.work, &["push", "--quiet", "origin", "main"]);
        let next = read().await;
        assert_eq!(next.policy.as_deref(), Some(&*rule(CAP, verdict)));
        assert_eq!(next.stale, None);
    }
    git(&project.work, &["reset", "--quiet", "--hard", "HEAD~3"]);
    git(
        &project.work,
        &["push", "--quiet", "--force", "origin", "main"],
    );
    assert_eq!(read().await.policy.as_deref(), Some(&*rule(CAP, "word")));
}
