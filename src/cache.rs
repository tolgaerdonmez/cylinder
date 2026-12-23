//! The per-grant token cache shared by the credential helper and the `gh` shim (L-3, L-10).
//!
//! `state/tokens/<grant>/<owner>.json` holds the token a grant uses for one owner and when it
//! expires. A grant may allow different things on its repositories, which one token cannot: it then has one
//! per repository, in `<owner>@<repo>.json`. Readers never lock: entries are replaced by atomic rename. A process that finds fewer
//! than ten minutes left takes `<owner>.lock`, re-reads (another process may have minted while it
//! waited) and only then mints, so at most one mint per grant and owner is in flight.
//!
//! A mint is the only step that writes the database: it slides the grant's lifetime and audits
//! the mint (token type, never the value). The cached path only reads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use cylinder_core::{Cause, Journal};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::app::App;
use crate::clock::HOUR;
use crate::fsutil::{self, ProtectedError};
use crate::github::{Mode, REMINT_MARGIN, common, of_account, permissions};
use crate::grant::scope::Source;
use crate::grant::{self, Grant, partial};
use crate::host::Host;
use crate::kernel::Capability;
use crate::output::{CyError, CyResult};
use crate::redact::Secret;

/// What kind of token a cache entry holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// The App's user access token (dual identity).
    UserToServer,
    /// An installation token.
    Installation,
}

/// One cache entry.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The token.
    pub token: Secret,
    /// When this entry stops being served (unix ms).
    pub expires_at: i64,
    /// The token type.
    pub kind: Kind,
    /// The username git should send with it.
    pub username: String,
    /// The other extensions whose permissions it carries. When one is over or a new one came, the
    /// entry is not served any more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<String>,
}

fn valid_owner(owner: &str) -> CyResult<()> {
    let ok = !owner.is_empty()
        && owner.len() <= 39
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(CyError::new(
            "cache.bad_owner",
            format!("`{owner}` is not a GitHub account name"),
        ))
    }
}

/// The names of the grant's repositories of `owner`.
fn repositories(grant: &Grant, owner: &str) -> Vec<String> {
    grant
        .request
        .repos
        .iter()
        .filter_map(|r| {
            let (o, name) = r.split_once('/')?;
            o.eq_ignore_ascii_case(owner).then(|| name.to_owned())
        })
        .collect()
}

/// The permissions `capabilities` give on `resource` itself.
fn on(capabilities: &[Capability], resource: &str) -> BTreeMap<String, String> {
    let there: Vec<_> = capabilities
        .iter()
        .filter(|c| c.provider() == "github" && c.resource().eq_ignore_ascii_case(resource))
        .cloned()
        .collect();
    permissions(&there)
}

/// Whether `owner`'s repositories need a token each. GitHub gives one set of permissions to all
/// repositories of a token, so one token serves them only when they have the same, and when the
/// organization's own access, whose token names no repository, is not among them.
fn token_each(grant: &Grant, owner: &str, capabilities: &[Capability]) -> bool {
    if grant.request.mode != Mode::AppBot {
        return false;
    }
    let mut each = repositories(grant, owner)
        .into_iter()
        .map(|name| on(capabilities, &format!("{owner}/{name}")));
    let Some(first) = each.next() else {
        return false;
    };
    partial::per_repository(grant)
        || !on(capabilities, owner).is_empty()
        || each.any(|other| other != first)
}

/// The name of `repo` when a token of `grant` is for that repository alone.
fn single<'a>(
    grant: &Grant,
    owner: &str,
    repo: Option<&'a str>,
    capabilities: &[Capability],
) -> Option<&'a str> {
    let (account, name) = repo?.split_once('/')?;
    (account.eq_ignore_ascii_case(owner)
        && grant.request.covers(repo?)
        && token_each(grant, owner, capabilities))
    .then_some(name)
}

/// The cache entry and lock for `owner`, or for its repository `single`. A repository name that
/// is covered was checked when the grant was requested and holds no `/`.
fn paths(app: &App, grant: &str, owner: &str, single: Option<&str>) -> (PathBuf, PathBuf) {
    let dir = app.token_dir(grant);
    let name = single
        .map_or_else(|| owner.to_owned(), |repo| format!("{owner}@{repo}"))
        .to_ascii_lowercase();
    (
        dir.join(format!("{name}.json")),
        dir.join(format!("{name}.lock")),
    )
}

fn read(path: &Path) -> CyResult<Option<Entry>> {
    match fsutil::read_protected(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(ProtectedError::Missing(_)) => Ok(None),
        Err(e) => Err(CyError::new("cache.unprotected", e.to_string())),
    }
}

fn fresh(entry: &Entry, now: i64) -> bool {
    entry.expires_at - now > REMINT_MARGIN
}

/// The cached entry for a grant and owner if it has more than the re-mint margin left. Never
/// writes anything.
///
/// # Errors
///
/// A refused cache file.
pub fn cached(app: &App, grant: &str, owner: &str) -> CyResult<Option<Entry>> {
    valid_owner(owner)?;
    let (path, _) = paths(app, grant, owner, None);
    Ok(read(&path)?.filter(|e| fresh(e, app.clock.now_ms())))
}

/// The token for `grant` and `owner`: the cached one, or a newly minted one (under the lock).
/// `repo` is the repository the call is for, if it names one. The caller has checked that the
/// grant is live and covers it.
///
/// # Errors
///
/// `grant.once.not_running`, `cache.no_permission`, a mint error, or a refused cache file.
pub async fn token(
    app: &App,
    journal: &Journal,
    grant: &Grant,
    owner: &str,
    repo: Option<&str>,
) -> CyResult<Entry> {
    // Before the cache: a `once` grant has no token outside its run, wherever it is asked for.
    grant::scope::may_mint(app, grant)?;
    valid_owner(owner)?;
    let source = match grant.request.mode {
        Mode::AppBot => grant::scope::source(journal, grant, app.clock.now_ms())?,
        // The user token reaches the same whatever the grant says.
        Mode::User => Source::default(),
    };
    let single = single(grant, owner, repo, &source.capabilities);
    let (path, lock_path) = paths(app, &grant.id, owner, single);
    let usable = |e: &Entry| {
        fresh(e, app.clock.now_ms()) && e.with.iter().eq(source.others.iter().map(|(id, _)| id))
    };
    if let Some(entry) = read(&path)?.filter(usable) {
        return Ok(entry);
    }
    let _lock = fsutil::lock(&lock_path).map_err(CyError::internal)?;
    if let Some(entry) = read(&path)?.filter(usable) {
        return Ok(entry);
    }
    let entry = mint(app, grant, owner, single, &source).await?;
    fsutil::write_atomic(
        &path,
        &serde_json::to_vec(&entry).map_err(CyError::internal)?,
        0o600,
    )
    .map_err(CyError::internal)?;
    let now = app.clock.now_ms();
    let expires = grant::slide(journal, grant, now)?;
    journal.store().write(|tx| {
        tx.audit(
            &Cause::new("github-app"),
            "lease.minted",
            &grant.id,
            &json!({
                "owner": owner,
                "repo": single,
                "token_type": entry.kind,
                "expires_at": entry.expires_at,
                "grant_expires_at": expires,
                "parent": grant.request.parent,
                "with": entry.with,
            }),
        )
    })?;
    Ok(entry)
}

/// What a token is minted for: the repositories (none is the whole installation) and permissions.
type Reach = (Option<Vec<String>>, BTreeMap<String, String>);

/// What a token for `owner` may do; `capabilities` are the account's. For one repository, what is
/// allowed there; else the organization's own access, which reaches no single repository's, or what
/// all repositories have in common.
fn reach(
    grant: &Grant,
    owner: &str,
    single: Option<&str>,
    capabilities: &[Capability],
) -> CyResult<Reach> {
    let on = |resource: &str| on(capabilities, resource);
    let repos = repositories(grant, owner);
    let (repos, allowed) = match single {
        Some(name) => (Some(vec![name.to_owned()]), on(&format!("{owner}/{name}"))),
        None if !on(owner).is_empty() => (None, on(owner)),
        None => {
            let mut each = repos.iter().map(|name| on(&format!("{owner}/{name}")));
            let first = each.next().unwrap_or_default();
            let common = each.fold(first, |all, next| common(&all, &next));
            (Some(repos), common)
        }
    };
    // GitHub takes "no permissions" for "all of them".
    if allowed.is_empty() {
        let what = single.map_or_else(|| owner.to_owned(), |name| format!("{owner}/{name}"));
        return Err(partial::no_token(grant, &what));
    }
    Ok((repos, allowed))
}

async fn mint(
    app: &App,
    grant: &Grant,
    owner: &str,
    single: Option<&str>,
    source: &Source,
) -> CyResult<Entry> {
    let host = Host::start(app).await?;
    let github = host.github()?;
    let cause = Cause::new("github-app");
    let now = app.clock.now_ms();
    let entry = match grant.request.mode {
        Mode::User => {
            let user = github.user_token(&cause).await?;
            Entry {
                username: user
                    .login
                    .clone()
                    .unwrap_or_else(|| "x-access-token".to_owned()),
                expires_at: user.expires_at.min(now + HOUR),
                token: user.access_token,
                kind: Kind::UserToServer,
                with: Vec::new(),
            }
        }
        Mode::AppBot => {
            let installation = grant
                .request
                .installations
                .iter()
                .find(|(o, _)| o.eq_ignore_ascii_case(owner))
                .map(|(_, i)| i.clone())
                .ok_or_else(|| {
                    CyError::new(
                        "cache.no_installation",
                        format!("grant `{}` has no installation for `{owner}`", grant.id),
                    )
                })?;
            let capabilities = of_account(&source.capabilities, owner);
            let (repos, perms) = reach(grant, owner, single, &capabilities)?;
            // On record under every extension it is made of, so that it ends with the first.
            let mut fibers = vec![grant.fiber_id.clone().unwrap_or_default()];
            fibers.extend(source.others.iter().map(|(_, fiber)| fiber.clone()));
            let (token, expires_at) = github
                .mint_installation(&cause, &fibers, &installation, repos.as_deref(), &perms)
                .await?;
            Entry {
                token,
                expires_at,
                kind: Kind::Installation,
                username: "x-access-token".to_owned(),
                with: source.others.iter().map(|(id, _)| id.clone()).collect(),
            }
        }
    };
    host.stop().await;
    Ok(entry)
}
