//! The per-grant token cache shared by the credential helper and the `gh` shim (L-3, L-10).
//!
//! `state/tokens/<grant>/<owner>.json` holds the token a grant uses for one owner and when it
//! expires. Readers never lock: entries are replaced by atomic rename. A process that finds fewer
//! than ten minutes left takes `<owner>.lock`, re-reads (another process may have minted while it
//! waited) and only then mints, so at most one mint per grant and owner is in flight.
//!
//! A mint is the only step that writes the database: it slides the grant's lifetime and audits
//! the mint (token type, never the value). The cached path only reads.

use std::path::{Path, PathBuf};

use cylinder_core::{Cause, Journal};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::app::App;
use crate::clock::HOUR;
use crate::fsutil::{self, ProtectedError};
use crate::github::{Mode, REMINT_MARGIN, permissions};
use crate::grant::{self, Grant};
use crate::host::Host;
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

fn paths(app: &App, grant: &str, owner: &str) -> (PathBuf, PathBuf) {
    let dir = app.token_dir(grant);
    let owner = owner.to_ascii_lowercase();
    (
        dir.join(format!("{owner}.json")),
        dir.join(format!("{owner}.lock")),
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
    let (path, _) = paths(app, grant, owner);
    Ok(read(&path)?.filter(|e| fresh(e, app.clock.now_ms())))
}

/// The token for `grant` and `owner`: the cached one, or a newly minted one (under the lock).
/// The caller has checked that the grant is live and covers the repository.
///
/// # Errors
///
/// `grant.once.not_running`, a mint error, or a refused cache file.
pub async fn token(app: &App, journal: &Journal, grant: &Grant, owner: &str) -> CyResult<Entry> {
    // Before the cache: a `once` grant has no token outside its run, wherever it is asked for.
    grant::scope::may_mint(app, grant)?;
    if let Some(entry) = cached(app, &grant.id, owner)? {
        return Ok(entry);
    }
    let (path, lock_path) = paths(app, &grant.id, owner);
    let _lock = fsutil::lock(&lock_path).map_err(CyError::internal)?;
    if let Some(entry) = read(&path)?.filter(|e| fresh(e, app.clock.now_ms())) {
        return Ok(entry);
    }
    let entry = mint(app, grant, owner).await?;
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
                "token_type": entry.kind,
                "expires_at": entry.expires_at,
                "grant_expires_at": expires,
                "parent": grant.request.parent,
            }),
        )
    })?;
    Ok(entry)
}

async fn mint(app: &App, grant: &Grant, owner: &str) -> CyResult<Entry> {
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
            let repos: Vec<String> = grant
                .request
                .repos
                .iter()
                .filter_map(|r| {
                    let (o, name) = r.split_once('/')?;
                    o.eq_ignore_ascii_case(owner).then(|| name.to_owned())
                })
                .collect();
            let capabilities: Vec<_> = grant
                .request
                .parsed()
                .into_iter()
                .filter(|c| c.provider() == "github" && c.account().eq_ignore_ascii_case(owner))
                .collect();
            let organization = capabilities.iter().any(|c| !c.resource().contains('/'));
            let repos = (!organization).then_some(repos.as_slice());
            let perms = permissions(&capabilities);
            let fiber = grant.fiber_id.clone().unwrap_or_default();
            let (token, expires_at) = github
                .mint_installation(&cause, &fiber, &installation, repos, &perms)
                .await?;
            Entry {
                token,
                expires_at,
                kind: Kind::Installation,
                username: "x-access-token".to_owned(),
            }
        }
    };
    host.stop().await;
    Ok(entry)
}
