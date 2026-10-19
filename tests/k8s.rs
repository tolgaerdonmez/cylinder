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
fn view_is_pending_without_an_auto_rule() {
    let home = home("");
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
