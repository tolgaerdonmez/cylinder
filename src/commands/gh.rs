//! The `gh` shim (W-3, H-10) and `cy token` (C-6).
//!
//! `bin/gh` in a workspace execs `cy gh-shim --grant <id> -- <args>`, which resolves the owner the
//! call is for, takes that owner's token from the shared cache, and runs the real `gh` with it in
//! `GH_TOKEN` (which overrides any keyring login). After a successful `gh pr create` or
//! `gh pr edit` it names the agent on the pull request.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::app::App;
use crate::cache;
use crate::grant::{self, State, Targets};
use crate::output::{self, CyError, CyResult};
use crate::redact::{self, Secret};

/// The repository a `gh` invocation targets, if it names one.
#[must_use]
pub fn repo_from_args(args: &[String]) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "-R" || arg == "--repo" {
            return iter.next().and_then(|v| normalize(v));
        }
        if let Some(v) = arg.strip_prefix("--repo=") {
            return normalize(v);
        }
    }
    let path = api_path(args)?.trim_start_matches('/');
    let rest = path.strip_prefix("repos/")?;
    let mut parts = rest.split(['/', '?']);
    let (o, r) = (parts.next()?, parts.next()?);
    normalize(&format!("{o}/{r}"))
}

/// Find the API endpoint, skipping options whose values can precede it.
fn api_path(args: &[String]) -> Option<&str> {
    if args.first()?.as_str() != "api" {
        return None;
    }
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if matches!(
            arg.as_str(),
            "-X" | "--method"
                | "--hostname"
                | "-H"
                | "--header"
                | "-f"
                | "--raw-field"
                | "-F"
                | "--field"
                | "--input"
                | "-q"
                | "--jq"
                | "-t"
                | "--template"
                | "--cache"
        ) {
            iter.next()?;
        } else if !arg.starts_with('-') {
            return Some(arg);
        }
    }
    None
}

fn org_from_args(args: &[String]) -> Option<&str> {
    let path = api_path(args)?.trim_start_matches('/');
    let owner = path.strip_prefix("orgs/")?.split(['/', '?']).next()?;
    (!owner.is_empty()).then_some(owner)
}

fn normalize(value: &str) -> Option<String> {
    let v = value.trim_end_matches('/').trim_end_matches(".git");
    let v = v
        .split_once("://")
        .map_or(v, |(_, rest)| rest.split_once('/').map_or(rest, |(_, p)| p));
    let parts: Vec<&str> = v.split('/').filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        [o, r] | [_, o, r] => Some(format!("{o}/{r}")),
        _ => None,
    }
}

/// The repository of the current directory's `origin` remote.
#[must_use]
pub fn repo_from_cwd() -> Option<String> {
    let out = Command::new("git")
        .args(["remote", "get-url", "origin"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let url = String::from_utf8(out.stdout).ok()?;
    let url = url.trim();
    let path = url
        .split_once("://")
        .map(|(_, rest)| rest.split_once('/').map_or("", |(_, p)| p))
        .or_else(|| url.split_once(':').map(|(_, p)| p))?;
    normalize(path)
}

/// The owner a shim call is for.
///
/// # Errors
///
/// `shim.owner_not_granted`, `shim.repo_not_granted` or `shim.ambiguous`.
pub fn resolve_owner(
    id: &str,
    targets: Targets<'_>,
    args: &[String],
    cwd_repo: Option<String>,
) -> CyResult<String> {
    let owners = targets.owners();
    if let Some(org) = org_from_args(args) {
        return owners
            .into_iter()
            .find(|o| o.eq_ignore_ascii_case(org))
            .ok_or_else(|| {
                CyError::new(
                    "shim.owner_not_granted",
                    format!("grant `{id}` does not cover organization `{org}`"),
                )
                .hint("request a grant for that organization")
            });
    }
    let repo = repo_from_args(args).or(cwd_repo);
    if let Some(repo) = repo {
        if !targets.covers(&repo) {
            return Err(CyError::new(
                "shim.repo_not_granted",
                format!("grant `{id}` does not cover {repo}"),
            )
            .hint("request a grant for that repository"));
        }
        return Ok(repo.split('/').next().unwrap_or_default().to_owned());
    }
    match owners.len() {
        1 => Ok(owners.into_iter().next().unwrap_or_default()),
        _ => Err(CyError::new(
            "shim.ambiguous",
            format!(
                "cannot tell which account this gh call is for; grant `{id}` covers {}",
                owners.into_iter().collect::<Vec<_>>().join(", ")
            ),
        )
        .hint("pass -R owner/repo, target gh api orgs/<org>/..., or run it inside the repository")),
    }
}

/// The real `gh`: the first on `PATH` that is not a workspace shim.
#[must_use]
pub fn real_gh(app: &App) -> Option<PathBuf> {
    let root = app.workspace_root();
    let root = std::fs::canonicalize(&root).unwrap_or(root);
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|d| d.join("gh"))
        .find(|c| {
            c.is_file()
                && std::fs::canonicalize(c).is_ok_and(|r| !r.starts_with(&root))
                && !c.starts_with(&root)
        })
}

fn pr_url(text: &str) -> Option<(String, u64)> {
    text.split_whitespace().rev().find_map(|word| {
        let (_, rest) = word.split_once("://")?;
        let parts: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
        match parts.as_slice() {
            [_, o, r, "pull", n] => Some((format!("{o}/{r}"), n.parse().ok()?)),
            _ => None,
        }
    })
}

fn edit_target(args: &[String], gh: &Path, token: &str) -> Option<(String, u64)> {
    let positional: Vec<&String> = args
        .iter()
        .skip(2)
        .filter(|a| !a.starts_with('-'))
        .collect();
    if let Some(first) = positional.first() {
        if let Some(found) = pr_url(first) {
            return Some(found);
        }
        if let Ok(n) = first.parse::<u64>() {
            let repo = repo_from_args(args).or_else(repo_from_cwd)?;
            return Some((repo, n));
        }
    }
    let out = Command::new(gh)
        .args(["pr", "view", "--json", "url", "-q", ".url"])
        .env("GH_TOKEN", token)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    pr_url(&String::from_utf8_lossy(&out.stdout))
}

/// What the shim knows of its grant: the job, its harness and box, and the token for the call's
/// account.
struct Job {
    subject: String,
    harness: String,
    box_name: String,
    token: Secret,
}

async fn job(app: &App, grant_id: &str, args: &[String]) -> CyResult<Job> {
    let cwd_repo = repo_from_cwd();
    // The account and repository the call names, if any: the job may have an extension there.
    let org = org_from_args(args);
    let repo = org
        .is_none()
        .then(|| repo_from_args(args).or_else(|| cwd_repo.clone()))
        .flatten();
    let named = org.or_else(|| repo.as_deref()?.split('/').next());
    if let Some(client) = app.client() {
        let shown = client.show(grant_id)?;
        if shown.state != State::Active {
            return Err(CyError::new(
                "grant.inactive",
                format!("grant `{grant_id}` is not active"),
            ));
        }
        let own = || resolve_owner(grant_id, shown.targets(), args, cwd_repo.clone());
        let minted = match named {
            // `cy-priv` knows the extensions; when nothing covers the call, say so as always.
            Some(owner) => {
                client
                    .mint(grant_id, owner, repo.as_deref())
                    .map_err(|e| match e.code {
                        "priv.not_covered" | "priv.bad_request" => own().err().unwrap_or(e),
                        _ => e,
                    })?
            }
            None => client.mint(grant_id, &own()?, None)?,
        };
        return Ok(Job {
            subject: shown.subject,
            harness: shown.harness,
            box_name: shown.box_name,
            token: minted.token,
        });
    }
    let journal = app.journal()?;
    let grant = super::live_grant(app, &journal, grant_id)?;
    let serving = match named {
        None => grant.clone(),
        Some(owner) => {
            let now = app.clock.now_ms();
            grant::covering(&journal, &grant, owner, repo.as_deref(), now)?
        }
    };
    let owner = resolve_owner(&serving.id, serving.request.targets(), args, cwd_repo)?;
    let entry = cache::token(app, &journal, &serving, &owner, repo.as_deref()).await?;
    Ok(Job {
        subject: grant.subject,
        harness: grant.request.harness,
        box_name: grant.request.box_name,
        token: entry.token,
    })
}

/// Runs the shim; returns the exit code of the real `gh`.
///
/// # Errors
///
/// An inactive grant, an ungranted or ambiguous target, no real `gh`, or a failure naming the
/// agent on the pull request.
pub async fn shim(app: &App, grant_id: &str, args: &[String]) -> CyResult<u8> {
    redact::disable_core_dumps();
    let Job {
        subject,
        harness,
        box_name,
        token,
    } = job(app, grant_id, args).await?;
    let gh = real_gh(app).ok_or_else(|| {
        CyError::new("shim.no_gh", "no real `gh` on PATH").hint("install the GitHub CLI")
    })?;
    let attribute = matches!(
        (
            args.first().map(String::as_str),
            args.get(1).map(String::as_str)
        ),
        (Some("pr"), Some("create" | "edit"))
    );
    let mut cmd = Command::new(&gh);
    cmd.args(args)
        .env("GH_TOKEN", token.expose())
        .env_remove("GITHUB_TOKEN")
        .env("GH_PROMPT_DISABLED", "1");
    if !attribute {
        let status = cmd
            .status()
            .map_err(|e| CyError::new("shim.exec", e.to_string()))?;
        return Ok(exit_code(status));
    }
    let mut child = cmd
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| CyError::new("shim.exec", e.to_string()))?;
    let mut captured = String::new();
    if let Some(stdout) = child.stdout.take() {
        let mut out = std::io::stdout().lock();
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = writeln!(out, "{}", redact::scrub(&line));
            captured.push_str(&line);
            captured.push('\n');
        }
    }
    let status = child
        .wait()
        .map_err(|e| CyError::new("shim.exec", e.to_string()))?;
    if !status.success() {
        return Ok(exit_code(status));
    }
    let target = if args.get(1).map(String::as_str) == Some("create") {
        pr_url(&captured)
    } else {
        edit_target(args, &gh, token.expose())
    };
    let Some((repo, number)) = target else {
        return Err(CyError::new(
            "shim.pr_unknown",
            "gh succeeded but cylinder could not tell which pull request to name the agent on",
        ));
    };
    let cfg = app.github_config()?;
    let api = crate::github::api::Api::new(&cfg.api_url, &cfg.web_url);
    let agent = format!("{subject} ({harness}, {box_name})");
    crate::github::attribute_pr(
        &api,
        &token,
        &repo,
        number,
        &format!("Agent: {agent}"),
        &format!("agent:{subject}"),
    )
    .await?;
    output::errln(&format!("cy: named agent {agent} on {repo}#{number}"));
    Ok(0)
}

fn exit_code(status: std::process::ExitStatus) -> u8 {
    use std::os::unix::process::ExitStatusExt as _;
    status
        .code()
        .map(|c| u8::try_from(c).unwrap_or(1))
        .or_else(|| status.signal().map(|s| u8::try_from(128 + s).unwrap_or(1)))
        .unwrap_or(1)
}

/// `cy token`: answers only with `--for-shim` when the parent process is a workspace `gh` shim.
///
/// # Errors
///
/// `token.refused` otherwise, or the grant is not live.
pub async fn token(app: &App, grant_id: &str, owner: &str, for_shim: bool) -> CyResult<()> {
    redact::disable_core_dumps();
    let refused = || {
        CyError::new(
            "token.refused",
            "`cy token` only answers a workspace gh shim",
        )
        .hint("git and gh get tokens through the workspace; nothing else needs one")
    };
    if !for_shim {
        return Err(refused());
    }
    let parent = std::os::unix::process::parent_id();
    let out = Command::new("ps")
        .args(["-o", "command=", "-p", &parent.to_string()])
        .output()
        .map_err(|_| refused())?;
    let command = String::from_utf8_lossy(&out.stdout);
    let shim = app.workspace_dir(grant_id).join("bin").join("gh");
    if !command.contains(&shim.display().to_string()) {
        return Err(refused());
    }
    if let Some(client) = app.client() {
        let minted = client.mint(grant_id, owner, None).map_err(|_| refused())?;
        output::secret_out(&format!("{}\n", minted.token.expose()));
        return Ok(());
    }
    let journal = app.journal()?;
    let grant = super::live_grant(app, &journal, grant_id)?;
    let serving = grant::covering(&journal, &grant, owner, None, app.clock.now_ms())?;
    if !serving
        .request
        .owners()
        .iter()
        .any(|o| o.eq_ignore_ascii_case(owner))
    {
        return Err(refused());
    }
    let entry = cache::token(app, &journal, &serving, owner, None).await?;
    output::secret_out(&format!("{}\n", entry.token.expose()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{org_from_args, repo_from_args};

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn organization_api_paths_skip_option_values() {
        for values in [
            vec!["api", "orgs/Acme/actions/runner-groups"],
            vec![
                "api",
                "-X",
                "POST",
                "/orgs/Acme/actions/runners/registration-token",
            ],
            vec![
                "api",
                "--method",
                "GET",
                "--header",
                "Accept: application/json",
                "orgs/Acme/actions/runner-groups",
            ],
            vec![
                "api",
                "--method=GET",
                "--paginate",
                "orgs/Acme/actions/runner-groups?per_page=100",
            ],
            vec!["api", "orgs/Acme/actions/runner-groups", "-X", "GET"],
        ] {
            assert_eq!(org_from_args(&args(&values)), Some("Acme"), "{values:?}");
        }
        for values in [
            vec!["api", "repos/acme/app"],
            vec!["api", "orgs/"],
            vec!["pr", "list"],
            vec!["api", "-X"],
        ] {
            assert_eq!(org_from_args(&args(&values)), None, "{values:?}");
        }
    }

    #[test]
    fn repository_api_paths_skip_method_values() {
        assert_eq!(
            repo_from_args(&args(&["api", "-X", "GET", "repos/acme/app/issues"])),
            Some("acme/app".to_owned())
        );
        assert_eq!(
            repo_from_args(&args(&["pr", "list", "-R", "acme/app"])),
            Some("acme/app".to_owned())
        );
    }
}
