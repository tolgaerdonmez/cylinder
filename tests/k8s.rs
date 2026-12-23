//! The `k8s` provider against a fake `kubectl` (K-6). The real API server test is
//! `k8s_apiserver.rs`.

mod fake;

use std::os::unix::fs::PermissionsExt as _;

use fake::{Home, run};
use serde_json::{Value, json};

/// Planted tokens: neither may appear in any `cy` output.
const MINTER_TOKEN: &str = "mintertokPLANTED0123456789";
const ADMIN_TOKEN: &str = "admintokPLANTED0123456789";
const VIEW_TOKEN: &str = "viewtokPLANTED0123456789";

fn kubeconfig(token: &str) -> String {
    json!({
        "apiVersion": "v1",
        "kind": "Config",
        "current-context": "ctx",
        "contexts": [{ "name": "ctx", "context": { "cluster": "k", "user": "u" } }],
        "clusters": [{ "name": "k", "cluster": {
            "server": "https://k8s.example.invalid:6443",
            "certificate-authority-data": "Q0EK",
        } }],
        "users": [{ "name": "u", "user": { "token": token } }],
    })
    .to_string()
}

fn rule(groups: &[&str], resources: &[&str], names: &[&str], verbs: &[&str]) -> Value {
    json!({ "apiGroups": groups, "resources": resources, "resourceNames": names, "verbs": verbs })
}

fn review(extra: &[Value]) -> String {
    let mut rules = vec![
        rule(
            &["authorization.k8s.io"],
            &["selfsubjectaccessreviews", "selfsubjectrulesreviews"],
            &[],
            &["create"],
        ),
        rule(
            &["authentication.k8s.io"],
            &["selfsubjectreviews"],
            &[],
            &["create"],
        ),
    ];
    rules.extend_from_slice(extra);
    json!({
        "apiVersion": "authorization.k8s.io/v1",
        "kind": "SelfSubjectRulesReview",
        "status": {
            "incomplete": false,
            "resourceRules": rules,
            "nonResourceRules": [{ "verbs": ["get"], "nonResourceURLs": ["/api", "/apis/*", "/version"] }],
        },
    })
    .to_string()
}

fn minting() -> Value {
    rule(
        &[""],
        &["serviceaccounts/token"],
        &["agent-viewer"],
        &["create"],
    )
}

/// A home with the fake kubectl, a minter and an admin credential known to it.
fn home(policy: &str) -> Home {
    let home = Home::new();
    let fix = home.fix();
    let kubectl = fake::kubectl(&fix);
    home.configure(
        &format!(
            "[plugins.k8s.config]\nkubectl = \"{}\"\n",
            kubectl.display()
        ),
        policy,
    );
    std::fs::write(
        fix.join(format!("rules.{MINTER_TOKEN}.cylinder")),
        review(&[minting()]),
    )
    .unwrap();
    std::fs::write(fix.join(format!("rules.{MINTER_TOKEN}")), review(&[])).unwrap();
    std::fs::write(
        fix.join(format!("rules.{ADMIN_TOKEN}")),
        review(&[rule(&["*"], &["*"], &[], &["*"])]),
    )
    .unwrap();
    std::fs::write(fix.join(format!("mint.{MINTER_TOKEN}")), "").unwrap();
    std::fs::write(fix.join("viewtoken"), VIEW_TOKEN).unwrap();
    home
}

fn import(home: &Home, cluster: &str, token: &str) -> (i32, String, String) {
    run(home
        .cy()
        .args(["k8s", "import", cluster])
        .write_stdin(kubeconfig(token)))
}

fn assert_clean(outputs: &[&str]) {
    for out in outputs {
        for secret in [MINTER_TOKEN, ADMIN_TOKEN, VIEW_TOKEN] {
            assert!(!out.contains(secret), "planted token in output: {out}");
        }
    }
}

fn mode(path: &std::path::Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn audit_actions(home: &Home) -> Vec<(String, String)> {
    let journal = cylinder::state::open(&home.state()).unwrap();
    cylinder_core::audit::records(journal.store())
        .unwrap()
        .into_iter()
        .map(|r| (r.action, r.subject))
        .collect()
}

const AUTO_VIEW: &str = "[[rule]]\ncapability = \"k8s:*#view\"\nverdict = \"auto\"\n";

#[test]
fn manifest_prints_a_narrow_minter_role() {
    let home = home("");
    let (code, out, _) =
        run(home
            .cy()
            .args(["k8s", "manifest", "prod-data", "--namespace", "ops"]));
    assert_eq!(code, 0);
    let role = out
        .split("---")
        .find(|d| d.contains("kind: Role\n"))
        .unwrap();
    assert!(
        role.contains("name: cylinder-minter\n  namespace: ops"),
        "{role}"
    );
    assert_eq!(role.matches("- apiGroups").count(), 1);
    assert!(role.contains("resources: [\"serviceaccounts/token\"]"));
    assert!(role.contains("resourceNames: [\"agent-viewer\"]"));
    assert!(role.contains("verbs: [\"create\"]"));
    assert!(
        home.log("kubectl.log").is_empty(),
        "manifest contacts no cluster"
    );
}

#[test]
fn minter_is_accepted_and_stored_privately() {
    let home = home("");
    let (code, out, err) = import(&home, "prod-data", MINTER_TOKEN);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("imported minter for `prod-data`"), "{out}");
    let root = home.state().join("root/k8s");
    let file = root.join("prod-data.json");
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(&root), 0o700);
    let stored: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(stored["contexts"][0]["context"]["namespace"], "cylinder");
    assert_eq!(stored["users"][0]["user"]["token"], MINTER_TOKEN);
    assert!(
        audit_actions(&home).contains(&("k8s.minter.import".to_owned(), "prod-data".to_owned()))
    );
    // Reviews ran in the minter namespace and the other checked namespaces.
    let log = home.log("kubectl.log");
    assert_eq!(
        log.matches("create --validate=false -f - -o json").count(),
        3,
        "{log}"
    );
    // No scratch files are left behind.
    let names: Vec<String> = std::fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('.'))
        .collect();
    assert!(names.is_empty(), "{names:?}");
    assert_clean(&[&out, &err]);
}

#[test]
fn cluster_admin_is_refused_and_nothing_is_stored() {
    let home = home("");
    let (code, out, err) = import(&home, "prod-data", ADMIN_TOKEN);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("not a narrow minter"), "{err}");
    assert!(err.contains("can * *"), "{err}");
    assert!(!home.state().join("root/k8s/prod-data.json").exists());
    assert!(
        !audit_actions(&home)
            .iter()
            .any(|(a, _)| a == "k8s.minter.import")
    );
    assert_clean(&[&out, &err]);
}

#[test]
fn refused_import_keeps_the_previous_minter() {
    let home = home("");
    assert_eq!(import(&home, "prod-data", MINTER_TOKEN).0, 0);
    let file = home.state().join("root/k8s/prod-data.json");
    let before = std::fs::read(&file).unwrap();
    assert_eq!(import(&home, "prod-data", ADMIN_TOKEN).0, 1);
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

#[test]
fn unsupported_credential_shapes_are_refused_before_any_review() {
    let home = home("");
    let mut exec: Value = serde_json::from_str(&kubeconfig(MINTER_TOKEN)).unwrap();
    exec["users"][0]["user"] =
        json!({ "exec": { "command": "op", "apiVersion": "client.authentication.k8s.io/v1" } });
    let mut cert: Value = serde_json::from_str(&kubeconfig(MINTER_TOKEN)).unwrap();
    cert["users"][0]["user"]["client-certificate-data"] = json!("Q0VSVAo=");
    let mut insecure: Value = serde_json::from_str(&kubeconfig(MINTER_TOKEN)).unwrap();
    insecure["clusters"][0]["cluster"]["insecure-skip-tls-verify"] = json!(true);
    for config in [exec, cert, insecure] {
        let (code, _, err) = run(home
            .cy()
            .args(["k8s", "import", "prod-data"])
            .write_stdin(config.to_string()));
        assert_eq!(code, 1, "{config}");
        assert!(err.contains("minter"), "{err}");
        assert_clean(&[&err]);
    }
    assert!(
        !home.log("kubectl.log").contains("create"),
        "no review was requested"
    );
    assert!(!home.state().join("root/k8s/prod-data.json").exists());
}

#[test]
fn check_reports_a_minter_broadened_after_import() {
    let home = home("");
    assert_eq!(import(&home, "prod-data", MINTER_TOKEN).0, 0);
    let (code, out, _) = run(home.cy().args(["k8s", "check", "prod-data"]));
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("ok"), "{out}");
    std::fs::write(
        home.fix().join(format!("rules.{MINTER_TOKEN}.cylinder")),
        review(&[minting(), rule(&[""], &["secrets"], &[], &["get", "list"])]),
    )
    .unwrap();
    let (code, out, err) = run(home.cy().args(["k8s", "check", "prod-data", "--json"]));
    assert_eq!(code, 1, "{out}{err}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["ok"], false);
    assert!(v["problem"].as_str().unwrap().contains("secrets"), "{v}");
    assert_clean(&[&out, &err]);
}

#[test]
fn kubectl_never_sees_the_owners_kubeconfig() {
    let home = home("");
    assert_eq!(import(&home, "prod-data", MINTER_TOKEN).0, 0);
    let decoy = home.dir.path().join("decoy-kubeconfig");
    std::fs::write(&decoy, kubeconfig(ADMIN_TOKEN)).unwrap();
    std::fs::remove_file(home.fix().join("kubectl.env")).unwrap();
    let (code, out, _) =
        run(home
            .cy()
            .env("KUBECONFIG", &decoy)
            .args(["k8s", "check", "prod-data"]));
    assert_eq!(code, 0, "{out}");
    let env = home.log("kubectl.env");
    assert!(!env.contains("KUBECONFIG="), "{env}");
    assert!(env.contains("KUBERC=off"), "{env}");
    let root = home.state().join("root/k8s");
    assert!(
        env.contains(&format!("HOME={}", root.join("home").display())),
        "{env}"
    );
    let log = home.log("kubectl.log");
    assert!(!log.contains("decoy"), "{log}");
    for line in log.lines().filter(|l| l.contains(" create ")) {
        assert!(
            line.contains(&format!("--kubeconfig={}", root.display())),
            "{line}"
        );
        assert!(line.contains("--cache-dir="), "{line}");
    }
}

#[test]
fn auto_view_writes_a_private_kubeconfig_without_printing_the_token() {
    let home = home(AUTO_VIEW);
    assert_eq!(import(&home, "prod-data", MINTER_TOKEN).0, 0);
    let out_file = home.dir.path().join("view-kubeconfig");
    let (code, out, err) = run(home.cy().args([
        "k8s",
        "kubeconfig",
        "prod-data",
        "--out",
        out_file.to_str().unwrap(),
        "--duration-secs",
        "1800",
    ]));
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("expires 2026-10-19T05:00:00Z"), "{out}");
    assert_eq!(mode(&out_file), 0o600);
    let view: Value = serde_json::from_slice(&std::fs::read(&out_file).unwrap()).unwrap();
    assert_eq!(view["users"][0]["name"], "agent-viewer");
    assert_eq!(view["users"][0]["user"], json!({ "token": VIEW_TOKEN }));
    assert_eq!(view["contexts"][0]["context"]["namespace"], "cylinder");
    assert_eq!(
        view["clusters"][0]["cluster"]["server"],
        "https://k8s.example.invalid:6443"
    );
    let log = home.log("kubectl.log");
    assert!(
        log.contains("--namespace=cylinder create token agent-viewer --duration=1800s -o json"),
        "{log}"
    );
    assert_clean(&[&out, &err]);
}

#[test]
fn view_is_pending_when_the_owner_wants_to_be_asked() {
    let home = home("[[rule]]\ncapability = \"k8s:*#view\"\nverdict = \"strong\"\n");
    assert_eq!(import(&home, "prod-data", MINTER_TOKEN).0, 0);
    let out_file = home.dir.path().join("view");
    let (code, out, _) = run(home.cy().args([
        "k8s",
        "kubeconfig",
        "prod-data",
        "--out",
        out_file.to_str().unwrap(),
    ]));
    assert_eq!(code, 3, "{out}");
    assert!(
        out.contains("pending: k8s:prod-data#view is strong"),
        "{out}"
    );
    assert!(!out_file.exists());
    assert!(!home.log("kubectl.log").contains("create token"));
}

#[test]
fn denied_view_exits_4() {
    let home = home("[[rule]]\ncapability = \"k8s:prod-data#view\"\nverdict = \"deny\"\n");
    assert_eq!(import(&home, "prod-data", MINTER_TOKEN).0, 0);
    let out_file = home.dir.path().join("view");
    let (code, out, _) = run(home.cy().args([
        "k8s",
        "kubeconfig",
        "prod-data",
        "--out",
        out_file.to_str().unwrap(),
        "--json",
    ]));
    assert_eq!(code, 4, "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["status"], "denied");
    assert!(!out_file.exists());
    assert!(!home.log("kubectl.log").contains("create token"));
}

#[test]
fn duration_out_of_range_is_a_usage_error() {
    let home = home(AUTO_VIEW);
    assert_eq!(import(&home, "prod-data", MINTER_TOKEN).0, 0);
    let out_file = home.dir.path().join("view");
    for secs in ["7200", "60"] {
        let (code, _, err) = run(home.cy().args([
            "k8s",
            "kubeconfig",
            "prod-data",
            "--out",
            out_file.to_str().unwrap(),
            "--duration-secs",
            secs,
        ]));
        assert_eq!(code, 2, "{err}");
        assert!(
            err.contains("duration must be 600 to 3600 seconds"),
            "{err}"
        );
    }
    assert!(!out_file.exists());
    assert!(!home.log("kubectl.log").contains("create token"));
}

#[test]
fn view_without_a_minter_names_the_import_step() {
    let home = home(AUTO_VIEW);
    let (code, _, err) =
        run(home
            .cy()
            .args(["k8s", "kubeconfig", "prod-data", "--out", "/nonexistent/x"]));
    assert_eq!(code, 1);
    assert!(err.contains("cy k8s import prod-data"), "{err}");
}

#[test]
fn invalid_cluster_names_are_usage_errors() {
    let home = home("");
    let (code, _, err) = run(home.cy().args(["k8s", "check", "../etc"]));
    assert_eq!(code, 2, "{err}");
}

// Named roles (k8s-roles).

const OPERATOR_TOKEN: &str = "optokPLANTED0123456789";
const OPERATOR: &str = "agent-dagster-operator";
const AUTO_OPERATOR: &str =
    "[[rule]]\ncapability = \"k8s:acme-data#dagster-operator\"\nverdict = \"auto\"\n";

const ROLES: &str = r#"
[plugins.k8s.config.roles.dagster-operator]
namespace = "dagster"
rules = [
  { api_groups = [""], resources = ["pods"], verbs = ["get", "list", "create", "delete"] },
  { api_groups = [""], resources = ["pods/log"], verbs = ["get"] },
  { api_groups = [""], resources = ["pods/portforward"], verbs = ["create"] },
  { api_groups = ["batch"], resources = ["jobs"], verbs = ["get", "create", "delete"] },
]
"#;

/// The rules the role's binding grants in `dagster`, as a rules review reports them.
fn operator_rules() -> Vec<Value> {
    vec![
        rule(&[""], &["pods"], &[], &["get", "list", "create", "delete"]),
        rule(&[""], &["pods/log"], &[], &["get"]),
        rule(&[""], &["pods/portforward"], &[], &["create"]),
        rule(&["batch"], &["jobs"], &[], &["get", "create", "delete"]),
    ]
}

/// A home whose minter may mint `agent-viewer` and `agent-dagster-operator`, with `roles`
/// declared and the operator's rules review answering `operator`.
fn role_home(policy: &str, roles: &str, operator: &[Value]) -> Home {
    let home = home(policy);
    let fix = home.fix();
    let config = std::fs::read_to_string(home.config().join("cylinder.toml")).unwrap();
    std::fs::write(home.config().join("cylinder.toml"), config + roles).unwrap();
    std::fs::write(
        fix.join(format!("rules.{MINTER_TOKEN}.cylinder")),
        review(&[rule(
            &[""],
            &["serviceaccounts/token"],
            &["agent-viewer", OPERATOR],
            &["create"],
        )]),
    )
    .unwrap();
    std::fs::write(fix.join(format!("token.{OPERATOR}")), OPERATOR_TOKEN).unwrap();
    std::fs::write(
        fix.join(format!("rules.{OPERATOR_TOKEN}.dagster")),
        review(operator),
    )
    .unwrap();
    std::fs::write(fix.join(format!("rules.{OPERATOR_TOKEN}")), review(&[])).unwrap();
    home
}

fn assert_no_tokens(outputs: &[&str]) {
    assert_clean(outputs);
    for out in outputs {
        assert!(!out.contains(OPERATOR_TOKEN), "role token in output: {out}");
    }
}

fn role_kubeconfig(home: &Home, out: &std::path::Path, extra: &[&str]) -> (i32, String, String) {
    let mut args = vec![
        "k8s",
        "kubeconfig",
        "acme-data",
        "--out",
        out.to_str().unwrap(),
    ];
    args.extend_from_slice(extra);
    run(home.cy().args(&args))
}

#[test]
fn manifest_lists_declared_roles() {
    let home = role_home("", ROLES, &operator_rules());
    let (code, out, err) = run(home.cy().args(["k8s", "manifest", "acme-data"]));
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("resourceNames: [\"agent-viewer\", \"agent-dagster-operator\"]"),
        "{out}"
    );
    let role = out
        .split("---")
        .find(|d| d.contains("kind: Role\n") && d.contains("cylinder-dagster-operator"))
        .unwrap();
    assert!(role.contains("namespace: dagster"), "{role}");
    assert_eq!(role.matches("- apiGroups").count(), 4, "{role}");
    assert!(
        role.contains("apiGroups: [\"batch\"]\n    resources: [\"jobs\"]"),
        "{role}"
    );
    assert!(
        out.contains("name: agent-dagster-operator\n  namespace: cylinder"),
        "{out}"
    );
    assert!(
        home.log("kubectl.log").is_empty(),
        "manifest contacts no cluster"
    );
}

#[test]
fn role_in_the_minter_namespace_is_refused() {
    let home = role_home(
        "",
        &ROLES.replace("namespace = \"dagster\"", "namespace = \"cylinder\""),
        &operator_rules(),
    );
    let (code, _, err) = run(home.cy().args(["k8s", "manifest", "acme-data"]));
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("minter namespace"), "{err}");
    let (code, _, err) = import(&home, "acme-data", MINTER_TOKEN);
    assert_eq!(code, 2, "{err}");
    assert!(home.log("kubectl.log").is_empty(), "{err}");
}

#[test]
fn secrets_in_a_role_is_a_config_error() {
    let home = role_home(
        "",
        &ROLES.replace("resources = [\"pods/log\"]", "resources = [\"secrets\"]"),
        &operator_rules(),
    );
    for args in [
        &["k8s", "manifest", "acme-data"][..],
        &["k8s", "check", "acme-data"][..],
    ] {
        let (code, _, err) = run(home.cy().args(args));
        assert_ne!(code, 0, "{args:?}");
        assert!(err.contains("k8s role `dagster-operator`"), "{err}");
        assert!(err.contains("`secrets` is never allowed"), "{err}");
    }
    assert_eq!(home.log("kubectl.log"), "");
}

#[test]
fn minter_for_an_undeclared_account_is_refused() {
    let home = role_home("", "", &operator_rules());
    let (code, out, err) = import(&home, "acme-data", MINTER_TOKEN);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("not a narrow minter"), "{err}");
    assert!(err.contains("agent-dagster-operator"), "{err}");
    assert!(!home.state().join("root/k8s/acme-data.json").exists());
    assert!(
        !home.log("kubectl.log").contains("create token"),
        "a broad minter mints nothing"
    );
}

#[test]
fn broad_role_refuses_the_import() {
    let mut broad = operator_rules();
    broad.push(rule(&[""], &["configmaps"], &[], &["get"]));
    let home = role_home("", ROLES, &broad);
    let (code, out, err) = import(&home, "acme-data", MINTER_TOKEN);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("role `dagster-operator`"), "{err}");
    assert!(err.contains("get configmaps"), "{err}");
    assert!(!home.state().join("root/k8s/acme-data.json").exists());
    assert!(
        !audit_actions(&home)
            .iter()
            .any(|(a, _)| a == "k8s.minter.import")
    );
    let root = home.state().join("root/k8s");
    let left: Vec<String> = std::fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with('.'))
        .collect();
    assert!(left.is_empty(), "{left:?}");
    assert_no_tokens(&[&out, &err]);
}

#[test]
fn check_reports_a_widened_role() {
    let home = role_home("", ROLES, &operator_rules());
    let (code, out, err) = import(&home, "acme-data", MINTER_TOKEN);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        out.contains("role dagster-operator (namespace dagster): verified"),
        "{out}"
    );
    // The role was reviewed in its namespace, the minter's and the two others.
    let log = home.log("kubectl.log");
    assert_eq!(
        log.matches("create token agent-dagster-operator --duration=600s")
            .count(),
        1,
        "{log}"
    );
    let mut wider = operator_rules();
    wider.push(rule(&[""], &["configmaps"], &[], &["get"]));
    std::fs::write(
        home.fix().join(format!("rules.{OPERATOR_TOKEN}.dagster")),
        review(&wider),
    )
    .unwrap();
    let (code, out, err) = run(home.cy().args(["k8s", "check", "acme-data", "--json"]));
    assert_eq!(code, 1, "{out}{err}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert!(v["problem"].as_str().unwrap().contains("configmaps"), "{v}");
    assert_eq!(v["review"]["roles"][0]["status"], "broader-than-declared");
    assert_no_tokens(&[&out, &err]);
}

#[test]
fn undeployed_role_is_reported_not_set_up() {
    let home = role_home("", ROLES, &operator_rules());
    // The applied minter role still lists only agent-viewer.
    std::fs::write(
        home.fix().join(format!("rules.{MINTER_TOKEN}.cylinder")),
        review(&[minting()]),
    )
    .unwrap();
    let (code, out, err) = import(&home, "acme-data", MINTER_TOKEN);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        out.contains("role dagster-operator (namespace dagster): not set up"),
        "{out}"
    );
    assert!(!home.log("kubectl.log").contains("create token"));
}

#[test]
fn auto_role_writes_a_verified_kubeconfig() {
    let home = role_home(AUTO_OPERATOR, ROLES, &operator_rules());
    assert_eq!(import(&home, "acme-data", MINTER_TOKEN).0, 0);
    let file = home.dir.path().join("operator-kubeconfig");
    let (code, out, err) = role_kubeconfig(&home, &file, &["--role", "dagster-operator"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        out.contains("role dagster-operator, namespace dagster"),
        "{out}"
    );
    assert_eq!(mode(&file), 0o600);
    let config: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(config["users"][0]["name"], OPERATOR);
    assert_eq!(
        config["users"][0]["user"],
        json!({ "token": OPERATOR_TOKEN })
    );
    assert_eq!(config["contexts"][0]["context"]["namespace"], "dagster");
    let log = home.log("kubectl.log");
    assert!(
        log.contains("--namespace=cylinder create token agent-dagster-operator --duration=3600s"),
        "{log}"
    );
    assert!(audit_actions(&home).contains(&("k8s.role.mint".to_owned(), "acme-data".to_owned())));
    assert_no_tokens(&[&out, &err]);
}

#[test]
fn widened_role_writes_nothing() {
    let home = role_home(AUTO_OPERATOR, ROLES, &operator_rules());
    assert_eq!(import(&home, "acme-data", MINTER_TOKEN).0, 0);
    let mut wider = operator_rules();
    wider.push(rule(&[""], &["pods/exec"], &[], &["create"]));
    std::fs::write(
        home.fix().join(format!("rules.{OPERATOR_TOKEN}.dagster")),
        review(&wider),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("operator");
    let (code, out, err) = role_kubeconfig(&home, &file, &["--role", "dagster-operator"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("broader than declared"), "{err}");
    assert!(err.contains("create pods/exec"), "{err}");
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        0,
        "no kubeconfig and no scratch file"
    );
    assert!(
        !audit_actions(&home)
            .iter()
            .any(|(a, _)| a == "k8s.role.mint")
    );
    assert_no_tokens(&[&out, &err]);
}

#[test]
fn unknown_role_is_a_usage_error() {
    let home = role_home(AUTO_OPERATOR, ROLES, &operator_rules());
    assert_eq!(import(&home, "acme-data", MINTER_TOKEN).0, 0);
    std::fs::remove_file(home.fix().join("kubectl.log")).unwrap();
    let file = home.dir.path().join("admin");
    let (code, _, err) = role_kubeconfig(&home, &file, &["--role", "admin"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("no k8s role `admin`"), "{err}");
    assert!(!file.exists());
    assert_eq!(home.log("kubectl.log"), "");
}

#[test]
fn role_without_a_rule_is_pending() {
    let home = role_home(AUTO_VIEW, ROLES, &operator_rules());
    assert_eq!(import(&home, "acme-data", MINTER_TOKEN).0, 0);
    std::fs::remove_file(home.fix().join("kubectl.log")).unwrap();
    let file = home.dir.path().join("operator");
    let (code, out, _) = role_kubeconfig(&home, &file, &["--role", "dagster-operator"]);
    assert_eq!(code, 3, "{out}");
    assert!(
        out.contains("pending: k8s:acme-data#dagster-operator is strong"),
        "{out}"
    );
    assert!(!file.exists());
    assert_eq!(home.log("kubectl.log"), "");
    let denied = role_home(
        "[[rule]]\ncapability = \"k8s:*#dagster-operator\"\nverdict = \"deny\"\n",
        ROLES,
        &operator_rules(),
    );
    assert_eq!(import(&denied, "acme-data", MINTER_TOKEN).0, 0);
    let (code, out, _) = role_kubeconfig(&denied, &file, &["--role", "dagster-operator"]);
    assert_eq!(code, 4, "{out}");
    assert!(!file.exists());
}

#[test]
fn view_is_unchanged_with_roles_declared() {
    let home = role_home(AUTO_VIEW, ROLES, &operator_rules());
    assert_eq!(import(&home, "acme-data", MINTER_TOKEN).0, 0);
    for extra in [&[][..], &["--role", "view"][..]] {
        let file = home.dir.path().join("view");
        let (code, out, err) = role_kubeconfig(&home, &file, extra);
        assert_eq!(code, 0, "{out}{err}");
        let config: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(config["users"][0]["name"], "agent-viewer");
        assert_eq!(config["users"][0]["user"], json!({ "token": VIEW_TOKEN }));
        assert_eq!(config["contexts"][0]["context"]["namespace"], "cylinder");
        assert_no_tokens(&[&out, &err]);
    }
    let minted: Vec<_> = audit_actions(&home)
        .into_iter()
        .filter(|(a, _)| ["k8s.view.mint", "k8s.role.mint"].contains(&a.as_str()))
        .collect();
    let view = ("k8s.view.mint".to_owned(), "acme-data".to_owned());
    assert_eq!(minted, [view.clone(), view]);
}

/// Rules without a requester, as an owner writes them: whoever is not in a grant gets every
/// kubeconfig they name, a job gets none and is told why.
#[test]
fn rules_for_everyone_serve_calls_outside_a_grant() {
    let second = "agent-pod-runner";
    let token = "podtokPLANTED0123456789";
    let roles = format!(
        "{ROLES}\n[plugins.k8s.config.roles.pod-runner]\nnamespace = \"work\"\nrules = [\n  \
         {{ api_groups = [\"\"], resources = [\"pods\"], verbs = [\"create\"] }},\n]\n"
    );
    let names = ["view", "dagster-operator", "pod-runner"];
    let policy = names
        .map(|n| format!("[[rule]]\ncapability = \"k8s:acme-data#{n}\"\nverdict = \"auto\"\n"))
        .concat();
    let home = role_home(&policy, &roles, &operator_rules());
    let fix = home.fix();
    let may_mint = rule(
        &[""],
        &["serviceaccounts/token"],
        &["agent-viewer", OPERATOR, second],
        &["create"],
    );
    std::fs::write(
        fix.join(format!("rules.{MINTER_TOKEN}.cylinder")),
        review(&[may_mint]),
    )
    .unwrap();
    std::fs::write(fix.join(format!("token.{second}")), token).unwrap();
    std::fs::write(
        fix.join(format!("rules.{token}.work")),
        review(&[rule(&[""], &["pods"], &[], &["create"])]),
    )
    .unwrap();
    std::fs::write(fix.join(format!("rules.{token}")), review(&[])).unwrap();
    assert_eq!(import(&home, "acme-data", MINTER_TOKEN).0, 0);
    for name in names {
        let file = home.dir.path().join(name);
        let call = |job: bool| {
            let mut cmd = home.cy();
            if job {
                cmd.env("CYLINDER_GRANT", "g_0123456789abcdef");
            }
            cmd.args(["k8s", "kubeconfig", "acme-data", "--role", name, "--out"])
                .arg(&file);
            run(&mut cmd)
        };
        let (code, out, err) = call(true);
        assert_eq!(code, 3, "{name}: {out}{err}");
        assert!(out.contains("comes from inside a grant"), "{out}");
        assert!(out.contains("outside `cy run`"), "{out}");
        assert!(!file.exists());
        let (code, out, err) = call(false);
        assert_eq!(code, 0, "{name}: {out}{err}");
        assert!(file.exists());
    }
}

// The guards of installed plugins: a kubeconfig goes out at once and without a grant.

/// Installs a script guard that runs `body`; what it was asked is in `asked.json`.
fn guard(home: &Home, name: &str, body: &str) {
    let dir = home.dir.path().join("src").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = format!(
        "name = \"{name}\"\nversion = \"1\"\nkind = \"script\"\n[guard]\nrun = \"./guard.sh\"\n"
    );
    std::fs::write(dir.join("cylinder-plugin.toml"), manifest).unwrap();
    let asked = home.dir.path().join("asked.json");
    let script = dir.join("guard.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\ncat > '{}'\n{body}\n", asked.display()),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let policy = home.config().join("policy.toml");
    let rules = std::fs::read_to_string(&policy).unwrap();
    let allow = "[[rule]]\ncapability = \"cylinder:plugins/*#install\"\nverdict = \"auto\"\n";
    std::fs::write(&policy, format!("{rules}\n{allow}")).unwrap();
    let (code, out, err) =
        run(home
            .cy()
            .args(["plugin", "add", dir.to_str().unwrap(), "--unsigned"]));
    assert_eq!(code, 0, "{out}{err}");
}

fn asked(home: &Home) -> Option<Value> {
    let text = std::fs::read_to_string(home.dir.path().join("asked.json")).ok()?;
    Some(serde_json::from_str(&text).unwrap())
}

fn says(answer: &Value) -> String {
    format!("printf '%s' '{answer}'")
}

fn records(home: &Home, action: &str) -> Vec<Value> {
    let journal = cylinder::state::open(&home.state()).unwrap();
    cylinder_core::audit::records(journal.store())
        .unwrap()
        .into_iter()
        .filter(|r| r.action == action)
        .map(|r| serde_json::from_str(&r.data).unwrap())
        .collect()
}

const VIEW_CAP: &str = "k8s:acme-data#view";
const ROLE_CAP: &str = "k8s:acme-data#dagster-operator";

/// A home where policy hands out both kinds, with one guard.
fn guarded_home(name: &str, body: &str) -> Home {
    let home = role_home(
        &format!("{AUTO_VIEW}{AUTO_OPERATOR}"),
        ROLES,
        &operator_rules(),
    );
    assert_eq!(import(&home, "acme-data", MINTER_TOKEN).0, 0);
    guard(&home, name, body);
    home
}

/// The view and the role kubeconfig: capability, arguments and the start of the audit action.
const KINDS: [(&str, &[&str], &str); 2] = [
    (VIEW_CAP, &[], "k8s.view"),
    (ROLE_CAP, &["--role", "dagster-operator"], "k8s.role"),
];

#[test]
fn a_guard_refuses_a_kubeconfig_the_rules_allow() {
    for (capability, args, action) in KINDS {
        let answer = json!({ "levels": { capability: "deny" }, "reason": "not at night" });
        let home = guarded_home("office-hours", &says(&answer));
        let file = home.dir.path().join("kubeconfig");
        let (code, out, err) = role_kubeconfig(&home, &file, args);
        assert_eq!(code, 4, "{out}{err}");
        assert!(
            out.contains("refused by plugin office-hours: \"not at night\""),
            "{out}"
        );
        let (code, out, _) = role_kubeconfig(&home, &file, &[args, &["--json"]].concat());
        assert_eq!(code, 4);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["code"], "grant.denied_by_plugin", "{v}");
        assert_eq!(v["plugin"], "office-hours");
        assert_eq!(v["reason"], "not at night");
        assert!(!file.exists());
        assert!(!home.log("kubectl.log").contains("--duration=3600s"));
        let audit = records(&home, &format!("{action}.refused"));
        assert_eq!(audit.len(), 2);
        assert_eq!(audit[0]["decided_by"], "plugin");
        assert_eq!(audit[0]["plugin"], "office-hours");
        assert_eq!(audit[0]["capability"], capability);
        assert_eq!(
            records(&home, &format!("{action}.mint")),
            Vec::<Value>::new()
        );
    }
}

#[test]
fn a_broken_guard_refuses_a_kubeconfig() {
    let home = guarded_home("broken-one", "exit 1");
    let file = home.dir.path().join("kubeconfig");
    for (_, args, _) in KINDS {
        let (code, out, err) = role_kubeconfig(&home, &file, args);
        assert_eq!(code, 4, "{out}{err}");
        assert!(out.contains("cy plugin disable broken-one"), "{out}");
        assert!(!file.exists());
    }
}

/// Nobody approves a kubeconfig, so one that a guard raises is not minted.
#[test]
fn a_kubeconfig_a_guard_raises_is_not_minted() {
    for (capability, args, action) in KINDS {
        let answer = json!({ "levels": { capability: "word" }, "reason": "ask first" });
        let home = guarded_home("careful", &says(&answer));
        let file = home.dir.path().join("kubeconfig");
        let (code, out, err) = role_kubeconfig(&home, &file, args);
        assert_eq!(code, 3, "{out}{err}");
        assert!(
            out.contains("raised to word by plugin careful, which says: \"ask first\""),
            "{out}"
        );
        assert!(out.contains("cy plugin disable careful"), "{out}");
        assert!(!file.exists());
        let audit = records(&home, &format!("{action}.refused"));
        assert_eq!(audit[0]["verdict"], "word");
        assert_eq!(audit[0]["plugin"], "careful");
    }
}

#[test]
fn a_guard_shortens_a_kubeconfig() {
    let home = guarded_home("short", &says(&json!({ "max_ttl_ms": 900_000 })));
    let file = home.dir.path().join("kubeconfig");
    for (_, args, action) in KINDS {
        let (code, out, err) = role_kubeconfig(&home, &file, args);
        assert_eq!(code, 0, "{out}{err}");
        assert!(
            out.contains("lifetime shortened to 15m by plugin short"),
            "{out}"
        );
        let audit = records(&home, &format!("{action}.mint"));
        assert_eq!(audit[0]["guards"][0]["max_ttl_ms"], 900_000);
    }
    let log = home.log("kubectl.log");
    for account in ["agent-viewer", OPERATOR] {
        let minted = format!("create token {account} --duration=900s");
        assert!(log.contains(&minted), "{log}");
        assert!(!log.contains(&format!("create token {account} --duration=3600s")));
    }
    // It lengthens nothing.
    let (code, out, _) = role_kubeconfig(&home, &file, &["--duration-secs", "600"]);
    assert_eq!(code, 0);
    assert!(!out.contains("shortened"), "{out}");
    assert!(
        home.log("kubectl.log")
            .contains("agent-viewer --duration=600s")
    );
}

/// Kubernetes gives no token for less than ten minutes. A guard that wants less gets a refusal, not
/// a longer token than it allowed.
#[test]
fn a_lifetime_kubernetes_cannot_give_is_a_refusal() {
    let answer = json!({ "max_ttl_ms": 300_000, "reason": "briefly" });
    let home = guarded_home("short", &says(&answer));
    let file = home.dir.path().join("kubeconfig");
    let (code, out, err) = role_kubeconfig(&home, &file, &[]);
    assert_eq!(code, 4, "{out}{err}");
    assert!(
        out.contains("refused by plugin short: \"briefly\""),
        "{out}"
    );
    assert!(
        out.contains("at most 5m, and this access cannot be given for less than 10m"),
        "{out}"
    );
    assert!(!file.exists());
    assert_eq!(records(&home, "k8s.view.refused")[0]["plugin"], "short");
}

#[test]
fn a_guard_sees_who_wants_a_kubeconfig_and_for_how_long() {
    let home = guarded_home("watcher", "printf '{}'");
    let file = home.dir.path().join("kubeconfig");
    let (code, out, err) = role_kubeconfig(
        &home,
        &file,
        &["--role", "dagster-operator", "--duration-secs", "1200"],
    );
    assert_eq!(code, 0, "{out}{err}");
    let seen = asked(&home).unwrap();
    assert_eq!(seen["requester"]["role"], "orchestrator");
    assert_eq!(seen["max_ttl_ms"], 1_200_000);
    assert_eq!(
        seen["capabilities"],
        json!([{ "capability": ROLE_CAP, "level": "auto", "labels": [] }])
    );
    // A job, where a rule allows it.
    let policy = home.config().join("policy.toml");
    let rules = std::fs::read_to_string(&policy).unwrap();
    let job = "[[rule]]\ncapability = \"k8s:*#view\"\nverdict = \"auto\"\nrequester = \"job\"\n";
    std::fs::write(&policy, format!("{rules}\n{job}")).unwrap();
    let args = ["k8s", "kubeconfig", "acme-data", "--out"];
    let (code, out, err) = run(home
        .cy()
        .env("CYLINDER_GRANT", "g_123")
        .args(args)
        .arg(&file));
    assert_eq!(code, 0, "{out}{err}");
    let seen = asked(&home).unwrap();
    assert_eq!(seen["requester"]["role"], "job");
    assert_eq!(seen["requester"]["parent_grant"], "g_123");
}

/// Nothing is asked when nothing would be handed out: the rules refuse, or the call is wrong.
#[test]
fn no_guard_is_asked_about_a_kubeconfig_nobody_gets() {
    let home = guarded_home("watcher", "printf '{}'");
    let file = home.dir.path().join("kubeconfig");
    assert_eq!(
        role_kubeconfig(&home, &file, &["--duration-secs", "60"]).0,
        2
    );
    assert_eq!(asked(&home), None);
    let policy = home.config().join("policy.toml");
    let rules = std::fs::read_to_string(&policy).unwrap();
    std::fs::write(&policy, rules.replace("\"auto\"", "\"word\"")).unwrap();
    for (_, args, _) in KINDS {
        assert_eq!(role_kubeconfig(&home, &file, args).0, 3);
    }
    assert_eq!(asked(&home), None);
}

/// Scripts call this all day. Without an installed plugin the result, the record and the programs
/// started are what they were before guards, and settings only a guard would be told are not read.
#[test]
fn without_plugins_a_kubeconfig_costs_nothing_more() {
    let home = home(AUTO_VIEW);
    assert_eq!(import(&home, "acme-data", MINTER_TOKEN).0, 0);
    let config = home.config().join("cylinder.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("{text}\n[grants]\nmax_ttl = \"never\"\n")).unwrap();
    let before = home.log("kubectl.log").lines().count();
    let file = home.dir.path().join("kubeconfig");
    let (code, out, err) = role_kubeconfig(&home, &file, &["--json"]);
    assert_eq!(code, 0, "{out}{err}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert!(v.get("guards").is_none(), "{v}");
    assert!(records(&home, "k8s.view.mint")[0].get("guards").is_none());
    assert_eq!(home.log("kubectl.log").lines().count(), before + 1);
}
