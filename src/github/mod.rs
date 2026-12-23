//! The `github-app` plugin: this box's GitHub App turned into grant credentials (H-1–H-3, H-8,
//! H-9).
//!
//! - **Mode `user`** (default, dual identity): git and `gh` get the App's *user access token*, so
//!   GitHub shows the developer's avatar with this box's App badge. The token is refreshed under a
//!   box-wide lock, the rotated refresh token persisted before the new access token is used.
//! - **Mode `app-bot`**: installation tokens restricted to the owner's granted permissions and,
//!   for repository-only owners, repositories. Organization capabilities require omitting the
//!   repository restriction. Tokens are journaled (sealed) and revoked when the grant ends.
//!
//! Both modes mint only with the App stored for this box, for installations whose numeric account
//! id is allowlisted, and for repositories the App's installation covers.

pub mod api;
pub mod oauth;

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;

use cylinder_core::journal::Intent;
use cylinder_core::{BoxError, Cause, Ctx, EffectKind, Inject, Journal, Plugin, Service as _};
use reqwest::{Method, StatusCode};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::clock::{Clock, MINUTE, parse_rfc3339};
use crate::fsutil;
use crate::output::{CyError, CyResult};
use crate::redact::Secret;
use crate::rootstore::{RootStore, UserToken};
use api::{Api, Auth, Response};

/// Re-mint (or refresh) when fewer than this many milliseconds remain.
pub const REMINT_MARGIN: i64 = 10 * MINUTE;

/// How grant credentials are minted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// The App's user access token: work shows as the developer via the App (dual identity).
    #[default]
    User,
    /// Downscoped installation tokens: work shows as the App's bot.
    AppBot,
}

impl std::fmt::Display for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::User => "user",
            Self::AppBot => "app-bot",
        })
    }
}

fn default_api_url() -> String {
    "https://api.github.com".to_owned()
}

fn default_web_url() -> String {
    "https://github.com".to_owned()
}

/// `[plugins.github-app.config]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GithubConfig {
    /// `user` (default) or `app-bot`.
    #[serde(default)]
    pub mode: Mode,
    /// The REST API base URL.
    #[serde(default = "default_api_url")]
    pub api_url: String,
    /// The web base URL (OAuth, App pages, git remotes).
    #[serde(default = "default_web_url")]
    pub web_url: String,
    /// Allowed accounts: login → numeric account id. Nothing is minted for any other account.
    #[serde(default)]
    pub accounts: BTreeMap<String, u64>,
    /// The developer's login, used to name the App in `cy github setup` (`<owner>-<box>`).
    pub owner: Option<String>,
}

impl Default for GithubConfig {
    fn default() -> Self {
        Self {
            mode: Mode::default(),
            api_url: default_api_url(),
            web_url: default_web_url(),
            accounts: BTreeMap::new(),
            owner: None,
        }
    }
}

impl GithubConfig {
    /// The git host `scheme://host[:port]` the credential helper serves.
    #[must_use]
    pub fn git_url(&self) -> String {
        self.web_url.trim_end_matches('/').to_owned()
    }

    /// The git host name (`github.com`).
    #[must_use]
    pub fn git_host(&self) -> String {
        let url = self.git_url();
        let rest = url.split_once("://").map_or(url.as_str(), |(_, r)| r);
        rest.split('/').next().unwrap_or(rest).to_owned()
    }
}

/// An installation of this box's App.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installation {
    /// The installation id.
    pub id: u64,
    /// The account login.
    pub account: String,
    /// The numeric account id.
    pub account_id: u64,
    /// What the App may do there, as GitHub said when it was looked up; not stored.
    #[serde(skip)]
    pub permissions: BTreeMap<String, String>,
}

impl Installation {
    fn read(body: &Value) -> Self {
        Self {
            id: body["id"].as_u64().unwrap_or_default(),
            account: body["account"]["login"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            account_id: body["account"]["id"].as_u64().unwrap_or_default(),
            permissions: body["permissions"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(name, level)| Some((name.clone(), level.as_str()?.to_owned())))
                .collect(),
        }
    }

    /// Checks that a token with `needed` can be minted here: GitHub refuses the whole token when
    /// the App lacks one permission of it.
    ///
    /// # Errors
    ///
    /// `github.permission_missing`.
    pub fn allows(&self, needed: &BTreeMap<String, String>) -> CyResult<()> {
        // Every App may read metadata, whatever the answer lists.
        let missing = needed.iter().find(|(name, level)| {
            !(name.as_str() == "metadata" && level.as_str() == "read")
                && self
                    .permissions
                    .get(*name)
                    .is_none_or(|have| rank(level).is_none() || rank(have) < rank(level))
        });
        match missing {
            None => Ok(()),
            Some((name, level)) => Err(CyError::new(
                "github.permission_missing",
                format!(
                    "this box's App has no `{name}: {level}` on `{}`",
                    self.account
                ),
            )
            .hint("give the App that permission on GitHub and accept it for the account")),
        }
    }
}

/// The journaled revocation of one installation token.
pub struct RevokeInstallationToken;

/// What the revocation's intent records (no token, no path).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevokePayload {
    /// The installation the token belongs to.
    pub installation: u64,
    /// The account login.
    pub owner: String,
}

/// The sealed token and its expiry, attached at commit.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SealedToken {
    /// The token sealed with the box key (hex).
    pub sealed: String,
    /// When GitHub expires it (unix ms).
    pub expires_at: i64,
}

impl EffectKind for RevokeInstallationToken {
    const KIND: &'static str = "github.revoke-installation-token";
    const VERSION: u32 = 1;
    type Payload = RevokePayload;
    type Handle = SealedToken;
}

/// Which box this process runs on.
#[derive(Debug, Clone)]
pub struct BoxName(pub String);

impl cylinder_core::Service for BoxName {
    const NAME: &'static str = "box";
}

/// The `github` service.
pub struct GithubService {
    cfg: GithubConfig,
    box_name: String,
    rootstore: Arc<RootStore>,
    journal: Arc<Journal>,
    clock: Arc<dyn Clock>,
    api: Api,
}

impl std::fmt::Debug for GithubService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GithubService")
            .field("box", &self.box_name)
            .field("mode", &self.cfg.mode)
            .finish_non_exhaustive()
    }
}

impl cylinder_core::Service for GithubService {
    const NAME: &'static str = "github";
}

/// What the plugin injects.
#[derive(Inject)]
pub struct GithubDeps {
    journal: Arc<Journal>,
    rootstore: Arc<RootStore>,
    clock: Arc<dyn Clock>,
    box_name: Arc<BoxName>,
}

/// The `github-app` plugin.
pub struct GithubPlugin;

impl Plugin for GithubPlugin {
    const NAME: &'static str = "github-app";
    type Config = GithubConfig;
    type Deps = GithubDeps;

    fn provides() -> &'static [&'static str] {
        &["github"]
    }

    fn apply(
        ctx: Ctx,
        config: Self::Config,
        deps: Self::Deps,
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        std::future::ready(Self::start(&ctx, config, deps))
    }
}

impl GithubPlugin {
    fn start(ctx: &Ctx, config: GithubConfig, deps: GithubDeps) -> Result<(), BoxError> {
        let service = Arc::new(GithubService::new(
            config,
            deps.box_name.0.clone(),
            deps.rootstore,
            deps.journal.clone(),
            deps.clock,
        ));
        let compensating = service.clone();
        deps.journal
            .compensator::<RevokeInstallationToken, _, _>(ctx, move |c| {
                let service = compensating.clone();
                async move {
                    let Some(handle) = c.handle else {
                        // The writer crashed before minting finished; an unseen token dies
                        // within the hour on its own.
                        return Ok(());
                    };
                    // The journal stores the error text: scrub it here, where the token is known.
                    service
                        .revoke_sealed(&handle)
                        .await
                        .map_err(|e| crate::redact::scrub(&e.message).into())
                }
            });
        ctx.provide(&GithubService::key(), service)?;
        Ok(())
    }
}

fn now_secs(clock: &dyn Clock) -> i64 {
    clock.now_ms().div_euclid(1000)
}

impl GithubService {
    /// A service for `box_name` with `cfg`.
    #[must_use]
    pub fn new(
        cfg: GithubConfig,
        box_name: String,
        rootstore: Arc<RootStore>,
        journal: Arc<Journal>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let api = Api::new(&cfg.api_url, &cfg.web_url);
        Self {
            cfg,
            box_name,
            rootstore,
            journal,
            clock,
            api,
        }
    }

    /// The config.
    #[must_use]
    pub fn config(&self) -> &GithubConfig {
        &self.cfg
    }

    /// The client.
    #[must_use]
    pub fn api(&self) -> &Api {
        &self.api
    }

    /// A REST call with this box's App JWT; on a JWT time error, retries once with GitHub's
    /// clock (H-8).
    ///
    /// # Errors
    ///
    /// No App, a bad key or a transport error.
    pub async fn app_call(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> CyResult<Response> {
        let jwt = self
            .rootstore
            .sign_app_jwt(&self.box_name, now_secs(&*self.clock))?;
        let first = self
            .api
            .rest(method.clone(), path, &Auth::Bearer(&jwt), body)
            .await?;
        if !first.jwt_time_error() {
            return Ok(first);
        }
        let Some(server) = first.date else {
            return Ok(first);
        };
        let jwt = self
            .rootstore
            .sign_app_jwt(&self.box_name, server.div_euclid(1000))?;
        self.api.rest(method, path, &Auth::Bearer(&jwt), body).await
    }

    fn allowlisted(&self, installation: &Installation) -> CyResult<()> {
        match self
            .cfg
            .accounts
            .iter()
            .find(|(owner, _)| owner.eq_ignore_ascii_case(&installation.account))
            .map(|(_, id)| id)
        {
            Some(id) if *id == installation.account_id => Ok(()),
            Some(id) => Err(CyError::new(
                "github.account_not_allowed",
                format!(
                    "account `{}` has id {} but the allowlist says {id}",
                    installation.account, installation.account_id
                ),
            )),
            None => Err(CyError::new(
                "github.account_not_allowed",
                format!("account `{}` is not in the allowlist", installation.account),
            )
            .hint("add it to [plugins.github-app.config.accounts] as login = numeric id")),
        }
    }

    /// The installation of this box's App that covers `owner/repo`, refused when the account is
    /// not allowlisted or the repository is not covered.
    ///
    /// # Errors
    ///
    /// `github.repo_not_covered`, `github.account_not_allowed` or a call error.
    pub async fn installation_for(&self, owner: &str, repo: &str) -> CyResult<Installation> {
        if !self
            .cfg
            .accounts
            .keys()
            .any(|o| o.eq_ignore_ascii_case(owner))
        {
            return Err(CyError::new(
                "github.account_not_allowed",
                format!("account `{owner}` is not in the allowlist"),
            )
            .hint("add it to [plugins.github-app.config.accounts] as login = numeric id"));
        }
        let resp = self
            .app_call(
                Method::GET,
                &format!("/repos/{owner}/{repo}/installation"),
                None,
            )
            .await?;
        if resp.status == StatusCode::NOT_FOUND {
            return Err(CyError::new(
                "github.repo_not_covered",
                format!("this box's App is not installed on `{owner}/{repo}`"),
            )
            .hint("add the repository to the App's installation (selected repositories)"));
        }
        let resp = resp.check("github.installation", "looking up the installation")?;
        let installation = Installation::read(&resp.body);
        self.allowlisted(&installation)?;
        Ok(installation)
    }

    /// The App installation for an organization, verified against the numeric account allowlist.
    ///
    /// # Errors
    ///
    /// `github.org_not_covered`, `github.account_not_allowed` or a call error.
    pub async fn installation_for_org(&self, owner: &str) -> CyResult<Installation> {
        let owner = self
            .cfg
            .accounts
            .keys()
            .find(|o| o.eq_ignore_ascii_case(owner))
            .ok_or_else(|| {
                CyError::new(
                    "github.account_not_allowed",
                    format!("account `{owner}` is not in the allowlist"),
                )
                .hint("add it to [plugins.github-app.config.accounts] as login = numeric id")
            })?;
        let resp = self
            .app_call(Method::GET, &format!("/orgs/{owner}/installation"), None)
            .await?;
        if resp.status == StatusCode::NOT_FOUND {
            return Err(CyError::new(
                "github.org_not_covered",
                format!("this box's App is not installed on organization `{owner}`"),
            )
            .hint("install the App on the organization"));
        }
        let resp = resp.check(
            "github.installation",
            "looking up the organization installation",
        )?;
        let installation = Installation::read(&resp.body);
        self.allowlisted(&installation)?;
        Ok(installation)
    }

    /// Checks that this box's App can mint tokens for all of `capabilities` on `repos`, so that a
    /// request offers to be approved in part only when the result could be issued.
    ///
    /// # Errors
    ///
    /// Why it cannot, or `github.timeout` when GitHub did not say so in time.
    pub async fn can_mint(
        &self,
        repos: &[String],
        capabilities: &[crate::kernel::Capability],
    ) -> CyResult<()> {
        let check = async {
            let mut accounts: Vec<String> = Vec::new();
            for repo in repos {
                let (owner, name) = repo.split_once('/').unwrap_or_default();
                let of_repo = of_account(capabilities, owner);
                self.installation_for(owner, name)
                    .await?
                    .allows(&permissions(&of_repo))?;
                accounts.push(owner.to_ascii_lowercase());
            }
            for c in capabilities.iter().filter(|c| c.provider() == "github") {
                let owner = c.account().to_ascii_lowercase();
                if !accounts.contains(&owner) {
                    self.installation_for_org(&owner)
                        .await?
                        .allows(&permissions(&of_account(capabilities, &owner)))?;
                    accounts.push(owner);
                }
            }
            Ok(())
        };
        tokio::time::timeout(CAN_MINT_WAIT, check)
            .await
            .unwrap_or_else(|_| {
                Err(CyError::new(
                    "github.timeout",
                    "GitHub did not answer in time",
                ))
            })
    }

    /// The user access token, refreshed first when fewer than [`REMINT_MARGIN`] remain. The
    /// refresh runs under the box-wide lock and persists the rotated tokens before returning.
    ///
    /// # Errors
    ///
    /// `github.login_required` when there is no usable token, or a refresh error.
    pub async fn user_token(&self, cause: &Cause) -> CyResult<UserToken> {
        let login = || {
            CyError::new(
                "github.login_required",
                "this box has no usable GitHub user token",
            )
            .hint("run `cy github login` (once per box) or `cy github import --user-token`")
        };
        let fresh = |t: &UserToken, now: i64| t.expires_at - now > REMINT_MARGIN;
        let current = self.rootstore.user()?.ok_or_else(login)?;
        if fresh(&current, self.clock.now_ms()) {
            return Ok(current);
        }
        let _lock = fsutil::lock(&self.rootstore.user_lock_path()).map_err(CyError::internal)?;
        let current = self.rootstore.user()?.ok_or_else(login)?;
        let now = self.clock.now_ms();
        if fresh(&current, now) {
            return Ok(current);
        }
        let refresh = match (&current.refresh_token, current.refresh_expires_at) {
            (Some(r), Some(until)) if until > now => r.clone(),
            (Some(r), None) => r.clone(),
            _ => return Err(login()),
        };
        let app = self.rootstore.app_for(&self.box_name)?;
        let secret = self.rootstore.client_secret(&self.box_name)?;
        let resp = self
            .api
            .oauth(
                "/login/oauth/access_token",
                &Auth::None,
                &[
                    ("client_id", &app.client_id),
                    ("client_secret", secret.expose()),
                    ("grant_type", "refresh_token"),
                    ("refresh_token", refresh.expose()),
                ],
            )
            .await?;
        let next = oauth::token_from(&resp, now, current.login.clone())
            .map_err(|e| if e.code == "github.oauth" { login() } else { e })?;
        // Persist the rotation before anyone uses the new access token: the old refresh token
        // is spent.
        self.rootstore.put_user(&next)?;
        self.journal.store().write(|tx| {
            tx.audit(
                cause,
                "github.user_token.refreshed",
                &self.box_name,
                &json!({ "expires_at": next.expires_at, "token_type": "user-to-server" }),
            )
        })?;
        Ok(next)
    }

    /// Mints an installation token restricted to `permissions` and, when present, `repos`
    /// (names without owner). Organization capabilities require `repos: None`. The token is
    /// journaled as an effect of each of `fibers` before it is used, and revoked with the first that
    /// ends.
    ///
    /// # Errors
    ///
    /// A journal error (nothing is minted then) or a GitHub error.
    pub async fn mint_installation(
        &self,
        cause: &Cause,
        fibers: &[String],
        installation: &Installation,
        repos: Option<&[String]>,
        permissions: &BTreeMap<String, String>,
    ) -> CyResult<(Secret, i64)> {
        let mut intents = Vec::new();
        for fiber in fibers {
            let intent = self.journal.intent::<RevokeInstallationToken>(
                cause,
                fiber,
                &format!("installation token for {}", installation.account),
                &RevokePayload {
                    installation: installation.id,
                    owner: installation.account.clone(),
                },
            );
            match intent {
                Ok(intent) => intents.push(intent),
                Err(e) => {
                    self.abandon(cause, intents);
                    return Err(e.into());
                }
            }
        }
        let mut body = json!({ "permissions": permissions });
        if let Some(repos) = repos {
            body["repositories"] = json!(repos);
        }
        let resp = match self
            .app_call(
                Method::POST,
                &format!("/app/installations/{}/access_tokens", installation.id),
                Some(&body),
            )
            .await
            .and_then(|r| r.check("github.mint", "minting an installation token"))
        {
            Ok(r) => r,
            Err(e) => {
                self.abandon(cause, intents);
                return Err(e);
            }
        };
        let token = Secret::new(resp.body["token"].as_str().unwrap_or_default());
        let expires_at = resp.body["expires_at"]
            .as_str()
            .and_then(parse_rfc3339)
            .unwrap_or_else(|| self.clock.now_ms() + 60 * MINUTE);
        let sealed = self.rootstore.seal(&token)?;
        let handle = SealedToken { sealed, expires_at };
        let mut intents = intents.into_iter();
        while let Some(intent) = intents.next() {
            let committed = self
                .journal
                .commit::<RevokeInstallationToken>(cause, intent, &handle);
            if let Err(e) = committed {
                // We cannot record it, so it must not be used.
                self.abandon(cause, intents);
                let _ = self.revoke(&token).await;
                return Err(e.into());
            }
        }
        Ok((token, expires_at))
    }

    /// Drops intents under which nothing was minted.
    fn abandon(&self, cause: &Cause, intents: impl IntoIterator<Item = Intent>) {
        for intent in intents {
            let _ = self.journal.abandon(cause, intent);
        }
    }

    /// Revokes a token at GitHub. Already revoked or expired counts as success.
    ///
    /// # Errors
    ///
    /// A transport error or an unexpected status.
    pub async fn revoke(&self, token: &Secret) -> CyResult<()> {
        let resp = self
            .api
            .rest(
                Method::DELETE,
                "/installation/token",
                &Auth::Token(token),
                None,
            )
            .await?;
        match resp.status {
            StatusCode::NO_CONTENT | StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND => Ok(()),
            _ => Err(CyError::new(
                "github.revoke",
                format!(
                    "revoking a token: GitHub answered {} {}",
                    resp.status.as_u16(),
                    resp.message()
                ),
            )),
        }
    }

    async fn revoke_sealed(&self, handle: &SealedToken) -> CyResult<()> {
        if handle.expires_at <= self.clock.now_ms() {
            return Ok(());
        }
        let token = self.rootstore.unseal(&handle.sealed)?;
        self.revoke(&token).await
    }

    /// Appends `footer` to a pull request's body (once) and adds `label` (H-10).
    ///
    /// # Errors
    ///
    /// A GitHub error.
    pub async fn attribute_pr(
        &self,
        token: &Secret,
        repo: &str,
        number: u64,
        footer: &str,
        label: &str,
    ) -> CyResult<()> {
        attribute_pr(&self.api, token, repo, number, footer, label).await
    }

    /// GitHub's view of this box: clock skew and the user token's rate limit (for `cy doctor`).
    ///
    /// # Errors
    ///
    /// A transport error.
    pub async fn health(&self) -> CyResult<Value> {
        let user = self.rootstore.user()?;
        let probe = match &user {
            Some(t) if t.expires_at > self.clock.now_ms() => {
                self.api
                    .rest(
                        Method::GET,
                        "/rate_limit",
                        &Auth::Token(&t.access_token),
                        None,
                    )
                    .await?
            }
            _ => self.app_call(Method::GET, "/app", None).await?,
        };
        let skew_ms = probe.date.map(|d| self.clock.now_ms() - d);
        Ok(json!({
            "reachable": true,
            "status": probe.status.as_u16(),
            "clock_skew_ms": skew_ms,
            "clock_skew_warning": skew_ms.is_some_and(|s| s.abs() > 30_000),
            "ratelimit_remaining": probe.ratelimit_remaining,
        }))
    }
}

/// How long a new request waits for GitHub to say what the App may do.
const CAN_MINT_WAIT: std::time::Duration = std::time::Duration::from_secs(8);

/// The GitHub capabilities among `capabilities` that name `account` or a repository of it.
#[must_use]
pub fn of_account(
    capabilities: &[crate::kernel::Capability],
    account: &str,
) -> Vec<crate::kernel::Capability> {
    capabilities
        .iter()
        .filter(|c| c.provider() == "github" && c.account().eq_ignore_ascii_case(account))
        .cloned()
        .collect()
}

/// How far a permission level reaches; `None`, below all others, for one cylinder does not know.
fn rank(level: &str) -> Option<u8> {
    match level {
        "read" => Some(1),
        "write" => Some(2),
        "admin" => Some(3),
        _ => None,
    }
}

/// What `a` and `b` have in common: the permissions both name, each at the lower level. A level
/// cylinder does not know is nothing in common.
#[must_use]
pub fn common(
    a: &BTreeMap<String, String>,
    b: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    a.iter()
        .filter_map(|(name, one)| {
            let other = b.get(name)?;
            let lower = if rank(one)? <= rank(other)? {
                one
            } else {
                other
            };
            Some((name.clone(), lower.clone()))
        })
        .collect()
}

/// The GitHub permissions a grant's capabilities name (`contents=write` → `contents: write`).
#[must_use]
pub fn permissions(capabilities: &[crate::kernel::Capability]) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for c in capabilities.iter().filter(|c| c.provider() == "github") {
        if let Some((name, level)) = c.access().split_once('=') {
            let name = name.replace('-', "_");
            let stronger = out.get(&name).is_none_or(|l| rank(l) < rank(level));
            if stronger {
                out.insert(name, level.to_owned());
            }
        }
    }
    out
}

/// Appends `footer` to a pull request's body (once) and adds `label` (H-10), with the token the
/// grant's job already holds.
///
/// # Errors
///
/// A GitHub error.
pub async fn attribute_pr(
    api: &Api,
    token: &Secret,
    repo: &str,
    number: u64,
    footer: &str,
    label: &str,
) -> CyResult<()> {
    let auth = Auth::Token(token);
    let path = format!("/repos/{repo}/pulls/{number}");
    let pr = api
        .rest(Method::GET, &path, &auth, None)
        .await?
        .check("github.pr", "reading the pull request")?;
    let body = pr.body["body"].as_str().unwrap_or_default().to_owned();
    if !body.contains(footer) {
        let body = if body.trim().is_empty() {
            footer.to_owned()
        } else {
            format!("{}\n\n{footer}", body.trim_end())
        };
        api.rest(Method::PATCH, &path, &auth, Some(&json!({ "body": body })))
            .await?
            .check("github.pr", "adding the agent footer")?;
    }
    api.rest(
        Method::POST,
        &format!("/repos/{repo}/issues/{number}/labels"),
        &auth,
        Some(&json!({ "labels": [label] })),
    )
    .await?
    .check("github.pr", "adding the agent label")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(name, level)| ((*name).to_owned(), (*level).to_owned()))
            .collect()
    }

    #[test]
    fn common_permissions_are_the_lower_ones_in_both_orders() {
        for (one, other, lower) in [
            ("write", "admin", Some("write")),
            ("read", "admin", Some("read")),
            ("read", "write", Some("read")),
            ("admin", "admin", Some("admin")),
            ("write", "maintain", None),
            ("maintain", "maintain", None),
        ] {
            let (a, b) = (
                levels(&[("contents", one), ("issues", "write")]),
                levels(&[("contents", other), ("checks", "read")]),
            );
            let expected = lower.map_or_else(BTreeMap::new, |l| levels(&[("contents", l)]));
            assert_eq!(common(&a, &b), expected, "{one} {other}");
            assert_eq!(common(&b, &a), expected, "{other} {one}");
        }
    }

    #[test]
    fn a_repository_gets_its_highest_level_in_both_orders() {
        for (low, high) in [("read", "write"), ("write", "admin"), ("read", "admin")] {
            for order in [[low, high], [high, low]] {
                let capabilities = order.map(|level| {
                    let name = format!("github:acme/app#contents={level}");
                    crate::kernel::Capability::parse(&name).unwrap()
                });
                assert_eq!(permissions(&capabilities), levels(&[("contents", high)]));
            }
        }
    }

    #[test]
    fn an_app_allows_only_levels_it_is_known_to_reach() {
        let allows = |have: &str, needed: &str| {
            let installation = Installation {
                id: 1,
                account: "acme".to_owned(),
                account_id: 1,
                permissions: levels(&[("contents", have)]),
            };
            installation
                .allows(&levels(&[("contents", needed)]))
                .is_ok()
        };
        assert!(allows("write", "read") && allows("admin", "write") && allows("read", "read"));
        assert!(!allows("read", "write") && !allows("write", "admin"));
        assert!(!allows("maintain", "read") && !allows("admin", "maintain"));
    }
}
