//! One answer to "what does policy say": grants, `cy policy check` and `cy k8s` decide with the
//! requester's rules and every project's own policy.

mod fake;
mod fixture;
mod support;

use fake::{Home, run};
use fixture::{CAP, Project, git, rule};
use serde_json::json;
use support::{Env, show};

const MINTER: &str = "mintertokPLANTED0123456789";

fn listed(project: &Project) -> Env {
    let env = Env::new();
    env.write_config(&format!(
        "[projects.\"acme/app\"]\nurl = \"{}\"\n",
        project.url()
    ));
    env
}

fn state(env: &Env, args: &[&str]) -> (String, String) {
    let mut all = vec!["grant", "w1", "--what", "Push", "--why", "Needed"];
    all.extend(args);
    let (_, v, out) = env.json(&all);
    (v["state"].as_str().unwrap_or("").to_owned(), show(&out))
}

/// Unaccepted project content can only tighten; here it denies writes to its own repository.
#[test]
fn a_project_policy_tightens_a_grant() {
    let project = Project::new("main", &rule(CAP, "deny"));
    let env = listed(&project);
    for named in [&["--project", "acme/app"][..], &[]] {
        let mut args = vec!["policy", "check", CAP];
        args.extend(named);
        let (_, checked, out) = env.json(&args);
        assert_eq!(checked["decisions"][0]["verdict"], "deny", "{}", show(&out));
    }
    let (got, out) = state(&env, &["--repo", "acme/app"]);
    assert_eq!(got, "denied", "{out}");
    // Whatever the case of the name, and beside another repository.
    let (got, out) = state(&env, &["--repo", "Acme/App"]);
    assert_eq!(got, "denied", "{out}");
    let (got, out) = state(&env, &["--repo", "acme/lib", "--repo", "acme/app"]);
    assert_eq!(got, "denied", "{out}");
    let (got, out) = state(&env, &["--repo", "acme/lib"]);
    assert_eq!(got, "active", "{out}");
}

/// The last fetched policy counts when the remote is gone, and without the `[projects]` entry.
#[test]
fn a_known_project_policy_counts_offline() {
    let project = Project::new("main", &rule(CAP, "strong"));
    let env = listed(&project);
    env.json(&["policy", "status", "acme/app"]);
    std::fs::rename(&project.origin, project.root.path().join("gone")).unwrap();
    let (got, out) = state(&env, &["--repo", "acme/app"]);
    assert_eq!(got, "pending", "{out}");
}

/// A listed project that could never be read says nothing about a policy; the audit names it.
#[test]
fn a_listed_project_that_was_never_read_does_not_stop_a_grant() {
    let project = Project::new("main", "");
    let env = listed(&project);
    std::fs::rename(&project.origin, project.root.path().join("gone")).unwrap();
    let (got, out) = state(&env, &["--repo", "acme/app"]);
    assert_eq!(got, "active", "{out}");
    let db = rusqlite::Connection::open(env.state.join("cylinder.db")).unwrap();
    let data: String = db
        .query_row(
            "SELECT data FROM audit WHERE action = 'grant.approved'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(data.contains("acme/app: "), "{data}");
}

/// Remotes that take the connection and say nothing hold a grant up for one limit, not for one each.
#[test]
fn hanging_remotes_hold_a_grant_up_only_once() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let silent = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || listener.incoming().collect::<Vec<_>>());
    let env = Env::new();
    let repos = ["acme/app", "acme/lib", "acme/one", "acme/two"];
    let projects = repos
        .map(|r| format!("[projects.\"{r}\"]\nurl = \"{silent}/{r}.git\"\n"))
        .concat();
    env.write_config(&projects);
    let start = std::time::Instant::now();
    let mut args = vec!["policy", "check"];
    let capabilities = repos.map(|r| format!("github:{r}#contents=write"));
    args.extend(capabilities.iter().map(String::as_str));
    let (_, v, out) = env.json(&args);
    let took = start.elapsed().as_secs();
    assert_eq!(v["decisions"][3]["verdict"], "auto", "{}", show(&out));
    assert!((5..12).contains(&took), "{took} s");
}

/// A repository nobody listed, accepted or read before is not fetched for a grant.
#[test]
fn an_ordinary_repository_is_not_fetched() {
    let env = Env::new();
    let (got, out) = state(&env, &["--repo", "acme/app"]);
    assert_eq!(got, "active", "{out}");
    assert!(!env.state.join("projects").exists());
}

#[test]
fn a_broken_project_policy_denies_its_grants() {
    let project = Project::new("main", "[[rule]]\nverdict = \n");
    let env = listed(&project);
    let (_, v, out) = env.json(&["grant", "w1", "--repo", "acme/app"]);
    assert_eq!(v["state"], "denied", "{}", show(&out));
    assert!(
        show(&out).contains(".cylinder/policy.toml:2"),
        "{}",
        show(&out)
    );
}

/// A project's policy never loosens a grant, and a change on its default branch counts at once.
#[test]
fn a_project_policy_never_loosens_a_grant() {
    let project = Project::new("main", &rule(CAP, "auto"));
    let env = listed(&project);
    std::fs::write(env.config.join("policy.toml"), rule(CAP, "strong")).unwrap();
    let (got, out) = state(&env, &["--repo", "acme/app"]);
    assert_eq!(got, "pending", "{out}");
    std::fs::remove_file(env.config.join("policy.toml")).unwrap();
    let (got, out) = state(&env, &["--repo", "acme/app"]);
    assert_eq!(got, "active", "{out}");
    project.commit_policy(&rule(CAP, "deny"), "tighten");
    git(&project.work, &["push", "--quiet", "origin", "main"]);
    let (got, out) = state(&env, &["--repo", "acme/app"]);
    assert_eq!(got, "denied", "{out}");
}

fn review(minting: bool) -> String {
    let mut rules = vec![json!({
        "apiGroups": ["authorization.k8s.io"], "resourceNames": [], "verbs": ["create"],
        "resources": ["selfsubjectaccessreviews", "selfsubjectrulesreviews"],
    })];
    if minting {
        rules.push(json!({
            "apiGroups": [""], "resources": ["serviceaccounts/token"],
            "resourceNames": ["agent-viewer"], "verbs": ["create"],
        }));
    }
    json!({ "status": { "incomplete": false, "resourceRules": rules, "nonResourceRules": [] } })
        .to_string()
}

/// Whether the orchestrator and a job get a view kubeconfig under one owner rule.
fn kubeconfigs(requester: &str) -> (bool, bool) {
    let home = Home::new();
    let fix = home.fix();
    let kubectl = fake::kubectl(&fix);
    home.configure(
        &format!(
            "[plugins.k8s.config]\nkubectl = \"{}\"\n",
            kubectl.display()
        ),
        &format!("[[rule]]\ncapability = \"k8s:*#view\"\nverdict = \"auto\"\n{requester}"),
    );
    std::fs::write(fix.join(format!("rules.{MINTER}.cylinder")), review(true)).unwrap();
    std::fs::write(fix.join(format!("rules.{MINTER}")), review(false)).unwrap();
    std::fs::write(fix.join(format!("mint.{MINTER}")), "").unwrap();
    std::fs::write(fix.join("viewtoken"), "viewtokPLANTED0123456789").unwrap();
    let config = json!({
        "apiVersion": "v1", "kind": "Config", "current-context": "c",
        "contexts": [{ "name": "c", "context": { "cluster": "k", "user": "u" } }],
        "clusters": [{ "name": "k", "cluster": { "server": "https://k8s.example.invalid:6443" } }],
        "users": [{ "name": "u", "user": { "token": MINTER } }],
    })
    .to_string();
    let (code, out, err) = run(home.cy().args(["k8s", "import", "dev"]).write_stdin(config));
    assert_eq!(code, 0, "{out}{err}");
    let mint = |job: bool| {
        let file = home.state().join(format!("out-{job}"));
        let mut cmd = home.cy();
        if job {
            cmd.env("CYLINDER_GRANT", "g_0123456789abcdef");
        }
        run(cmd.args(["k8s", "kubeconfig", "dev", "--out"]).arg(&file));
        file.exists()
    };
    (mint(false), mint(true))
}

/// As for a grant, only a rule that names jobs loosens for a job.
#[test]
fn a_job_gets_a_kubeconfig_only_by_a_rule_for_jobs() {
    assert_eq!(kubeconfigs("requester = \"orchestrator\"\n"), (true, false));
    assert_eq!(kubeconfigs(""), (true, false));
    assert_eq!(kubeconfigs("requester = \"job\"\n"), (true, true));
}

/// `cy policy check` is how the owner finds out what his rules do.
#[test]
fn policy_check_says_what_a_grant_gets() {
    let env = Env::new();
    let verdict = |args: &[&str]| {
        let mut all = vec!["policy", "check", CAP];
        all.extend(args);
        env.json(&all).1["decisions"][0]["verdict"].clone()
    };
    let granted = env.grant(&["w1", "--repo", "acme/app"], 0);
    assert_eq!(verdict(&[]), granted["verdict"]);
    assert_eq!(verdict(&["--as", "orchestrator"]), "auto");
    assert_eq!(verdict(&["--as", "job"]), "strong");
}
