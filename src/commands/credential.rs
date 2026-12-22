//! `cy git-credential <get|store|erase> --grant <id>`: the workspace's git credential helper
//! (H-4, L-3).
//!
//! It answers only for the configured GitHub host and only for repositories the grant covers,
//! picks the token by the path's owner, never prompts and never runs garbage collection.

use std::collections::BTreeMap;
use std::io::Read as _;

use crate::app::App;
use crate::cache;
use crate::output::{self, CyError, CyResult};

/// Parses git's `key=value` credential description.
#[must_use]
pub fn parse(input: &str) -> BTreeMap<String, String> {
    input
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

/// The `owner/name` of a credential path such as `acme/app.git`.
#[must_use]
pub fn repo_of(path: &str) -> Option<String> {
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if parts.next().is_some() || owner.is_empty() || name.is_empty() {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

/// Runs the helper. `Ok(false)` means it answered nothing (git moves on and, with prompts off,
/// fails fast).
///
/// # Errors
///
/// The grant is not live; git then fails the request without prompting.
pub async fn run(app: &App, op: &str, grant_id: &str) -> CyResult<bool> {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(CyError::internal)?;
    if op != "get" {
        // `store` and `erase`: cylinder's cache is the only store.
        return Ok(false);
    }
    let fields = parse(&input);
    let cfg = app.github_config()?;
    let protocol = fields.get("protocol").map_or("", String::as_str);
    let host = fields.get("host").map_or("", String::as_str);
    if format!("{protocol}://{host}") != cfg.git_url() {
        return Ok(false);
    }
    let Some(repo) = fields.get("path").and_then(|p| repo_of(p)) else {
        return Ok(false);
    };
    let owner = repo.split('/').next().unwrap_or_default();
    if let Some(client) = app.client() {
        // A privileged box: `cy-priv` checks the lease, the grant and the repository.
        let minted = client.mint(grant_id, owner, Some(&repo))?;
        output::secret_out(&format!(
            "username={}\npassword={}\n",
            minted.username,
            minted.token.expose()
        ));
        return Ok(true);
    }
    let journal = app.journal()?;
    let grant = super::live_grant(app, &journal, grant_id)?;
    let now = app.clock.now_ms();
    let serving = crate::grant::covering(&journal, &grant, owner, Some(&repo), now)?;
    if !serving.request.covers(&repo) {
        output::errln(&format!(
            "cy: grant {grant_id} does not cover {repo}; no credentials given"
        ));
        return Ok(false);
    }
    let entry = cache::token(app, &journal, &serving, owner, Some(&repo)).await?;
    output::secret_out(&format!(
        "username={}\npassword={}\n",
        entry.username,
        entry.token.expose()
    ));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_paths() {
        assert_eq!(repo_of("acme/app.git").as_deref(), Some("acme/app"));
        assert_eq!(repo_of("acme/app").as_deref(), Some("acme/app"));
        assert_eq!(repo_of("acme"), None);
        assert_eq!(repo_of("acme/app/extra"), None);
    }
}
