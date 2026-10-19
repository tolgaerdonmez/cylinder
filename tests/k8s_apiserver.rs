//! K-6 against a real, throwaway Kubernetes API server (etcd + kube-apiserver on loopback).
//!
//! Runs only when `CYLINDER_TEST_KUBE_BIN` names a directory with `etcd`, `kube-apiserver` and
//! `kube-controller-manager` (optionally `kubectl`; otherwise `kubectl` from `PATH`); `openssl`
//! must be on `PATH`. Otherwise it reports itself skipped, so the nix sandbox build passes.
//! Every `kubectl` call uses an explicit kubeconfig and a private home: the owner's `~/.kube` is
//! never touched.

mod fake;

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use fake::{Home, run};

const ADMIN_TOKEN: &str = "cylinder-test-admin-token";

struct Kids(Vec<Child>);

impl Drop for Kids {
    fn drop(&mut self) {
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Cluster {
    dir: PathBuf,
    kubectl: PathBuf,
    admin: PathBuf,
    kids: Kids,
}

impl Cluster {
    fn kubectl(&self, kubeconfig: &Path, args: &[&str], stdin: Option<&str>) -> (bool, String) {
        let home = self.dir.join("kubectl-home");
        std::fs::create_dir_all(&home).unwrap();
        let mut cmd = Command::new(&self.kubectl);
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &home)
            .env("KUBERC", "off")
            .arg(format!("--kubeconfig={}", kubeconfig.display()))
            .arg(format!("--cache-dir={}", home.join("cache").display()))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        if let Some(input) = stdin {
            use std::io::Write as _;
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
        } else {
            drop(child.stdin.take());
        }
        let out = child.wait_with_output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.success(), text)
    }

    /// A flattened (CA embedded) kubeconfig for `token`.
    fn kubeconfig(&self, name: &str, token: &str) -> PathBuf {
        let raw = self.dir.join(format!("{name}.raw.json"));
        let port = std::fs::read_to_string(self.dir.join("port")).unwrap();
        let config = serde_json::json!({
            "apiVersion": "v1",
            "kind": "Config",
            "current-context": "test",
            "contexts": [{ "name": "test", "context": { "cluster": "test", "user": "u" } }],
            "clusters": [{ "name": "test", "cluster": {
                "server": format!("https://127.0.0.1:{port}"),
                "certificate-authority": self.dir.join("certs/apiserver.crt"),
            } }],
            "users": [{ "name": "u", "user": { "token": token } }],
        });
        std::fs::write(&raw, config.to_string()).unwrap();
        let (ok, flat) = self.kubectl(
            &raw,
            &["config", "view", "--raw", "--flatten", "-o", "json"],
            None,
        );
        assert!(ok, "{flat}");
        let path = self.dir.join(format!("{name}.json"));
        std::fs::write(&path, flat).unwrap();
        path
    }

    fn start(bin: &Path) -> Self {
        let dir = tempfile::tempdir().unwrap().keep();
        let kubectl = if bin.join("kubectl").exists() {
            bin.join("kubectl")
        } else {
            PathBuf::from("kubectl")
        };
        let mut cluster = Self {
            kids: Kids(Vec::new()),
            kubectl,
            admin: PathBuf::new(),
            dir,
        };
        cluster.spawn_api_server(bin);
        let deadline = Instant::now() + Duration::from_secs(90);
        while !cluster.dir.join("certs/apiserver.crt").exists() {
            assert!(
                Instant::now() < deadline,
                "kube-apiserver wrote no certificate"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
        cluster.admin = cluster.kubeconfig("admin", ADMIN_TOKEN);
        cluster.wait(deadline, &["get", "--raw", "/readyz"], |out| {
            out.trim() == "ok"
        });
        // `view` is an aggregated cluster role: only the controller manager fills in its rules.
        let manager = Command::new(bin.join("kube-controller-manager"))
            .arg(format!("--kubeconfig={}", cluster.admin.display()))
            .arg("--controllers=clusterrole-aggregation")
            .arg("--leader-elect=false")
            .arg("--bind-address=127.0.0.1")
            .arg(format!("--secure-port={}", free_port()))
            .stdout(cluster.log("manager.log"))
            .stderr(cluster.log("manager.err"))
            .spawn()
            .unwrap();
        cluster.kids.0.push(manager);
        cluster.wait(
            deadline,
            &[
                "get",
                "clusterrole",
                "view",
                "-o",
                "jsonpath={.rules[*].verbs}",
            ],
            |out| out.contains("list"),
        );
        cluster
    }

    fn log(&self, name: &str) -> std::fs::File {
        std::fs::File::create(self.dir.join(name)).unwrap()
    }

    /// Polls an admin `kubectl` call until `done` accepts its output.
    fn wait(&self, deadline: Instant, args: &[&str], done: impl Fn(&str) -> bool) {
        loop {
            let (ok, out) = self.kubectl(&self.admin, args, None);
            if ok && done(&out) {
                return;
            }
            assert!(Instant::now() < deadline, "kubectl {args:?}: {out}");
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Starts etcd and kube-apiserver (RBAC, a static admin token, service account signing).
    fn spawn_api_server(&mut self, bin: &Path) {
        let dir = self.dir.clone();
        std::fs::create_dir_all(dir.join("certs")).unwrap();
        for args in [
            vec!["genrsa", "-out", "sa.key", "2048"],
            vec!["rsa", "-in", "sa.key", "-pubout", "-out", "sa.pub"],
        ] {
            let ok = Command::new("openssl")
                .args(&args)
                .current_dir(&dir)
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success();
            assert!(ok, "openssl {args:?}");
        }
        std::fs::write(
            dir.join("tokens.csv"),
            format!("{ADMIN_TOKEN},admin,admin-uid,system:masters\n"),
        )
        .unwrap();
        let (client, peer, secure) = (free_port(), free_port(), free_port());
        let etcd = Command::new(bin.join("etcd"))
            .arg(format!("--data-dir={}", dir.join("etcd").display()))
            .arg(format!("--listen-client-urls=http://127.0.0.1:{client}"))
            .arg(format!("--advertise-client-urls=http://127.0.0.1:{client}"))
            .arg(format!("--listen-peer-urls=http://127.0.0.1:{peer}"))
            .arg(format!(
                "--initial-advertise-peer-urls=http://127.0.0.1:{peer}"
            ))
            .arg(format!("--initial-cluster=default=http://127.0.0.1:{peer}"))
            .stdout(self.log("etcd.log"))
            .stderr(self.log("etcd.err"))
            .spawn()
            .unwrap();
        self.kids.0.push(etcd);
        let path = |name: &str| dir.join(name).display().to_string();
        let apiserver = Command::new(bin.join("kube-apiserver"))
            .arg(format!("--etcd-servers=http://127.0.0.1:{client}"))
            .arg(format!("--secure-port={secure}"))
            .args([
                "--bind-address=127.0.0.1",
                "--advertise-address=127.0.0.1",
                "--endpoint-reconciler-type=none",
                "--service-cluster-ip-range=10.0.0.0/24",
                "--authorization-mode=RBAC",
                "--service-account-issuer=https://kubernetes.default.svc",
            ])
            .arg(format!("--cert-dir={}", path("certs")))
            .arg(format!("--token-auth-file={}", path("tokens.csv")))
            .arg(format!("--service-account-key-file={}", path("sa.pub")))
            .arg(format!(
                "--service-account-signing-key-file={}",
                path("sa.key")
            ))
            .stdout(self.log("apiserver.log"))
            .stderr(self.log("apiserver.err"))
            .spawn()
            .unwrap();
        self.kids.0.push(apiserver);
        std::fs::write(dir.join("port"), secure.to_string()).unwrap();
    }
}

/// The resource rows of `kubectl auth can-i --list`: (resource, `[names]`, `[verbs]`).
fn can_i_rows(table: &str) -> Vec<(String, String, String)> {
    table
        .lines()
        .skip(1)
        .filter(|l| !l.starts_with(' '))
        .map(|l| {
            let resource = l.split_whitespace().next().unwrap_or_default().to_owned();
            let groups: Vec<String> = l
                .split('[')
                .skip(1)
                .map(|g| format!("[{}]", g.split(']').next().unwrap_or_default()))
                .collect();
            // Columns after the resource: non-resource URLs, resource names, verbs.
            (resource, groups[1].clone(), groups[2].clone())
        })
        .collect()
}

/// The rows every authenticated identity has.
const BASELINE: [&str; 4] = [
    "selfsubjectreviews.authentication.k8s.io",
    "selfsubjectaccessreviews.authorization.k8s.io",
    "selfsubjectrulesreviews.authorization.k8s.io",
    "clustertrustbundles.certificates.k8s.io",
];

/// Applies `cy k8s manifest` as admin and returns the manifest and a minter token kubeconfig.
fn set_up(cluster: &Cluster, home: &Home) -> (String, String, PathBuf) {
    let (code, manifest, _) =
        run(home
            .cy()
            .args(["k8s", "manifest", "test", "--namespace", "cylinder"]));
    assert_eq!(code, 0);
    let (ok, applied) = cluster.kubectl(&cluster.admin, &["apply", "-f", "-"], Some(&manifest));
    assert!(ok, "{applied}");
    eprintln!("applied manifest:\n{applied}");
    let (ok, token) = cluster.kubectl(
        &cluster.admin,
        &[
            "-n",
            "cylinder",
            "create",
            "token",
            "cylinder-minter",
            "--duration=24h",
        ],
        None,
    );
    assert!(ok, "{token}");
    let token = token.trim().to_owned();
    let kubeconfig = cluster.kubeconfig("minter", &token);
    (manifest, token, kubeconfig)
}

/// The K-6 acceptance check: `auth can-i --list` with the minter shows only the minting verb.
fn assert_minter_can_only_mint(cluster: &Cluster, minter: &Path) {
    let (ok, table) = cluster.kubectl(minter, &["auth", "can-i", "--list", "-n", "cylinder"], None);
    assert!(ok, "{table}");
    eprintln!("kubectl auth can-i --list -n cylinder (minter):\n{table}");
    let rows = can_i_rows(&table);
    let beyond: Vec<_> = rows
        .iter()
        .filter(|(r, _, _)| !BASELINE.contains(&r.as_str()))
        .collect();
    assert_eq!(
        beyond,
        [&(
            "serviceaccounts/token".to_owned(),
            "[agent-viewer]".to_owned(),
            "[create]".to_owned()
        )],
        "{table}"
    );
    let (ok, table) = cluster.kubectl(
        minter,
        &["auth", "can-i", "--list", "-n", "kube-system"],
        None,
    );
    assert!(ok, "{table}");
    assert!(
        can_i_rows(&table)
            .iter()
            .all(|(r, _, _)| BASELINE.contains(&r.as_str())),
        "{table}"
    );
    let (ok, out) = cluster.kubectl(
        minter,
        &["-n", "cylinder", "create", "token", "cylinder-minter"],
        None,
    );
    assert!(!ok, "the minter must not mint its own tokens: {out}");
}

/// `cy k8s import` refuses the admin credential and accepts the minter; returns the outputs.
fn import(cluster: &Cluster, home: &Home, minter: &Path) -> Vec<String> {
    let admin_config = std::fs::read_to_string(&cluster.admin).unwrap();
    let (code, out, err) = run(home
        .cy()
        .args(["k8s", "import", "admin", "--namespace", "cylinder"])
        .write_stdin(admin_config));
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("not a narrow minter"), "{err}");
    eprintln!("import of the admin kubeconfig: {}", err.trim());
    assert!(!home.state().join("root/k8s/admin.json").exists());
    let minter_config = std::fs::read_to_string(minter).unwrap();
    let (code, imported, err) = run(home
        .cy()
        .args(["k8s", "import", "test", "--namespace", "cylinder"])
        .write_stdin(minter_config));
    assert_eq!(code, 0, "{imported}{err}");
    eprintln!("import of the minter:\n{imported}");
    let (code, checked, _) = run(home.cy().args(["k8s", "check", "test"]));
    assert_eq!(code, 0, "{checked}");
    vec![out, err, imported, checked]
}

/// A view kubeconfig can read pods but not secrets; returns the output and the view token.
fn view(cluster: &Cluster, home: &Home) -> (String, String) {
    let file = home.dir.path().join("view.json");
    let (code, wrote, err) = run(home.cy().args([
        "k8s",
        "kubeconfig",
        "test",
        "--out",
        file.to_str().unwrap(),
        "--duration-secs",
        "600",
    ]));
    assert_eq!(code, 0, "{wrote}{err}");
    eprintln!("{}", wrote.trim());
    let can = |verb: &str, what: &str| {
        cluster.kubectl(
            &file,
            &["auth", "can-i", verb, what, "-n", "cylinder"],
            None,
        )
    };
    let (ok, out) = can("list", "pods");
    assert!(ok && out.trim() == "yes", "{out}");
    let (ok, out) = can("get", "secrets");
    assert!(!ok && out.trim() == "no", "{out}");
    let (ok, out) = cluster.kubectl(&file, &["get", "pods", "-n", "cylinder"], None);
    assert!(ok, "{out}");
    let (ok, out) = cluster.kubectl(&file, &["get", "secrets", "-n", "kube-system"], None);
    assert!(!ok && out.contains("forbidden"), "{out}");
    eprintln!("view kubeconfig: can list pods, cannot get secrets");
    let config: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let token = config["users"][0]["user"]["token"]
        .as_str()
        .unwrap()
        .to_owned();
    (wrote, token)
}

/// Binding cluster-admin to the minter later is caught by `cy k8s check`.
fn broadened(cluster: &Cluster, home: &Home) -> String {
    let (ok, out) = cluster.kubectl(
        &cluster.admin,
        &[
            "create",
            "clusterrolebinding",
            "oops",
            "--clusterrole=cluster-admin",
            "--serviceaccount=cylinder:cylinder-minter",
        ],
        None,
    );
    assert!(ok, "{out}");
    let (code, out, _) = run(home.cy().args(["k8s", "check", "test"]));
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("MORE THAN ALLOWED"), "{out}");
    eprintln!("after binding cluster-admin, cy k8s check:\n{out}");
    out
}

#[test]
fn minter_against_a_real_api_server() {
    let Some(bin) = std::env::var_os("CYLINDER_TEST_KUBE_BIN").map(PathBuf::from) else {
        eprintln!(
            "skipped: set CYLINDER_TEST_KUBE_BIN to a directory with etcd, kube-apiserver and \
             kube-controller-manager"
        );
        return;
    };
    let cluster = Cluster::start(&bin);
    let home = Home::new();
    home.configure(
        &format!(
            "[plugins.k8s.config]\nkubectl = \"{}\"\n",
            cluster.kubectl.display()
        ),
        "[[rule]]\ncapability = \"k8s:*#view\"\nverdict = \"auto\"\n",
    );
    let (manifest, minter_token, minter) = set_up(&cluster, &home);
    assert_minter_can_only_mint(&cluster, &minter);
    let mut outputs = import(&cluster, &home, &minter);
    let (wrote, view_token) = view(&cluster, &home);
    outputs.extend([manifest, wrote, broadened(&cluster, &home)]);
    for out in &outputs {
        assert!(!out.contains(&minter_token), "minter token in output");
        assert!(!out.contains(&view_token), "view token in output");
    }
    let dir = cluster.dir.clone();
    drop(cluster);
    let _ = std::fs::remove_dir_all(dir);
}
