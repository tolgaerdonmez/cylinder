//! `cy policy status|check|accept` and the plugin, project and secrets sections of `cy doctor`.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use cylinder_core::{Cause, FiberState, Journal};
use serde::Serialize;
use serde_json::json;

use crate::app::App;
use crate::diff;
use crate::grant::{KERNEL, approve};
use crate::host::Host;
use crate::kernel::prompt::Prompt;
use crate::kernel::{Approval, Decision, ProjectState, Requester, Verdict};
use crate::output::{CyError, CyResult, Outcome, Report};
use crate::plugins::native::catalog;
use crate::policy::{Owner, ProjectView};
use crate::project::acceptance;
use crate::project::{MANIFEST_FILE, POLICY_FILE, ProjectId, ProjectInputs};
use crate::scope::Decider;
use crate::secret_cli::{self, DoctorSecrets};

fn policy_error(message: impl Into<String>) -> CyError {
    CyError::new("policy.error", message)
}

/// A project's policy state, as printed.
#[derive(Debug, Serialize)]
pub struct ProjectOut {
    name: String,
    state: ProjectState,
    commit: Option<String>,
    current_hash: Option<String>,
    accepted_hash: Option<String>,
    stale: Option<String>,
    problem: Option<String>,
}

impl ProjectOut {
    fn of(view: &ProjectView) -> Self {
        let current = view.current.as_ref().ok();
        Self {
            name: view.id.to_string(),
            state: view.state(),
            commit: current.map(|i| i.commit.clone()),
            current_hash: current.map(ProjectInputs::hash),
            accepted_hash: view.accepted.as_ref().map(|a| a.hash.clone()),
            stale: current.and_then(|i| i.stale.clone()),
            problem: view.problem().map(str::to_owned),
        }
    }

    fn write(&self, text: &mut String) {
        let commit = self.commit.as_deref().map_or(String::new(), |c| {
            format!(" (commit {})", &c[..c.len().min(12)])
        });
        let _ = writeln!(text, "  {}: {}{commit}", self.name, self.state);
        if let Some(stale) = &self.stale {
            let _ = writeln!(text, "    stale: {stale}");
        }
        if let Some(problem) = &self.problem {
            let _ = writeln!(text, "    problem: {problem}");
        }
    }
}

/// A plugin's state, as printed by `cy doctor`.
#[derive(Debug, Serialize)]
struct PluginOut {
    name: String,
    state: FiberState,
    waiting_for: Vec<cylinder_core::MissingService>,
    error: Option<String>,
}

/// The plugins and projects `cy doctor` reports, from the owner config without fetching.
#[derive(Debug)]
pub struct Extra {
    config_error: Option<String>,
    plugins: Vec<PluginOut>,
    projects: Vec<ProjectOut>,
    secrets: DoctorSecrets,
}

impl Extra {
    /// Whether the config is valid, no plugin failed or stopped, no project policy is
    /// malformed and this box's secrets identity (if any) is usable. A plugin waiting for a service (such as `github-app` before the box is set up)
    /// is reported without making the report unhealthy.
    #[must_use]
    pub fn healthy(&self) -> bool {
        self.config_error.is_none()
            && self
                .plugins
                .iter()
                .all(|p| matches!(p.state, FiberState::Active | FiberState::Pending))
            && self
                .projects
                .iter()
                .all(|p| p.state != ProjectState::Malformed)
            && self.secrets.identity_problem.is_none()
    }

    /// The JSON fields `cy doctor` adds.
    #[must_use]
    pub fn json(&self) -> serde_json::Value {
        json!({
            "config_error": self.config_error,
            "plugins": self.plugins,
            "projects": self.projects,
            "secrets": self.secrets,
        })
    }

    /// The text `cy doctor` adds.
    pub fn write(&self, text: &mut String) {
        if let Some(e) = &self.config_error {
            let _ = writeln!(text, "config: {e}");
        }
        text.push_str("plugins:\n");
        for p in &self.plugins {
            let _ = write!(
                text,
                "  {}: {}",
                p.name,
                format!("{:?}", p.state).to_lowercase()
            );
            if !p.waiting_for.is_empty() {
                let waits: Vec<String> = p.waiting_for.iter().map(ToString::to_string).collect();
                let _ = write!(text, ", waiting for {}", waits.join(", "));
            }
            if let Some(e) = &p.error {
                let _ = write!(text, ": {e}");
            }
            text.push('\n');
        }
        let _ = writeln!(
            text,
            "projects:{}",
            if self.projects.is_empty() {
                " none"
            } else {
                ""
            }
        );
        for p in &self.projects {
            p.write(text);
        }
        let s = &self.secrets;
        let _ = writeln!(text, "secrets:\n  sops: {}", s.sops);
        let _ = writeln!(
            text,
            "  owner key: {}",
            s.owner_key.as_deref().unwrap_or("not configured")
        );
        match (&s.recipient, &s.identity_problem) {
            (_, Some(problem)) => {
                let _ = writeln!(text, "  identity: {problem}");
            }
            (Some(r), None) => {
                let _ = writeln!(text, "  identity: {r}");
            }
            (None, None) => text.push_str("  identity: none (run `cy box identity`)\n"),
        }
    }
}

fn known_projects(owner: &Owner, journal: Option<&Journal>) -> CyResult<Vec<ProjectId>> {
    let mut ids: BTreeSet<ProjectId> = owner.projects.keys().cloned().collect();
    if let Some(journal) = journal {
        ids.extend(acceptance::list(journal.store()).map_err(CyError::internal)?);
    }
    Ok(ids.into_iter().collect())
}

/// The plugins of `host` and the projects of the owner config and the acceptance table, read
/// without fetching.
pub async fn doctor_extra(app: &App, host: &Host, journal: Option<&Journal>) -> Extra {
    let mut config_error = host.plugins.as_ref().err().map(ToString::to_string);
    let names = catalog().names();
    let plugins = host
        .runtime
        .diagnostics()
        .fibers
        .into_iter()
        .filter(|f| names.contains(&f.name.as_str()))
        .map(|f| PluginOut {
            name: f.name,
            state: f.state,
            waiting_for: f.missing,
            error: f.error,
        })
        .collect();
    let mut projects = Vec::new();
    match (
        host.project_source(),
        known_projects(&app.config.owner, journal),
    ) {
        (_, Err(e)) => config_error = Some(e.message),
        (None, Ok(ids)) if !ids.is_empty() => {
            config_error.get_or_insert_with(|| "no plugin provides `project-source`".to_owned());
        }
        (None, Ok(_)) => {}
        (Some(source), Ok(ids)) => {
            for id in ids {
                match ProjectView::resolve(&*source, journal.map(|j| j.store().as_ref()), &id, true)
                    .await
                {
                    Ok(view) => projects.push(ProjectOut::of(&view)),
                    Err(e) => config_error = Some(e),
                }
            }
        }
    }
    Extra {
        config_error,
        plugins,
        projects,
        secrets: secret_cli::doctor(&app.state_dir, Some(&app.config.owner)),
    }
}

/// Boots the host with the existing journal, if any, and fails on a config error.
async fn boot(app: &App) -> CyResult<(Host, Option<std::sync::Arc<Journal>>)> {
    let journal = app.existing_journal()?;
    let host = Host::boot(app, journal.clone()).await?;
    if let Err(e) = &host.plugins {
        let e = CyError::new("config.invalid", e.to_string());
        host.stop().await;
        return Err(e);
    }
    Ok((host, journal))
}

async fn view(
    host: &Host,
    journal: Option<&Journal>,
    id: &ProjectId,
    offline: bool,
) -> CyResult<ProjectView> {
    let source = host.project_source().ok_or_else(|| {
        policy_error("no plugin provides `project-source`")
            .hint("enable `project-git` or install a source")
    })?;
    ProjectView::resolve(&*source, journal.map(|j| j.store().as_ref()), id, offline)
        .await
        .map_err(CyError::internal)
}

/// `cy policy status`.
///
/// # Errors
///
/// A bad project name, a config error or an unreadable acceptance table.
pub async fn status(app: &App, projects: &[String], offline: bool) -> CyResult<Report> {
    let (host, journal) = boot(app).await?;
    let outs = async {
        let ids = if projects.is_empty() {
            known_projects(&app.config.owner, journal.as_deref())?
        } else {
            projects
                .iter()
                .map(|p| ProjectId::parse(p).map_err(policy_error))
                .collect::<CyResult<Vec<_>>>()?
        };
        let mut outs = Vec::new();
        for id in ids {
            outs.push(ProjectOut::of(
                &view(&host, journal.as_deref(), &id, offline).await?,
            ));
        }
        Ok::<_, CyError>(outs)
    }
    .await;
    host.stop().await;
    let outs = outs?;
    let mut text = String::new();
    if outs.is_empty() {
        text.push_str("projects: none\n");
    } else {
        text.push_str("projects:\n");
        for p in &outs {
            p.write(&mut text);
            let _ = writeln!(
                text,
                "    current: {}\n    accepted: {}",
                p.current_hash.as_deref().unwrap_or("-"),
                p.accepted_hash.as_deref().unwrap_or("none")
            );
        }
    }
    Ok(Report::ok(
        serde_json::to_value(&outs).map_err(CyError::internal)?,
        text,
    ))
}

/// One decision, as printed.
#[derive(Debug, Serialize)]
struct DecisionOut {
    input: String,
    capability: Option<String>,
    verdict: Verdict,
    floor: Option<Verdict>,
    labels: Vec<String>,
    reason: Option<String>,
}

#[derive(Debug, Serialize)]
struct CheckOut {
    project: Option<ProjectOut>,
    decisions: Vec<DecisionOut>,
    prompt: Option<Prompt>,
}

/// `cy policy check`: decides capabilities as `cy grant` would, for `role` (default: whoever runs
/// it), without granting anything.
///
/// # Errors
///
/// A bad project name, a config error or an unreadable acceptance table.
pub async fn check(
    app: &App,
    capabilities: &[String],
    project: Option<&str>,
    reason: Option<&str>,
    role: Option<Requester>,
) -> CyResult<Report> {
    let (host, journal) = boot(app).await?;
    let decided = async {
        let role = role.unwrap_or_else(|| crate::grant::requester_from_env().0);
        let named = project
            .map(|name| ProjectId::parse(name).map_err(policy_error))
            .transpose()?;
        let mut decider = Decider::new(&host, &app.config.owner, role, &[], capabilities).await?;
        let view = match &named {
            Some(id) => {
                let view = view(&host, journal.as_deref(), id, false).await?;
                decider.add(&view)?;
                Some(view)
            }
            None => None,
        };
        let mut decisions: Vec<Decision> = Vec::new();
        for c in capabilities {
            decisions.push(decider.decide(c).await);
        }
        Ok::<_, CyError>((decisions, view))
    }
    .await;
    host.stop().await;
    let (decisions, view) = decided?;
    let needs_approval = decisions
        .iter()
        .any(|d| matches!(d.verdict, Verdict::Word | Verdict::Strong));
    let prompt = needs_approval.then(|| {
        Prompt::new(
            &decisions,
            view.as_ref().map(|v| (v.id.as_str(), v.state())),
            reason,
        )
    });
    let out = CheckOut {
        project: view.as_ref().map(ProjectOut::of),
        decisions: capabilities
            .iter()
            .zip(&decisions)
            .map(|(input, d)| DecisionOut {
                input: input.clone(),
                capability: d.capability.clone(),
                verdict: d.verdict,
                floor: d.floor,
                labels: d.labels.clone(),
                reason: d.reason.clone(),
            })
            .collect(),
        prompt,
    };
    let mut text = String::new();
    if let Some(p) = &out.project {
        text.push_str("project:\n");
        p.write(&mut text);
    }
    for d in &out.decisions {
        let name = d.capability.as_deref().unwrap_or("(invalid)");
        let _ = write!(text, "{:<6}  {name}", d.verdict.to_string());
        if !d.labels.is_empty() {
            let _ = write!(text, "  [{}]", d.labels.join(", "));
        }
        if let Some(r) = &d.reason {
            let _ = write!(text, ": {r}");
        }
        text.push('\n');
    }
    if let Some(prompt) = &out.prompt {
        text.push('\n');
        text.push_str(&prompt.text());
    }
    Ok(Report::ok(
        serde_json::to_value(&out).map_err(CyError::internal)?,
        text,
    ))
}

#[derive(Debug, Serialize)]
struct AcceptOut {
    project: String,
    commit: String,
    hash: String,
    accepted_hash: Option<String>,
    status: &'static str,
    diff: Vec<String>,
    hint: Option<String>,
}

fn file_diff(name: &str, old: Option<&str>, new: Option<&str>) -> Vec<String> {
    if old == new {
        return Vec::new();
    }
    let mut out = vec![format!("{name}:")];
    out.extend(diff::lines(old.unwrap_or(""), new.unwrap_or("")));
    out
}

/// `cy policy accept`: accepts the current default-branch content of a project's policy files.
/// Accepting is `strong`: it needs an owner factor (the owner's presence at a macOS prompt on a
/// Mac with the Keychain owner key, else the passphrase at a terminal), and stays pending (exit 3)
/// when nobody can give one here.
///
/// # Errors
///
/// A bad project name, unusable or possibly stale content, a config error, a wrong passphrase or
/// a declined prompt.
pub async fn accept(app: &App, project: &str) -> CyResult<Report> {
    let id = ProjectId::parse(project).map_err(policy_error)?;
    let (host, journal) = boot(app).await?;
    let view = view(&host, journal.as_deref(), &id, false).await;
    host.stop().await;
    let view = view?;
    let current = view.current.clone().map_err(policy_error)?;
    if let Some(problem) = view.problem() {
        return Err(policy_error(format!("refusing to accept: {problem}")));
    }
    if let Some(stale) = &current.stale {
        return Err(policy_error(format!(
            "refusing to accept possibly stale content: {stale}"
        )));
    }
    let accepted = view.accepted.as_ref();
    let mut diff = file_diff(
        POLICY_FILE,
        accepted.and_then(|a| a.policy.as_deref()),
        current.policy.as_deref(),
    );
    diff.extend(file_diff(
        MANIFEST_FILE,
        accepted.and_then(|a| a.manifest.as_deref()),
        current.manifest.as_deref(),
    ));
    let mut out = AcceptOut {
        project: id.to_string(),
        commit: current.commit.clone(),
        hash: current.hash(),
        accepted_hash: accepted.map(|a| a.hash.clone()),
        status: "pending",
        diff,
        hint: None,
    };
    let outcome = if view.state() == ProjectState::Accepted {
        out.status = "already-accepted";
        Outcome::Ok
    } else {
        let reason = format!(
            "accept the policy of {id} at commit {}",
            current.commit.chars().take(12).collect::<String>()
        );
        match approve::owner_factor(app, &reason)? {
            approve::OwnerAnswer::Factor(factor) => {
                let approval = Approval {
                    factor: Some(factor),
                    reason: None,
                };
                acceptance::accept(
                    app.journal()?.store(),
                    &Cause::new(KERNEL),
                    &id,
                    &current,
                    &approval,
                )
                .map_err(CyError::internal)?;
                out.status = "accepted";
                Outcome::Ok
            }
            answer => {
                crate::approval::waiting(app, &format!("accepting the policy of {id}"), None);
                out.hint = Some(format!(
                    "accepting a project policy is `strong`: {}",
                    answer.hint(
                        "it needs the owner's passphrase at a terminal (`cy passphrase set` \
                         once, then `cy policy accept` at a terminal)"
                    )
                ));
                Outcome::Pending
            }
        }
    };
    let mut text = format!(
        "project: {} (commit {})\ncontent: {}\naccepted: {}\n",
        out.project,
        out.commit,
        out.hash,
        out.accepted_hash.as_deref().unwrap_or("none")
    );
    for line in &out.diff {
        let _ = writeln!(text, "{line}");
    }
    match out.status {
        "already-accepted" => text.push_str("already accepted\n"),
        "accepted" => text.push_str(
            "accepted: this content is what the project's policy is measured against from now on; \
             it can only make verdicts stricter\n",
        ),
        _ => {
            let _ = writeln!(text, "pending: {}", out.hint.as_deref().unwrap_or_default());
        }
    }
    Ok(Report::with(
        outcome,
        serde_json::to_value(&out).map_err(CyError::internal)?,
        text,
    ))
}
