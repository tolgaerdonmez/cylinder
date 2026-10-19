//! The `k8s` provider: view-only cluster access minted from a credential that can do nothing else.
//!
//! - The owner applies [`manifest`] once with their own admin access: `agent-viewer` (bound to
//!   the built-in `view` cluster role) and `cylinder-minter`, whose role allows only `create` on
//!   `serviceaccounts/token` for `agent-viewer`.
//! - [`Kube::import`] takes the minter's kubeconfig, keeps only a static-token credential, asks
//!   the cluster's own authorizer (`SelfSubjectRulesReview`) what it may do and stores it as root
//!   material only when that is nothing beyond minting (K-6). Cluster-admin is never stored.
//! - [`Kube::mint_view`] mints a short `agent-viewer` token and writes a view-only kubeconfig.
//!
//! Every `kubectl` call is hermetic: explicit kubeconfig, private cache and home, `kuberc` off and
//! an environment cleared except `PATH`, so the owner's `~/.kube/config` is never read.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use cylinder_core::store::now_ms;
use cylinder_core::{Cause, Service, Store};
use rusqlite::params;
use serde::Serialize;
use serde_json::{Value, json};

/// The service account view tokens are minted for.
pub const VIEWER: &str = "agent-viewer";
/// The service account whose token is the root material.
pub const MINTER: &str = "cylinder-minter";
/// The namespace the manifest uses unless told otherwise.
pub const DEFAULT_NAMESPACE: &str = "cylinder";
/// The longest view token, in seconds.
pub const MAX_DURATION_SECS: u32 = 3600;
/// The shortest view token the API server issues, in seconds.
pub const MIN_DURATION_SECS: u32 = 600;
/// The namespaces checked besides the minter's own.
pub const CHECKED_NAMESPACES: [&str; 2] = ["kube-system", "default"];

const TABLE: &str = "CREATE TABLE IF NOT EXISTS k8s_minter (
    cluster TEXT PRIMARY KEY,
    namespace TEXT NOT NULL,
    server TEXT NOT NULL,
    imported_at INTEGER NOT NULL
)";

/// Why a k8s operation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum K8sError {
    /// The caller asked for something out of range (exit 2).
    #[error("{0}")]
    Usage(String),
    /// The credential is not a minter, or the cluster refused.
    #[error("{0}")]
    Refused(String),
    /// Anything else.
    #[error("{0}")]
    Failed(String),
}

fn failed(e: impl std::fmt::Display) -> K8sError {
    K8sError::Failed(e.to_string())
}

/// A bearer token. No `Debug` or `Display`: it is only ever written into a kubeconfig.
pub struct Token(String);

impl Token {
    fn expose(&self) -> &str {
        &self.0
    }
}

/// Whether `s` is a DNS label: 1 to 63 of `[a-z0-9-]`, not starting or ending with `-`.
#[must_use]
pub fn dns_label(s: &str) -> bool {
    (1..=63).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

/// A cluster name as used in `k8s:<cluster>#view` and in file names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cluster(String);

impl Cluster {
    /// Parses a cluster name (a DNS label).
    ///
    /// # Errors
    ///
    /// [`K8sError::Usage`] for anything else.
    pub fn parse(s: &str) -> Result<Self, K8sError> {
        if dns_label(s) {
            Ok(Self(s.to_owned()))
        } else {
            Err(K8sError::Usage(format!(
                "cluster name `{}` must be 1 to 63 of [a-z0-9-]",
                s.chars().take(80).collect::<String>()
            )))
        }
    }

    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The view capability, `k8s:<cluster>#view`.
    #[must_use]
    pub fn view_capability(&self) -> String {
        format!("k8s:{}#view", self.0)
    }
}

fn namespace(s: &str) -> Result<&str, K8sError> {
    if dns_label(s) {
        Ok(s)
    } else {
        Err(K8sError::Usage(format!(
            "namespace `{}` must be 1 to 63 of [a-z0-9-]",
            s.chars().take(80).collect::<String>()
        )))
    }
}

/// The RBAC objects the owner applies once. Contains no credential.
///
/// # Errors
///
/// [`K8sError::Usage`] for an invalid namespace.
pub fn manifest(ns: &str) -> Result<String, K8sError> {
    let ns = namespace(ns)?;
    Ok(format!(
        "# cylinder k8s setup for namespace `{ns}`. Apply once with your own admin access:
#   kubectl apply -f <this file>
# Then create the minter's token and import it on the box (the token never needs a file):
#   kubectl -n {ns} create token {MINTER} --duration=8760h
# and pipe a kubeconfig using it into `cy k8s import <cluster> --namespace {ns}`.
apiVersion: v1
kind: Namespace
metadata:
  name: {ns}
---
apiVersion: v1
kind: ServiceAccount
metadata:
  name: {VIEWER}
  namespace: {ns}
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata:
  name: cylinder-{ns}-{VIEWER}
roleRef:
  apiGroup: rbac.authorization.k8s.io
  kind: ClusterRole
  name: view
subjects:
  - kind: ServiceAccount
    name: {VIEWER}
    namespace: {ns}
---
apiVersion: v1
kind: ServiceAccount
metadata:
  name: {MINTER}
  namespace: {ns}
---
apiVersion: rbac.authorization.k8s.io/v1
kind: Role
metadata:
  name: {MINTER}
  namespace: {ns}
rules:
  - apiGroups: [\"\"]
    resources: [\"serviceaccounts/token\"]
    resourceNames: [\"{VIEWER}\"]
    verbs: [\"create\"]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: RoleBinding
metadata:
  name: {MINTER}
  namespace: {ns}
roleRef:
  apiGroup: rbac.authorization.k8s.io
  kind: Role
  name: {MINTER}
subjects:
  - kind: ServiceAccount
    name: {MINTER}
    namespace: {ns}
"
    ))
}

/// The `(group, resource, verbs)` every authenticated identity has.
const BASELINE: [(&str, &str, &[&str]); 4] = [
    ("authentication.k8s.io", "selfsubjectreviews", &["create"]),
    (
        "authorization.k8s.io",
        "selfsubjectaccessreviews",
        &["create"],
    ),
    (
        "authorization.k8s.io",
        "selfsubjectrulesreviews",
        &["create"],
    ),
    (
        "certificates.k8s.io",
        "clustertrustbundles",
        &["get", "list", "watch"],
    ),
];

/// The discovery and health URLs every identity may `get`.
const PUBLIC_URLS: [&str; 15] = [
    "/api",
    "/api/*",
    "/apis",
    "/apis/*",
    "/healthz",
    "/livez",
    "/readyz",
    "/version",
    "/version/",
    "/openapi",
    "/openapi/*",
    "/.well-known/openid-configuration",
    "/.well-known/openid-configuration/",
    "/openid/v1/jwks",
    "/openid/v1/jwks/",
];

fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|s| s.as_str().map_or_else(|| "?".to_owned(), str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn is_minting_rule(rule: &Value) -> bool {
    strings(rule, "apiGroups") == [""]
        && strings(rule, "resources") == ["serviceaccounts/token"]
        && strings(rule, "resourceNames") == [VIEWER]
        && strings(rule, "verbs") == ["create"]
}

fn is_baseline_rule(rule: &Value) -> bool {
    if !strings(rule, "resourceNames").is_empty() {
        return false;
    }
    let groups = strings(rule, "apiGroups");
    let resources = strings(rule, "resources");
    let verbs = strings(rule, "verbs");
    !groups.is_empty()
        && !resources.is_empty()
        && !verbs.is_empty()
        && groups.iter().all(|g| {
            resources.iter().all(|r| {
                verbs.iter().all(|v| {
                    BASELINE
                        .iter()
                        .any(|(bg, br, bv)| g == bg && r == br && bv.contains(&v.as_str()))
                })
            })
        })
}

fn describe(rule: &Value, urls: bool) -> String {
    if urls {
        format!(
            "{} {:?}",
            strings(rule, "verbs").join(","),
            strings(rule, "nonResourceURLs")
        )
    } else {
        let names = strings(rule, "resourceNames");
        format!(
            "{} {} (groups {:?}{})",
            strings(rule, "verbs").join(","),
            strings(rule, "resources").join(","),
            strings(rule, "apiGroups"),
            if names.is_empty() {
                String::new()
            } else {
                format!(", names {names:?}")
            }
        )
    }
}

/// The verdict on one namespace's rules review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NamespaceReview {
    /// The namespace reviewed.
    pub namespace: String,
    /// Whether the minting rule is present.
    pub can_mint: bool,
    /// Every rule beyond the allowlist, described.
    pub extra: Vec<String>,
    /// Whether the cluster said the review is incomplete.
    pub incomplete: bool,
}

/// Judges a `SelfSubjectRulesReview` result against the allowlist.
#[must_use]
pub fn judge(namespace: &str, review: &Value) -> NamespaceReview {
    let status = review.get("status").cloned().unwrap_or(Value::Null);
    let mut out = NamespaceReview {
        namespace: namespace.to_owned(),
        can_mint: false,
        extra: Vec::new(),
        incomplete: status
            .get("incomplete")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    };
    for rule in status
        .get("resourceRules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if is_minting_rule(rule) {
            out.can_mint = true;
        } else if !is_baseline_rule(rule) {
            out.extra.push(describe(rule, false));
        }
    }
    for rule in status
        .get("nonResourceRules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let verbs = strings(rule, "verbs");
        let urls = strings(rule, "nonResourceURLs");
        let ok = !verbs.is_empty()
            && verbs.iter().all(|v| v == "get")
            && urls.iter().all(|u| PUBLIC_URLS.contains(&u.as_str()));
        if !ok {
            out.extra.push(describe(rule, true));
        }
    }
    out
}

/// The verdict on a credential across the checked namespaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Review {
    /// The minter namespace.
    pub namespace: String,
    /// One entry per namespace checked, the minter namespace first.
    pub namespaces: Vec<NamespaceReview>,
}

impl Review {
    /// Why the credential is not an acceptable minter, if it is not.
    #[must_use]
    pub fn problem(&self) -> Option<String> {
        let mut problems = Vec::new();
        for n in &self.namespaces {
            if n.incomplete {
                problems.push(format!(
                    "the cluster's rules review for `{}` is incomplete",
                    n.namespace
                ));
            }
            for e in &n.extra {
                problems.push(format!("can {e} in `{}`", n.namespace));
            }
        }
        if !self.namespaces.first().is_some_and(|n| n.can_mint) {
            problems.push(format!(
                "cannot create `{VIEWER}` tokens in `{}`",
                self.namespace
            ));
        }
        if problems.is_empty() {
            None
        } else {
            Some(problems.join("; "))
        }
    }
}

/// An imported minter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Imported {
    /// The cluster name.
    pub cluster: String,
    /// The minter namespace.
    pub namespace: String,
    /// The API server.
    pub server: String,
    /// The root file.
    pub path: PathBuf,
    /// The review that admitted it.
    pub review: Review,
}

/// A minted view kubeconfig.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Minted {
    /// The cluster name.
    pub cluster: String,
    /// The namespace in the kubeconfig.
    pub namespace: String,
    /// The file written.
    pub path: PathBuf,
    /// The token's expiry as the API server reported it.
    pub expires: String,
}

/// The `k8s` service.
pub trait Kube: Send + Sync {
    /// Verifies and stores a minter kubeconfig as `cluster`'s root material.
    ///
    /// # Errors
    ///
    /// [`K8sError::Refused`] when the credential is not a narrow minter; nothing is stored then.
    fn import(
        &self,
        store: &Store,
        cause: &Cause,
        cluster: &Cluster,
        namespace: &str,
        kubeconfig: &[u8],
    ) -> Result<Imported, K8sError>;

    /// Re-runs the rules review against the stored minter.
    ///
    /// # Errors
    ///
    /// No minter stored, or the review could not run.
    fn check(&self, cluster: &Cluster) -> Result<Review, K8sError>;

    /// Mints a view token and writes a view-only kubeconfig to `out` (mode 0600).
    ///
    /// # Errors
    ///
    /// [`K8sError::Usage`] for a duration out of range; otherwise no minter or a cluster error.
    fn mint_view(
        &self,
        cluster: &Cluster,
        duration_secs: Option<u32>,
        out: &Path,
    ) -> Result<Minted, K8sError>;
}

impl Service for dyn Kube {
    const NAME: &'static str = "k8s";
}

/// Runs `kubectl` hermetically.
struct Kubectl<'a> {
    program: &'a str,
    root: &'a Path,
}

impl Kubectl<'_> {
    fn run(
        &self,
        kubeconfig: &Path,
        args: &[&str],
        stdin: Option<&[u8]>,
    ) -> Result<Value, K8sError> {
        let home = self.root.join("home");
        let cache = self.root.join("cache");
        create_private_dir(&home)?;
        create_private_dir(&cache)?;
        let mut cmd = Command::new(self.program);
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &home)
            .env("KUBERC", "off")
            .current_dir(self.root)
            .arg(format!("--kubeconfig={}", kubeconfig.display()))
            .arg(format!("--cache-dir={}", cache.display()))
            .args(args)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| failed(format!("cannot run `{}`: {e}", self.program)))?;
        if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
            pipe.write_all(input).map_err(failed)?;
        }
        let output = child.wait_with_output().map_err(failed)?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
            return Err(K8sError::Refused(format!(
                "kubectl {} failed: {}",
                args.first().copied().unwrap_or_default(),
                first.chars().take(300).collect::<String>()
            )));
        }
        serde_json::from_slice(&output.stdout)
            .map_err(|e| failed(format!("kubectl printed something that is not JSON: {e}")))
    }

    fn review(&self, kubeconfig: &Path, ns: &str) -> Result<NamespaceReview, K8sError> {
        let request = json!({
            "apiVersion": "authorization.k8s.io/v1",
            "kind": "SelfSubjectRulesReview",
            "spec": { "namespace": ns },
        });
        let body = serde_json::to_vec(&request).map_err(failed)?;
        let answer = self.run(
            kubeconfig,
            &["create", "--validate=false", "-f", "-", "-o", "json"],
            Some(&body),
        )?;
        Ok(judge(ns, &answer))
    }

    fn review_all(&self, kubeconfig: &Path, ns: &str) -> Result<Review, K8sError> {
        let mut namespaces = vec![self.review(kubeconfig, ns)?];
        for other in CHECKED_NAMESPACES {
            if other != ns {
                namespaces.push(self.review(kubeconfig, other)?);
            }
        }
        Ok(Review {
            namespace: ns.to_owned(),
            namespaces,
        })
    }
}

fn create_private_dir(dir: &Path) -> Result<(), K8sError> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| failed(format!("{}: {e}", dir.display())))
}

/// Writes `bytes` to a new 0600 file at `path`, replacing nothing.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), K8sError> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| failed(format!("{}: {e}", path.display())))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| failed(format!("{}: {e}", path.display())))
}

/// Removes a file when dropped.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn scratch(dir: &Path, stem: &str) -> Scratch {
    Scratch(dir.join(format!(".{stem}-{}-{}", std::process::id(), now_ms())))
}

/// A minter credential: cluster connection and token.
struct Minter {
    server: String,
    ca: Option<String>,
    tls_server_name: Option<String>,
    token: Token,
}

fn refuse(msg: impl Into<String>) -> K8sError {
    K8sError::Refused(msg.into())
}

fn named<'v>(config: &'v Value, list: &str, name: &str) -> Result<&'v Value, K8sError> {
    config
        .get(list)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|e| e.get("name").and_then(Value::as_str) == Some(name))
        .ok_or_else(|| refuse(format!("kubeconfig has no {list} entry `{name}`")))
}

impl Minter {
    /// Extracts the current context's credential from `kubectl config view --raw -o json` output,
    /// accepting only an https server and a static bearer token.
    fn from_view(config: &Value) -> Result<Self, K8sError> {
        let current = config
            .get("current-context")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| refuse("kubeconfig has no current context"))?;
        let context = named(config, "contexts", current)?
            .get("context")
            .cloned()
            .unwrap_or(Value::Null);
        let cluster_name = context.get("cluster").and_then(Value::as_str).unwrap_or("");
        let user_name = context.get("user").and_then(Value::as_str).unwrap_or("");
        let cluster = named(config, "clusters", cluster_name)?
            .get("cluster")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let user = named(config, "users", user_name)?
            .get("user")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        for key in user.keys() {
            if key != "token" {
                return Err(refuse(format!(
                    "the minter must authenticate with a static token only; found `{key}`"
                )));
            }
        }
        let token = user
            .get("token")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| refuse("the minter user has no token"))?;
        for (key, value) in &cluster {
            match key.as_str() {
                "server" | "certificate-authority-data" | "tls-server-name" | "extensions" => {}
                "insecure-skip-tls-verify" if value == &Value::Bool(false) => {}
                "insecure-skip-tls-verify" => {
                    return Err(refuse("the minter cluster must verify TLS"));
                }
                "certificate-authority" => {
                    return Err(refuse(
                        "use `certificate-authority-data` instead of a CA file path",
                    ));
                }
                other => {
                    return Err(refuse(format!(
                        "unsupported cluster setting `{other}` in the minter kubeconfig"
                    )));
                }
            }
        }
        let server = cluster
            .get("server")
            .and_then(Value::as_str)
            .filter(|s| s.starts_with("https://"))
            .ok_or_else(|| refuse("the minter cluster needs an https:// server"))?;
        let text = |k: &str| cluster.get(k).and_then(Value::as_str).map(str::to_owned);
        Ok(Self {
            server: server.to_owned(),
            ca: text("certificate-authority-data"),
            tls_server_name: text("tls-server-name"),
            token: Token(token.to_owned()),
        })
    }

    /// A kubeconfig for `token` against this minter's cluster.
    fn kubeconfig(&self, cluster: &str, user: &str, ns: &str, token: &Token) -> Value {
        let mut c = serde_json::Map::new();
        c.insert("server".to_owned(), Value::String(self.server.clone()));
        if let Some(ca) = &self.ca {
            c.insert(
                "certificate-authority-data".to_owned(),
                Value::String(ca.clone()),
            );
        }
        if let Some(name) = &self.tls_server_name {
            c.insert("tls-server-name".to_owned(), Value::String(name.clone()));
        }
        json!({
            "apiVersion": "v1",
            "kind": "Config",
            "clusters": [{ "name": cluster, "cluster": c }],
            "users": [{ "name": user, "user": { "token": token.expose() } }],
            "contexts": [{
                "name": cluster,
                "context": { "cluster": cluster, "user": user, "namespace": ns },
            }],
            "current-context": cluster,
        })
    }

    /// Reads a stored root file (written by [`Minter::kubeconfig`]).
    fn load(path: &Path) -> Result<(Self, String), K8sError> {
        let text = std::fs::read(path).map_err(|e| failed(format!("{}: {e}", path.display())))?;
        let config: Value = serde_json::from_slice(&text).map_err(failed)?;
        let ns = config
            .pointer("/contexts/0/context/namespace")
            .and_then(Value::as_str)
            .ok_or_else(|| failed(format!("{}: no namespace", path.display())))?
            .to_owned();
        Ok((Self::from_view(&config)?, ns))
    }
}

/// The first-party provider over `kubectl`.
pub struct KubectlProvider {
    program: String,
    root: PathBuf,
    max_duration_secs: u32,
}

impl KubectlProvider {
    /// A provider running `program`, keeping root files and its cache under `root`, minting
    /// tokens of at most `max_duration_secs` (capped at [`MAX_DURATION_SECS`]).
    #[must_use]
    pub fn new(program: String, root: PathBuf, max_duration_secs: u32) -> Self {
        Self {
            program,
            root,
            max_duration_secs: max_duration_secs.min(MAX_DURATION_SECS),
        }
    }

    fn kubectl(&self) -> Kubectl<'_> {
        Kubectl {
            program: &self.program,
            root: &self.root,
        }
    }

    /// The root file of `cluster`.
    #[must_use]
    pub fn root_file(&self, cluster: &Cluster) -> PathBuf {
        self.root.join(format!("{}.json", cluster.as_str()))
    }

    fn stored(&self, cluster: &Cluster) -> Result<(Minter, String, PathBuf), K8sError> {
        let path = self.root_file(cluster);
        if !path.exists() {
            return Err(failed(format!(
                "no minter stored for `{}`; run `cy k8s manifest` and `cy k8s import {}`",
                cluster.as_str(),
                cluster.as_str()
            )));
        }
        let (minter, ns) = Minter::load(&path)?;
        Ok((minter, ns, path))
    }
}

fn record(store: &Store, cause: &Cause, imported: &Imported) -> cylinder_core::Result<()> {
    store.write(|tx| {
        tx.conn().execute_batch(TABLE)?;
        tx.conn().execute(
            "INSERT OR REPLACE INTO k8s_minter (cluster, namespace, server, imported_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                imported.cluster,
                imported.namespace,
                imported.server,
                now_ms()
            ],
        )?;
        tx.audit(
            cause,
            "k8s.minter.import",
            &imported.cluster,
            &json!({ "namespace": imported.namespace, "server": imported.server }),
        )
    })
}

impl Kube for KubectlProvider {
    fn import(
        &self,
        store: &Store,
        cause: &Cause,
        cluster: &Cluster,
        ns: &str,
        kubeconfig: &[u8],
    ) -> Result<Imported, K8sError> {
        let ns = namespace(ns)?;
        create_private_dir(&self.root)?;
        let kubectl = self.kubectl();
        let input = scratch(&self.root, "import");
        write_private(&input.0, kubeconfig)?;
        let view = kubectl.run(&input.0, &["config", "view", "--raw", "-o", "json"], None)?;
        drop(input);
        let minter = Minter::from_view(&view)?;
        let normalized = minter.kubeconfig("cylinder", MINTER, ns, &minter.token);
        let staged = scratch(&self.root, "staged");
        write_private(
            &staged.0,
            &serde_json::to_vec_pretty(&normalized).map_err(failed)?,
        )?;
        let review = kubectl.review_all(&staged.0, ns)?;
        if let Some(problem) = review.problem() {
            return Err(refuse(format!(
                "refusing `{}`: not a narrow minter: {problem}",
                cluster.as_str()
            )));
        }
        let path = self.root_file(cluster);
        let previous = self.root.join(format!(".{}.previous", cluster.as_str()));
        let had_previous = path.exists();
        if had_previous {
            std::fs::rename(&path, &previous).map_err(failed)?;
        }
        std::fs::rename(&staged.0, &path).map_err(failed)?;
        let imported = Imported {
            cluster: cluster.as_str().to_owned(),
            namespace: ns.to_owned(),
            server: minter.server.clone(),
            path: path.clone(),
            review,
        };
        if let Err(e) = record(store, cause, &imported) {
            let _ = std::fs::remove_file(&path);
            if had_previous {
                let _ = std::fs::rename(&previous, &path);
            }
            return Err(failed(e));
        }
        let _ = std::fs::remove_file(&previous);
        Ok(imported)
    }

    fn check(&self, cluster: &Cluster) -> Result<Review, K8sError> {
        let (_, ns, path) = self.stored(cluster)?;
        self.kubectl().review_all(&path, &ns)
    }

    fn mint_view(
        &self,
        cluster: &Cluster,
        duration_secs: Option<u32>,
        out: &Path,
    ) -> Result<Minted, K8sError> {
        let duration = duration_secs.unwrap_or(self.max_duration_secs);
        if duration > self.max_duration_secs || duration < MIN_DURATION_SECS {
            return Err(K8sError::Usage(format!(
                "duration must be {MIN_DURATION_SECS} to {} seconds",
                self.max_duration_secs
            )));
        }
        let (minter, ns, path) = self.stored(cluster)?;
        let answer = self.kubectl().run(
            &path,
            &[
                &format!("--namespace={ns}"),
                "create",
                "token",
                VIEWER,
                &format!("--duration={duration}s"),
                "-o",
                "json",
            ],
            None,
        )?;
        let token = Token(
            answer
                .pointer("/status/token")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
                .ok_or_else(|| failed("the cluster returned no token"))?
                .to_owned(),
        );
        let expires = answer
            .pointer("/status/expirationTimestamp")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let config = minter.kubeconfig(cluster.as_str(), VIEWER, &ns, &token);
        let dir = match out.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let tmp = scratch(&dir, "cy-kubeconfig");
        write_private(&tmp.0, &serde_json::to_vec_pretty(&config).map_err(failed)?)?;
        std::fs::rename(&tmp.0, out).map_err(|e| failed(format!("{}: {e}", out.display())))?;
        Ok(Minted {
            cluster: cluster.as_str().to_owned(),
            namespace: ns,
            path: out.to_path_buf(),
            expires,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(groups: &[&str], resources: &[&str], names: &[&str], verbs: &[&str]) -> Value {
        json!({ "apiGroups": groups, "resources": resources, "resourceNames": names, "verbs": verbs })
    }

    fn review(resource: &[Value], urls: &[Value], incomplete: bool) -> Value {
        json!({ "status": { "incomplete": incomplete, "resourceRules": resource, "nonResourceRules": urls } })
    }

    fn baseline() -> Vec<Value> {
        vec![
            rule(
                &["authentication.k8s.io"],
                &["selfsubjectreviews"],
                &[],
                &["create"],
            ),
            rule(
                &["authorization.k8s.io"],
                &["selfsubjectaccessreviews", "selfsubjectrulesreviews"],
                &[],
                &["create"],
            ),
            rule(
                &["certificates.k8s.io"],
                &["clustertrustbundles"],
                &[],
                &["get", "list", "watch"],
            ),
        ]
    }

    fn discovery() -> Vec<Value> {
        vec![
            json!({ "verbs": ["get"], "nonResourceURLs": ["/api", "/api/*", "/healthz", "/version"] }),
        ]
    }

    fn minting() -> Value {
        rule(&[""], &["serviceaccounts/token"], &[VIEWER], &["create"])
    }

    #[test]
    fn minter_review_passes() {
        let mut rules = baseline();
        rules.push(minting());
        let r = judge("cylinder", &review(&rules, &discovery(), false));
        assert!(r.can_mint);
        assert!(r.extra.is_empty(), "{:?}", r.extra);
    }

    #[test]
    fn broad_rules_are_extra() {
        for extra in [
            rule(&["*"], &["*"], &[], &["*"]),
            rule(
                &[""],
                &["serviceaccounts/token"],
                &[VIEWER, "other"],
                &["create"],
            ),
            rule(&[""], &["serviceaccounts/token"], &[], &["create"]),
            rule(
                &[""],
                &["serviceaccounts/token"],
                &[VIEWER],
                &["create", "get"],
            ),
            rule(&[""], &["secrets"], &[], &["get"]),
            rule(
                &["authorization.k8s.io"],
                &["selfsubjectrulesreviews"],
                &[],
                &["delete"],
            ),
        ] {
            let mut rules = baseline();
            rules.push(minting());
            rules.push(extra.clone());
            let r = judge("cylinder", &review(&rules, &discovery(), false));
            assert_eq!(r.extra.len(), 1, "{extra}");
        }
        let urls = vec![json!({ "verbs": ["*"], "nonResourceURLs": ["*"] })];
        let r = judge("cylinder", &review(&baseline(), &urls, false));
        assert_eq!(r.extra.len(), 1);
        let urls = vec![json!({ "verbs": ["get"], "nonResourceURLs": ["/metrics"] })];
        assert_eq!(
            judge("x", &review(&baseline(), &urls, false)).extra.len(),
            1
        );
    }

    #[test]
    fn incomplete_and_missing_mint_are_problems() {
        let r = Review {
            namespace: "cylinder".into(),
            namespaces: vec![judge("cylinder", &review(&baseline(), &discovery(), true))],
        };
        let problem = r.problem().unwrap();
        assert!(problem.contains("incomplete"), "{problem}");
        assert!(problem.contains("cannot create"), "{problem}");
        assert!(judge("x", &json!({})).incomplete);
    }

    #[test]
    fn manifest_has_one_narrow_minter_rule() {
        let m = manifest("ops").unwrap();
        let role = m.split("---").find(|d| d.contains("kind: Role\n")).unwrap();
        assert!(role.contains("namespace: ops"));
        assert_eq!(role.matches("- apiGroups").count(), 1);
        assert!(role.contains("resources: [\"serviceaccounts/token\"]"));
        assert!(role.contains("resourceNames: [\"agent-viewer\"]"));
        assert!(role.contains("verbs: [\"create\"]"));
        assert!(manifest("../x").is_err());
    }

    #[test]
    fn credential_shape() {
        let config = |user: Value, cluster: Value| {
            json!({
                "current-context": "c",
                "contexts": [{ "name": "c", "context": { "cluster": "k", "user": "u" } }],
                "clusters": [{ "name": "k", "cluster": cluster }],
                "users": [{ "name": "u", "user": user }],
            })
        };
        let https = json!({ "server": "https://k:6443", "certificate-authority-data": "Q0E=" });
        assert!(Minter::from_view(&config(json!({ "token": "t" }), https.clone())).is_ok());
        for user in [
            json!({ "token": "t", "client-certificate-data": "x" }),
            json!({ "exec": { "command": "op" } }),
            json!({ "auth-provider": {} }),
            json!({ "username": "a", "password": "b" }),
            json!({ "tokenFile": "/t" }),
            json!({}),
        ] {
            assert!(
                Minter::from_view(&config(user.clone(), https.clone())).is_err(),
                "{user}"
            );
        }
        for cluster in [
            json!({ "server": "http://k:8080" }),
            json!({ "server": "https://k", "insecure-skip-tls-verify": true }),
            json!({ "server": "https://k", "certificate-authority": "/ca" }),
            json!({ "server": "https://k", "proxy-url": "http://p" }),
        ] {
            assert!(
                Minter::from_view(&config(json!({ "token": "t" }), cluster.clone())).is_err(),
                "{cluster}"
            );
        }
    }
}
