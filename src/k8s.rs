//! The `k8s` provider: view-only cluster access minted from a credential that can do nothing else.
//!
//! - The owner applies [`manifest`] once with their own admin access: `agent-viewer` (bound to
//!   the built-in `view` cluster role) and `cylinder-minter`, whose role allows only `create` on
//!   `serviceaccounts/token` for `agent-viewer`.
//! - [`Kube::import`] takes the minter's kubeconfig, keeps only a static-token credential, asks
//!   the cluster's own authorizer (`SelfSubjectRulesReview`) what it may do and stores it as root
//!   material only when that is nothing beyond minting (K-6). Cluster-admin is never stored.
//! - [`Kube::mint_view`] mints a short `agent-viewer` token and writes a view-only kubeconfig.
//! - Named roles (k8s-roles): the owner declares [`Role`]s in the plugin config; the manifest adds
//!   an `agent-<role>` service account and a namespaced `Role` per declaration, the minter may
//!   then also mint those accounts' tokens, and every import, check and [`Kube::mint_role`] asks
//!   the cluster's rules review with a freshly minted role token whether it can do more than
//!   declared. A role kubeconfig is written only when it cannot.
//!
//! Every `kubectl` call is hermetic: explicit kubeconfig, private cache and home, `kuberc` off and
//! an environment cleared except `PATH`, so the owner's `~/.kube/config` is never read.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use cylinder_core::store::now_ms;
use cylinder_core::{Cause, Service, Store};
use rusqlite::params;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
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

    /// The capability of a named role, `k8s:<cluster>#<role>`.
    #[must_use]
    pub fn role_capability(&self, role: &str) -> String {
        format!("k8s:{}#{role}", self.0)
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

/// The role name of view kubeconfigs (`k8s:<cluster>#view`, minted for [`VIEWER`]).
pub const VIEW: &str = "view";
/// Names a declared role may not take.
pub const RESERVED_ROLES: [&str; 3] = [VIEW, "viewer", "cluster-admin"];
/// The longest role name (its service account `agent-<role>` must be a DNS label).
pub const MAX_ROLE_NAME: usize = 57;
/// Resources no role may name, in any API group.
pub const FORBIDDEN_RESOURCES: [&str; 6] = [
    "secrets",
    "serviceaccounts/token",
    "roles",
    "rolebindings",
    "clusterroles",
    "clusterrolebindings",
];
/// Verbs no role may use.
pub const FORBIDDEN_VERBS: [&str; 3] = ["escalate", "bind", "impersonate"];

/// One rule of a named role, as in a Kubernetes `Role`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoleRule {
    /// API groups (`""` is the core group).
    pub api_groups: Vec<String>,
    /// Resources, optionally with a subresource (`pods/log`).
    pub resources: Vec<String>,
    /// Verbs.
    pub verbs: Vec<String>,
    /// Resource names the rule is limited to; empty means every name.
    #[serde(default)]
    pub resource_names: Vec<String>,
}

/// A named role the owner declares under `[plugins.k8s.config.roles.<name>]`: explicit rules in
/// one namespace, minted as the service account `agent-<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Role {
    /// The namespace the role's rules apply in.
    pub namespace: String,
    /// The rules.
    pub rules: Vec<RoleRule>,
}

/// The service account a role's tokens are minted for.
#[must_use]
pub fn role_account(role: &str) -> String {
    format!("agent-{role}")
}

fn chars_ok(s: &str, extra: &[u8]) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || extra.contains(&b))
}

/// Checks a role declaration: a DNS-label name of at most 57 characters that is not reserved, a
/// DNS-label namespace other than `kube-system`, and explicit rules that name no Secrets, token
/// requests or RBAC objects, use no escalating verb and no `*`.
///
/// # Errors
///
/// What is wrong, naming the role.
pub fn check_role(name: &str, role: &Role) -> Result<(), String> {
    let shown = |s: &str| s.chars().take(80).collect::<String>();
    let bad = |why: String| Err(format!("k8s role `{}`: {why}", shown(name)));
    if !dns_label(name) || name.len() > MAX_ROLE_NAME {
        return bad(format!(
            "the name must be 1 to {MAX_ROLE_NAME} of [a-z0-9-], not starting or ending with `-`"
        ));
    }
    if RESERVED_ROLES.contains(&name) {
        return bad("the name is reserved".to_owned());
    }
    if !dns_label(&role.namespace) || role.namespace == "kube-system" {
        return bad(format!(
            "namespace `{}` must be a DNS label other than `kube-system`",
            shown(&role.namespace)
        ));
    }
    if role.rules.is_empty() {
        return bad("it has no rules".to_owned());
    }
    for (i, rule) in role.rules.iter().enumerate() {
        let at = |why: &str| bad(format!("rule {}: {why}", i + 1));
        if rule.api_groups.is_empty() || rule.resources.is_empty() || rule.verbs.is_empty() {
            return at("api_groups, resources and verbs must each list something");
        }
        if !rule.api_groups.iter().all(|g| chars_ok(g, b".-")) {
            return at("API groups must be [a-z0-9.-] (\"\" is the core group); no `*`");
        }
        for r in &rule.resources {
            let (base, sub) = r
                .split_once('/')
                .map_or((r.as_str(), None), |(b, s)| (b, Some(s)));
            let shaped = !base.is_empty()
                && chars_ok(base, b".-")
                && sub.is_none_or(|s| !s.is_empty() && chars_ok(s, b".-"));
            if !shaped {
                return at("resources must be [a-z0-9.-] with an optional `/subresource`; no `*`");
            }
            if FORBIDDEN_RESOURCES.contains(&r.as_str()) || base == "secrets" {
                return at(&format!("`{r}` is never allowed in a role"));
            }
        }
        for v in &rule.verbs {
            if v.is_empty() || !v.bytes().all(|b| b.is_ascii_lowercase()) {
                return at("verbs must be [a-z]+; no `*`");
            }
            if FORBIDDEN_VERBS.contains(&v.as_str()) {
                return at(&format!("the verb `{v}` is never allowed in a role"));
            }
        }
        if !rule
            .resource_names
            .iter()
            .all(|n| !n.is_empty() && chars_ok(n, b".-"))
        {
            return at("resource names must be [a-z0-9.-]");
        }
    }
    Ok(())
}

/// Refuses a role whose namespace is the minter namespace `ns`: pods it starts there could run as
/// the minter.
fn apart_from_minter(name: &str, role: &Role, ns: &str) -> Result<(), K8sError> {
    if role.namespace == ns {
        Err(K8sError::Usage(format!(
            "k8s role `{name}` uses the minter namespace `{ns}`; give it its own namespace"
        )))
    } else {
        Ok(())
    }
}

fn yaml_list(items: &[String]) -> String {
    let quoted: Vec<String> = items.iter().map(|i| format!("\"{i}\"")).collect();
    format!("[{}]", quoted.join(", "))
}

/// The RBAC objects for the declared `roles`, to append to the minter manifest for namespace
/// `ns`. Every string was validated by [`check_role`], so nothing needs escaping.
fn role_manifest(ns: &str, roles: &BTreeMap<String, Role>) -> String {
    let mut out = String::new();
    for (name, role) in roles {
        let account = role_account(name);
        let rns = &role.namespace;
        let _ = write!(
            out,
            "---
# Role `{name}`: `k8s:<cluster>#{name}`, minted as `{account}`.
apiVersion: v1
kind: ServiceAccount
metadata:
  name: {account}
  namespace: {ns}
---
apiVersion: rbac.authorization.k8s.io/v1
kind: Role
metadata:
  name: cylinder-{name}
  namespace: {rns}
rules:
"
        );
        for rule in &role.rules {
            let _ = writeln!(out, "  - apiGroups: {}", yaml_list(&rule.api_groups));
            let _ = writeln!(out, "    resources: {}", yaml_list(&rule.resources));
            if !rule.resource_names.is_empty() {
                let _ = writeln!(
                    out,
                    "    resourceNames: {}",
                    yaml_list(&rule.resource_names)
                );
            }
            let _ = writeln!(out, "    verbs: {}", yaml_list(&rule.verbs));
        }
        let _ = write!(
            out,
            "---
apiVersion: rbac.authorization.k8s.io/v1
kind: RoleBinding
metadata:
  name: cylinder-{name}
  namespace: {rns}
roleRef:
  apiGroup: rbac.authorization.k8s.io
  kind: Role
  name: cylinder-{name}
subjects:
  - kind: ServiceAccount
    name: {account}
    namespace: {ns}
"
        );
    }
    out
}

/// The RBAC objects the owner applies once, with one service account, `Role` and `RoleBinding`
/// per declared role. Contains no credential.
///
/// # Errors
///
/// [`K8sError::Usage`] for an invalid namespace or a role in the minter namespace.
pub fn manifest(ns: &str, roles: &BTreeMap<String, Role>) -> Result<String, K8sError> {
    let ns = namespace(ns)?;
    for (name, role) in roles {
        apart_from_minter(name, role, ns)?;
    }
    let mut accounts = vec![VIEWER.to_owned()];
    accounts.extend(roles.keys().map(|r| role_account(r)));
    let names = yaml_list(&accounts);
    let mut text = format!(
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
    resourceNames: {names}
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
    );
    text.push_str(&role_manifest(ns, roles));
    Ok(text)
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

/// The service accounts a token-minting rule allows, when it is one and every name is in
/// `accounts`.
fn minting_names(rule: &Value, accounts: &[String]) -> Option<Vec<String>> {
    let names = strings(rule, "resourceNames");
    (strings(rule, "apiGroups") == [""]
        && strings(rule, "resources") == ["serviceaccounts/token"]
        && strings(rule, "verbs") == ["create"]
        && !names.is_empty()
        && names.iter().all(|n| accounts.contains(n)))
    .then_some(names)
}

/// Whether every (group, resource, verb) of a reviewed rule is covered by one declared rule
/// whose resource names, if it has any, include every name the reviewed rule is limited to.
fn covered(reviewed: &Value, role: &Role) -> bool {
    let groups = strings(reviewed, "apiGroups");
    let resources = strings(reviewed, "resources");
    let verbs = strings(reviewed, "verbs");
    let names = strings(reviewed, "resourceNames");
    !groups.is_empty()
        && !resources.is_empty()
        && !verbs.is_empty()
        && groups.iter().all(|g| {
            resources.iter().all(|r| {
                verbs.iter().all(|v| {
                    role.rules.iter().any(|d| {
                        d.api_groups.contains(g)
                            && d.resources.contains(r)
                            && d.verbs.contains(v)
                            && (d.resource_names.is_empty()
                                || (!names.is_empty()
                                    && names.iter().all(|n| d.resource_names.contains(n))))
                    })
                })
            })
        })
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
    /// Whether the minting rule is present (for `agent-viewer`).
    pub can_mint: bool,
    /// The service accounts this credential may mint tokens for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mintable: Vec<String>,
    /// Every rule beyond the allowlist, described.
    pub extra: Vec<String>,
    /// Whether the cluster said the review is incomplete.
    pub incomplete: bool,
}

/// Judges a `SelfSubjectRulesReview` result against the minter allowlist with no named roles.
#[must_use]
pub fn judge(namespace: &str, review: &Value) -> NamespaceReview {
    judge_with(namespace, review, &[VIEWER.to_owned()])
}

/// Judges a minter's `SelfSubjectRulesReview` result: besides the baseline it may only create
/// tokens for `accounts` (`agent-viewer` and the declared roles' accounts).
#[must_use]
pub fn judge_with(namespace: &str, review: &Value, accounts: &[String]) -> NamespaceReview {
    let mut mintable = BTreeSet::new();
    let mut out = judge_rules(namespace, review, |rule| {
        minting_names(rule, accounts).is_some_and(|names| {
            mintable.extend(names);
            true
        })
    });
    out.mintable = mintable.into_iter().collect();
    out.can_mint = out.mintable.iter().any(|n| n == VIEWER);
    out
}

/// Judges a role token's `SelfSubjectRulesReview` result: besides the baseline it may only do
/// what `role` declares, and only in the role's namespace.
#[must_use]
pub fn judge_role(namespace: &str, review: &Value, role: &Role) -> NamespaceReview {
    judge_rules(namespace, review, |rule| {
        namespace == role.namespace && covered(rule, role)
    })
}

/// Judges a review: resource rules pass when baseline or `allowed`; non-resource rules only for
/// `get` on the public discovery and health URLs.
fn judge_rules(
    namespace: &str,
    review: &Value,
    mut allowed: impl FnMut(&Value) -> bool,
) -> NamespaceReview {
    let status = review.get("status").cloned().unwrap_or(Value::Null);
    let mut out = NamespaceReview {
        namespace: namespace.to_owned(),
        can_mint: false,
        mintable: Vec::new(),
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
        if !is_baseline_rule(rule) && !allowed(rule) {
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
    /// One entry per declared role.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<RoleReview>,
}

fn namespace_problems(prefix: &str, namespaces: &[NamespaceReview], out: &mut Vec<String>) {
    for n in namespaces {
        if n.incomplete {
            out.push(format!(
                "{prefix}the cluster's rules review for `{}` is incomplete",
                n.namespace
            ));
        }
        for e in &n.extra {
            out.push(format!("{prefix}can {e} in `{}`", n.namespace));
        }
    }
}

impl Review {
    /// Why the credential is not an acceptable minter, if it is not: the minter itself, or a
    /// role it can mint that is broader than declared.
    #[must_use]
    pub fn problem(&self) -> Option<String> {
        let mut problems = Vec::new();
        namespace_problems("", &self.namespaces, &mut problems);
        if !self.namespaces.first().is_some_and(|n| n.can_mint) {
            problems.push(format!(
                "cannot create `{VIEWER}` tokens in `{}`",
                self.namespace
            ));
        }
        for r in &self.roles {
            namespace_problems(
                &format!("role `{}`: ", r.role),
                &r.namespaces,
                &mut problems,
            );
        }
        if problems.is_empty() {
            None
        } else {
            Some(problems.join("; "))
        }
    }
}

/// The verdict on one declared role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoleReview {
    /// The role.
    pub role: String,
    /// The role's namespace.
    pub namespace: String,
    /// `verified`, `broader-than-declared` or `not-set-up` (the minter cannot mint it).
    pub status: String,
    /// One entry per namespace checked, the role namespace first; empty when not set up.
    pub namespaces: Vec<NamespaceReview>,
}

impl RoleReview {
    fn new(role: &str, spec: &Role, namespaces: Vec<NamespaceReview>, set_up: bool) -> Self {
        let narrow = namespaces
            .iter()
            .all(|n| !n.incomplete && n.extra.is_empty());
        Self {
            role: role.to_owned(),
            namespace: spec.namespace.clone(),
            status: match (set_up, narrow) {
                (false, _) => "not-set-up",
                (true, true) => "verified",
                (true, false) => "broader-than-declared",
            }
            .to_owned(),
            namespaces,
        }
    }

    /// Why the role is broader than declared, if it is.
    #[must_use]
    pub fn problem(&self) -> Option<String> {
        let mut problems = Vec::new();
        namespace_problems("", &self.namespaces, &mut problems);
        (!problems.is_empty()).then(|| problems.join("; "))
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
    /// The role: `view` or a declared role.
    pub role: String,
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

    /// The lifetime in seconds of a token asked for with `duration_secs`, or without one.
    ///
    /// # Errors
    ///
    /// [`K8sError::Usage`] for a duration out of range.
    fn duration(&self, duration_secs: Option<u32>) -> Result<u32, K8sError>;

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

    /// The declared named roles.
    fn roles(&self) -> BTreeMap<String, Role> {
        BTreeMap::new()
    }

    /// Mints a token for a declared role and writes its kubeconfig to `out` (mode 0600) only
    /// when the cluster's rules review shows the token can do no more than declared.
    ///
    /// # Errors
    ///
    /// [`K8sError::Usage`] for an undeclared role or a duration out of range;
    /// [`K8sError::Refused`] when the token is broader than declared; otherwise no minter or a
    /// cluster error.
    fn mint_role(
        &self,
        cluster: &Cluster,
        role: &str,
        duration_secs: Option<u32>,
        out: &Path,
    ) -> Result<Minted, K8sError> {
        let _ = (cluster, duration_secs, out);
        Err(K8sError::Usage(format!(
            "no k8s role `{role}`: this k8s provider has no named roles"
        )))
    }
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
            // Under `cy-priv` the fixed PATH, never the caller's.
            .env("PATH", crate::privileged::child_path().unwrap_or_default())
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

    fn rules_review(&self, kubeconfig: &Path, ns: &str) -> Result<Value, K8sError> {
        let request = json!({
            "apiVersion": "authorization.k8s.io/v1",
            "kind": "SelfSubjectRulesReview",
            "spec": { "namespace": ns },
        });
        let body = serde_json::to_vec(&request).map_err(failed)?;
        self.run(
            kubeconfig,
            &["create", "--validate=false", "-f", "-", "-o", "json"],
            Some(&body),
        )
    }

    /// Reviews a minter that may mint tokens for `accounts`.
    fn review_all(
        &self,
        kubeconfig: &Path,
        ns: &str,
        accounts: &[String],
    ) -> Result<Review, K8sError> {
        let mut namespaces = Vec::new();
        for other in checked(&[ns]) {
            let answer = self.rules_review(kubeconfig, &other)?;
            namespaces.push(judge_with(&other, &answer, accounts));
        }
        Ok(Review {
            namespace: ns.to_owned(),
            namespaces,
            roles: Vec::new(),
        })
    }

    /// Reviews a role token: the role namespace, the minter namespace `ns` and the other checked
    /// namespaces.
    fn review_role(
        &self,
        kubeconfig: &Path,
        ns: &str,
        role: &Role,
    ) -> Result<Vec<NamespaceReview>, K8sError> {
        let mut namespaces = Vec::new();
        for other in checked(&[&role.namespace, ns]) {
            let answer = self.rules_review(kubeconfig, &other)?;
            namespaces.push(judge_role(&other, &answer, role));
        }
        Ok(namespaces)
    }

    /// Mints a token for `account` with the minter at `minter` (namespace `ns`).
    fn create_token(
        &self,
        minter: &Path,
        ns: &str,
        account: &str,
        secs: u32,
    ) -> Result<(Token, String), K8sError> {
        let answer = self.run(
            minter,
            &[
                &format!("--namespace={ns}"),
                "create",
                "token",
                account,
                &format!("--duration={secs}s"),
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
        Ok((token, expires))
    }
}

/// `first` followed by [`CHECKED_NAMESPACES`], without repeats.
fn checked(first: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for ns in first.iter().copied().chain(CHECKED_NAMESPACES) {
        if !out.iter().any(|o| o == ns) {
            out.push(ns.to_owned());
        }
    }
    out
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
    roles: BTreeMap<String, Role>,
}

impl KubectlProvider {
    /// A provider running `program`, keeping root files and its cache under `root`, minting
    /// tokens of at most `max_duration_secs` (capped at [`MAX_DURATION_SECS`]) for `agent-viewer`
    /// and the declared `roles` (already checked with [`check_role`]).
    #[must_use]
    pub fn new(
        program: String,
        root: PathBuf,
        max_duration_secs: u32,
        roles: BTreeMap<String, Role>,
    ) -> Self {
        Self {
            program,
            root,
            max_duration_secs: max_duration_secs.min(MAX_DURATION_SECS),
            roles,
        }
    }

    fn kubectl(&self) -> Kubectl<'_> {
        Kubectl {
            program: &self.program,
            root: &self.root,
        }
    }

    /// `agent-viewer` and every declared role's service account.
    fn accounts(&self) -> Vec<String> {
        std::iter::once(VIEWER.to_owned())
            .chain(self.roles.keys().map(|r| role_account(r)))
            .collect()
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

    /// Reviews every declared role the minter (at `path`, namespace `ns`, review `minter`) can
    /// mint, each with a fresh shortest-lived token that never leaves a scratch file.
    fn review_roles(
        &self,
        path: &Path,
        minter: &Minter,
        ns: &str,
        review: &Review,
    ) -> Result<Vec<RoleReview>, K8sError> {
        let kubectl = self.kubectl();
        let mintable = review
            .namespaces
            .first()
            .map(|n| n.mintable.clone())
            .unwrap_or_default();
        let mut out = Vec::new();
        for (name, role) in &self.roles {
            let account = role_account(name);
            if !mintable.contains(&account) {
                out.push(RoleReview::new(name, role, Vec::new(), false));
                continue;
            }
            let (token, _) = kubectl.create_token(path, ns, &account, MIN_DURATION_SECS)?;
            let config = minter.kubeconfig("cylinder", &account, &role.namespace, &token);
            let staged = scratch(&self.root, "role");
            write_private(
                &staged.0,
                &serde_json::to_vec_pretty(&config).map_err(failed)?,
            )?;
            let namespaces = kubectl.review_role(&staged.0, ns, role)?;
            out.push(RoleReview::new(name, role, namespaces, true));
        }
        Ok(out)
    }

    /// Writes `config` to a 0600 scratch file next to `out`, lets `verify` look at it, and moves
    /// it to `out` only when `verify` passes.
    fn write_kubeconfig(
        out: &Path,
        config: &Value,
        verify: impl FnOnce(&Path) -> Result<(), K8sError>,
    ) -> Result<(), K8sError> {
        let dir = match out.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let tmp = scratch(&dir, "cy-kubeconfig");
        write_private(&tmp.0, &serde_json::to_vec_pretty(config).map_err(failed)?)?;
        verify(&tmp.0)?;
        std::fs::rename(&tmp.0, out).map_err(|e| failed(format!("{}: {e}", out.display())))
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
        for (name, role) in &self.roles {
            apart_from_minter(name, role, ns)?;
        }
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
        let mut review = kubectl.review_all(&staged.0, ns, &self.accounts())?;
        // A broad minter is refused before it mints anything; then every role it can mint.
        if review.problem().is_none() {
            review.roles = self.review_roles(&staged.0, &minter, ns, &review)?;
        }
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
        let (minter, ns, path) = self.stored(cluster)?;
        for (name, role) in &self.roles {
            apart_from_minter(name, role, &ns)?;
        }
        let mut review = self.kubectl().review_all(&path, &ns, &self.accounts())?;
        review.roles = self.review_roles(&path, &minter, &ns, &review)?;
        Ok(review)
    }

    fn duration(&self, duration_secs: Option<u32>) -> Result<u32, K8sError> {
        let duration = duration_secs.unwrap_or(self.max_duration_secs);
        if duration > self.max_duration_secs || duration < MIN_DURATION_SECS {
            return Err(K8sError::Usage(format!(
                "duration must be {MIN_DURATION_SECS} to {} seconds",
                self.max_duration_secs
            )));
        }
        Ok(duration)
    }

    fn mint_view(
        &self,
        cluster: &Cluster,
        duration_secs: Option<u32>,
        out: &Path,
    ) -> Result<Minted, K8sError> {
        let duration = self.duration(duration_secs)?;
        let (minter, ns, path) = self.stored(cluster)?;
        let (token, expires) = self.kubectl().create_token(&path, &ns, VIEWER, duration)?;
        let config = minter.kubeconfig(cluster.as_str(), VIEWER, &ns, &token);
        Self::write_kubeconfig(out, &config, |_| Ok(()))?;
        Ok(Minted {
            cluster: cluster.as_str().to_owned(),
            role: VIEW.to_owned(),
            namespace: ns,
            path: out.to_path_buf(),
            expires,
        })
    }

    fn roles(&self) -> BTreeMap<String, Role> {
        self.roles.clone()
    }

    fn mint_role(
        &self,
        cluster: &Cluster,
        name: &str,
        duration_secs: Option<u32>,
        out: &Path,
    ) -> Result<Minted, K8sError> {
        let role = self.roles.get(name).ok_or_else(|| {
            K8sError::Usage(format!(
                "no k8s role `{}` is declared under [plugins.k8s.config.roles]",
                name.chars().take(80).collect::<String>()
            ))
        })?;
        let duration = self.duration(duration_secs)?;
        let (minter, ns, path) = self.stored(cluster)?;
        apart_from_minter(name, role, &ns)?;
        let kubectl = self.kubectl();
        let account = role_account(name);
        let (token, expires) = kubectl.create_token(&path, &ns, &account, duration)?;
        let config = minter.kubeconfig(cluster.as_str(), &account, &role.namespace, &token);
        Self::write_kubeconfig(out, &config, |staged| {
            let review = RoleReview::new(name, role, kubectl.review_role(staged, &ns, role)?, true);
            match review.problem() {
                None => Ok(()),
                Some(problem) => Err(refuse(format!(
                    "refusing to write a `{name}` kubeconfig for `{}`: the minted token is broader \
                     than declared: {problem}",
                    cluster.as_str()
                ))),
            }
        })?;
        Ok(Minted {
            cluster: cluster.as_str().to_owned(),
            role: name.to_owned(),
            namespace: role.namespace.clone(),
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
            roles: Vec::new(),
        };
        let problem = r.problem().unwrap();
        assert!(problem.contains("incomplete"), "{problem}");
        assert!(problem.contains("cannot create"), "{problem}");
        assert!(judge("x", &json!({})).incomplete);
    }

    #[test]
    fn manifest_has_one_narrow_minter_rule() {
        let m = manifest("ops", &BTreeMap::new()).unwrap();
        let role = m.split("---").find(|d| d.contains("kind: Role\n")).unwrap();
        assert!(role.contains("namespace: ops"));
        assert_eq!(role.matches("- apiGroups").count(), 1);
        assert!(role.contains("resources: [\"serviceaccounts/token\"]"));
        assert!(role.contains("resourceNames: [\"agent-viewer\"]"));
        assert!(role.contains("verbs: [\"create\"]"));
        assert!(manifest("../x", &BTreeMap::new()).is_err());
    }

    fn operator() -> Role {
        let r = |groups: &[&str], resources: &[&str], verbs: &[&str]| RoleRule {
            api_groups: groups.iter().map(|s| (*s).to_owned()).collect(),
            resources: resources.iter().map(|s| (*s).to_owned()).collect(),
            verbs: verbs.iter().map(|s| (*s).to_owned()).collect(),
            resource_names: Vec::new(),
        };
        Role {
            namespace: "dagster".to_owned(),
            rules: vec![
                r(&[""], &["pods"], &["get", "list", "create", "delete"]),
                r(&[""], &["pods/log"], &["get"]),
                r(&[""], &["pods/portforward"], &["create"]),
                r(&["batch"], &["jobs"], &["get", "create", "delete"]),
            ],
        }
    }

    #[test]
    fn role_declarations_are_narrow() {
        assert_eq!(check_role("dagster-operator", &operator()), Ok(()));
        let with = |f: &dyn Fn(&mut Role)| {
            let mut role = operator();
            f(&mut role);
            role
        };
        let long = "x".repeat(58);
        let cases: Vec<(&str, Role)> = vec![
            ("view", operator()),
            ("viewer", operator()),
            ("cluster-admin", operator()),
            ("Bad", operator()),
            (&long, operator()),
            ("ops", with(&|r| r.namespace = "kube-system".into())),
            ("ops", with(&|r| r.namespace = "Dagster".into())),
            ("ops", with(&|r| r.rules.clear())),
            ("ops", with(&|r| r.rules[0].resources = vec!["*".into()])),
            ("ops", with(&|r| r.rules[0].verbs = vec!["*".into()])),
            ("ops", with(&|r| r.rules[0].api_groups = vec!["*".into()])),
            (
                "ops",
                with(&|r| r.rules[0].resources = vec!["secrets".into()]),
            ),
            (
                "ops",
                with(&|r| r.rules[0].resources = vec!["secrets/x".into()]),
            ),
            (
                "ops",
                with(&|r| r.rules[0].resources = vec!["serviceaccounts/token".into()]),
            ),
            (
                "ops",
                with(&|r| r.rules[0].resources = vec!["rolebindings".into()]),
            ),
            (
                "ops",
                with(&|r| r.rules[0].resources = vec!["clusterroles".into()]),
            ),
            ("ops", with(&|r| r.rules[0].verbs = vec!["escalate".into()])),
            ("ops", with(&|r| r.rules[0].verbs = vec!["bind".into()])),
            (
                "ops",
                with(&|r| r.rules[0].verbs = vec!["impersonate".into()]),
            ),
            ("ops", with(&|r| r.rules[0].verbs.clear())),
            (
                "ops",
                with(&|r| r.rules[0].resources = vec!["pods\"\n- x".into()]),
            ),
            (
                "ops",
                with(&|r| r.rules[0].resource_names = vec!["a b".into()]),
            ),
        ];
        for (name, role) in cases {
            assert!(check_role(name, &role).is_err(), "{name}: {role:?}");
        }
    }

    #[test]
    fn role_reviews_allow_only_the_declaration() {
        let role = operator();
        let mut rules = baseline();
        rules.push(rule(&[""], &["pods"], &[], &["get", "create"]));
        rules.push(rule(&[""], &["pods/log"], &[], &["get"]));
        rules.push(rule(&["batch"], &["jobs"], &[], &["delete"]));
        let r = judge_role("dagster", &review(&rules, &discovery(), false), &role);
        assert!(r.extra.is_empty(), "{:?}", r.extra);
        for extra in [
            rule(&[""], &["configmaps"], &[], &["get"]),
            rule(&[""], &["pods"], &[], &["get", "patch"]),
            rule(&[""], &["pods/exec"], &[], &["create"]),
            rule(&["apps"], &["jobs"], &[], &["get"]),
            rule(&["*"], &["*"], &[], &["*"]),
            rule(&[""], &["secrets"], &[], &["get"]),
        ] {
            let mut rules = baseline();
            rules.push(extra.clone());
            let r = judge_role("dagster", &review(&rules, &discovery(), false), &role);
            assert_eq!(r.extra.len(), 1, "{extra}");
        }
        // The declared rules hold only in the role's namespace.
        let mut rules = baseline();
        rules.push(rule(&[""], &["pods"], &[], &["get"]));
        assert_eq!(
            judge_role("default", &review(&rules, &discovery(), false), &role)
                .extra
                .len(),
            1
        );
        // Resource names: a declared name list only covers rules limited to those names.
        let mut named = operator();
        named.rules[0].resource_names = vec!["web".into()];
        let ok = rule(&[""], &["pods"], &["web"], &["get"]);
        let other = rule(&[""], &["pods"], &["db"], &["get"]);
        let any = rule(&[""], &["pods"], &[], &["get"]);
        for (r, extras) in [(ok, 0), (other, 1), (any, 1)] {
            let mut rules = baseline();
            rules.push(r.clone());
            let j = judge_role("dagster", &review(&rules, &discovery(), false), &named);
            assert_eq!(j.extra.len(), extras, "{r}");
        }
    }

    #[test]
    fn minter_may_mint_declared_accounts_only() {
        let accounts = vec![VIEWER.to_owned(), role_account("dagster-operator")];
        let both = rule(
            &[""],
            &["serviceaccounts/token"],
            &[VIEWER, "agent-dagster-operator"],
            &["create"],
        );
        let mut rules = baseline();
        rules.push(both.clone());
        let r = judge_with("cylinder", &review(&rules, &discovery(), false), &accounts);
        assert!(r.extra.is_empty() && r.can_mint, "{r:?}");
        assert_eq!(r.mintable, ["agent-dagster-operator", VIEWER]);
        // Without the declaration the same minter is broader than allowed.
        let r = judge("cylinder", &review(&rules, &discovery(), false));
        assert_eq!(r.extra.len(), 1);
    }

    #[test]
    fn manifest_with_a_role() {
        let roles = BTreeMap::from([("dagster-operator".to_owned(), operator())]);
        let m = manifest("cylinder", &roles).unwrap();
        let minter = m
            .split("---")
            .find(|d| d.contains("name: cylinder-minter\n  namespace: cylinder\nrules"))
            .unwrap();
        assert!(
            minter.contains("resourceNames: [\"agent-viewer\", \"agent-dagster-operator\"]"),
            "{minter}"
        );
        let role = m
            .split("---")
            .find(|d| d.contains("kind: Role\n") && d.contains("cylinder-dagster-operator"))
            .unwrap();
        assert!(role.contains("namespace: dagster"), "{role}");
        assert_eq!(role.matches("- apiGroups").count(), 4, "{role}");
        assert!(role.contains("resources: [\"pods/portforward\"]"), "{role}");
        assert!(!role.contains("secrets"), "{role}");
        let binding = m
            .split("---")
            .find(|d| d.contains("kind: RoleBinding") && d.contains("cylinder-dagster-operator"))
            .unwrap();
        assert!(binding.contains("name: agent-dagster-operator\n    namespace: cylinder"));
        let mut same = operator();
        same.namespace = "cylinder".into();
        let roles = BTreeMap::from([("ops".to_owned(), same)]);
        assert!(matches!(
            manifest("cylinder", &roles),
            Err(K8sError::Usage(_))
        ));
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
