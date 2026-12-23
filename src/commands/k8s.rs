//! `cy k8s manifest|import|check|kubeconfig` and `cy ssh-keys generate|register`.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use cylinder_core::Cause;
use serde_json::json;

use crate::app::App;
use crate::grant::{DecidedBy, approve, requester_from_env};
use crate::host::Host;
use crate::k8s::{self, Cluster, K8sError};
use crate::kernel::prompt::{Prompt, one_line};
use crate::kernel::{Approval, Decision, Requester, Verdict};
use crate::output::{CyError, CyResult, EXIT_USAGE, Outcome, Report};
use crate::plugins::guards::{self, Note};
use crate::plugins::native::K8sConfig;
use crate::sshkeys::{self, BoxName, SshError};

/// The plugin names the k8s and ssh-keys commands are attributed to in audit.
const K8S: &str = "k8s";
const SSH_KEYS: &str = "ssh-keys";

fn k8s_error(e: K8sError) -> CyError {
    match e {
        K8sError::Usage(m) => CyError::new("k8s.usage", m).exit(EXIT_USAGE),
        K8sError::Refused(m) => CyError::new("k8s.refused", m),
        K8sError::Failed(m) => CyError::new("k8s.failed", m),
    }
}

fn ssh_error(e: SshError) -> CyError {
    match e {
        SshError::Usage(m) => CyError::new("ssh_keys.usage", m).exit(EXIT_USAGE),
        SshError::Failed(m) => CyError::new("ssh_keys.failed", m),
    }
}

/// Boots the host with the existing journal, if any, and fails on a config error.
async fn boot(app: &App) -> CyResult<Host> {
    let host = Host::boot(app, app.existing_journal()?).await?;
    if let Err(e) = &host.plugins {
        let e = CyError::new("config.invalid", e.to_string());
        host.stop().await;
        return Err(e);
    }
    Ok(host)
}

fn write_namespaces(text: &mut String, indent: &str, namespaces: &[k8s::NamespaceReview]) {
    for n in namespaces {
        let mint = match n.mintable.as_slice() {
            [] => String::new(),
            [only] if only == k8s::VIEWER => ", can mint view tokens".to_owned(),
            names => format!(", can mint tokens for {}", names.join(", ")),
        };
        let shape = if n.extra.is_empty() && !n.incomplete {
            "nothing else"
        } else {
            "MORE THAN ALLOWED"
        };
        let _ = writeln!(text, "{indent}{}: {shape}{mint}", n.namespace);
        for e in &n.extra {
            let _ = writeln!(text, "{indent}  extra: {e}");
        }
        if n.incomplete {
            let _ = writeln!(text, "{indent}  incomplete review");
        }
    }
}

fn write_review(text: &mut String, review: &k8s::Review) {
    write_namespaces(text, "  ", &review.namespaces);
    for r in &review.roles {
        let status = match r.status.as_str() {
            "verified" => "verified",
            "not-set-up" => "not set up (the minter cannot mint it; apply `cy k8s manifest`)",
            _ => "MORE THAN DECLARED",
        };
        let _ = writeln!(
            text,
            "  role {} (namespace {}): {status}",
            r.role, r.namespace
        );
        write_namespaces(text, "    ", &r.namespaces);
    }
}

/// A capability that is not `auto`: pending (exit 3) with the approval prompt, or denied (exit 4).
/// `notes` is what the guards of installed plugins did to it.
fn pending(decision: &Decision, notes: &[Note], hint: &str) -> Report {
    let denied = decision.verdict == Verdict::Deny;
    let prompt =
        (!denied).then(|| Prompt::new(std::slice::from_ref(decision), None, None).guarded(notes));
    let status = if denied { "denied" } else { "pending" };
    let name = decision.capability.as_deref().unwrap_or("(invalid)");
    let mut text = format!("{status}: {name} is {}\n", decision.verdict);
    if let Some(r) = &decision.reason {
        let _ = writeln!(text, "reason: {r}");
    }
    if let Some(p) = &prompt {
        text.push_str(&p.text());
        let _ = writeln!(text, "hint: {hint}");
    }
    let mut json = json!({
        "status": status,
        "capability": decision.capability,
        "verdict": decision.verdict,
        "reason": decision.reason,
        "prompt": prompt,
        "hint": (!denied).then_some(hint),
    });
    if !notes.is_empty() {
        json["guards"] = json!(notes);
    }
    if let Some(note) = guards::refusal(notes) {
        // As in the result of a grant.
        json["code"] = json!(note.code());
        json["plugin"] = json!(note.plugin);
        json["reason"] = json!(note.reason);
        json["error"] = json!(decision.reason);
    }
    Report::with(
        if denied {
            Outcome::Denied
        } else {
            Outcome::Pending
        },
        json,
        text,
    )
}

fn to_json(value: &impl serde::Serialize) -> CyResult<serde_json::Value> {
    serde_json::to_value(value).map_err(CyError::internal)
}

/// What `cy k8s` does.
#[derive(Debug)]
pub enum K8sAction {
    /// Print the RBAC objects.
    Manifest {
        /// The namespace for the service accounts.
        namespace: String,
    },
    /// Verify and store a minter kubeconfig read from stdin.
    Import {
        /// The namespace the minter lives in.
        namespace: String,
    },
    /// Re-check the stored minter.
    Check,
    /// Mint a view or role kubeconfig.
    Kubeconfig {
        /// The file to write.
        out: std::path::PathBuf,
        /// A declared role; `None` or `view` for view.
        role: Option<String>,
        /// The token lifetime in seconds.
        duration_secs: Option<u32>,
    },
}

/// Runs `cy k8s <action> <cluster>`.
///
/// # Errors
///
/// A bad cluster name or input, a config error, or a minter that is missing or can do more than
/// mint view tokens.
pub async fn k8s(app: &App, cluster: &str, action: K8sAction) -> CyResult<Report> {
    let cluster = Cluster::parse(cluster).map_err(k8s_error)?;
    if let K8sAction::Manifest { namespace } = &action {
        let config: K8sConfig = app.config.plugin_config(K8S)?;
        let manifest = k8s::manifest(namespace, &config.roles).map_err(k8s_error)?;
        return Ok(Report::ok(json!({ "manifest": manifest }), manifest));
    }
    let host = boot(app).await?;
    let out = k8s_on(app, &host, &cluster, action).await;
    host.stop().await;
    out
}

async fn k8s_on(app: &App, host: &Host, cluster: &Cluster, action: K8sAction) -> CyResult<Report> {
    let kube = host.k8s().ok_or_else(|| {
        CyError::new("k8s.unavailable", "no plugin provides `k8s`")
            .hint("enable `k8s` or install a provider")
    })?;
    match action {
        K8sAction::Manifest { .. } => Err(CyError::internal("unreachable k8s action")),
        K8sAction::Import { namespace } => {
            let mut input = Vec::new();
            std::io::Read::read_to_end(&mut std::io::stdin(), &mut input)
                .map_err(CyError::internal)?;
            let journal = app.journal()?;
            let imported = kube
                .import(
                    journal.store(),
                    &Cause::new(K8S),
                    cluster,
                    &namespace,
                    &input,
                )
                .map_err(k8s_error)?;
            let mut text = format!(
                "imported minter for `{}` ({}, namespace {})\n",
                imported.cluster, imported.server, imported.namespace
            );
            write_review(&mut text, &imported.review);
            Ok(Report::ok(to_json(&imported)?, text))
        }
        K8sAction::Check => {
            let review = kube.check(cluster).map_err(k8s_error)?;
            let problem = review.problem();
            let mut text = format!("minter for `{}`:\n", cluster.as_str());
            write_review(&mut text, &review);
            match &problem {
                None => text.push_str("ok\n"),
                Some(p) => {
                    let _ = writeln!(text, "problem: {p}");
                }
            }
            Ok(Report::with(
                if problem.is_none() {
                    Outcome::Ok
                } else {
                    Outcome::Problems
                },
                json!({
                    "cluster": cluster.as_str(),
                    "ok": problem.is_none(),
                    "problem": problem,
                    "review": review,
                }),
                text,
            ))
        }
        K8sAction::Kubeconfig {
            out,
            role,
            duration_secs,
        } => {
            let role = role.as_deref().unwrap_or(k8s::VIEW);
            let capability = if role == k8s::VIEW {
                cluster.view_capability()
            } else {
                declared(&*kube, role)?;
                cluster.role_capability(role)
            };
            let owner = &app.config.owner;
            let decision = owner.kernel(requester_from_env().0).decide(&capability);
            kubeconfig(app, &*kube, cluster, role, decision, duration_secs, &out).await
        }
    }
}

/// Refuses a role the owner did not declare.
fn declared(kube: &dyn k8s::Kube, role: &str) -> CyResult<()> {
    let declared = kube.roles();
    if declared.contains_key(role) {
        return Ok(());
    }
    let known: Vec<&str> = declared.keys().map(String::as_str).collect();
    Err(CyError::new(
        "k8s.usage",
        format!(
            "no k8s role `{}` is declared",
            role.chars().take(80).collect::<String>()
        ),
    )
    .hint(if known.is_empty() {
        "declare roles under [plugins.k8s.config.roles.<name>] in cylinder.toml".to_owned()
    } else {
        format!("declared roles: view, {}", known.join(", "))
    })
    .exit(EXIT_USAGE))
}

/// Why a kubeconfig was not minted, and what to do: a job is told that it is one.
fn only_auto(kind: &str, decision: &Decision) -> String {
    let capability = decision.capability.as_deref().unwrap_or_default();
    match requester_from_env() {
        (Requester::Job, _) => format!(
            "refused because this call comes from inside a grant: run it outside `cy run`, or let \
             the owner add a rule for `{capability}` with `requester = \"job\"` to policy.toml"
        ),
        (Requester::Orchestrator, _) => format!(
            "{kind} kubeconfigs are minted directly only when policy makes them `auto` (an owner \
             rule for `{capability}` in policy.toml)"
        ),
    }
}

/// Mints a kubeconfig for `role` ([`k8s::VIEW`] or a declared one) when the rules make it `auto` and
/// no guard of an installed plugin objects. It goes out at once and without a grant, so this is the
/// only place to ask them.
async fn kubeconfig(
    app: &App,
    kube: &dyn k8s::Kube,
    cluster: &Cluster,
    role: &str,
    mut decision: Decision,
    mut duration_secs: Option<u32>,
    out: &Path,
) -> CyResult<Report> {
    let is_view = role == k8s::VIEW;
    let kind = if is_view { "view" } else { "role" };
    let mut notes = Vec::new();
    if decision.verdict == Verdict::Auto {
        let secs = kube.duration(duration_secs).map_err(k8s_error)?;
        let least = i64::from(k8s::MIN_DURATION_SECS) * 1000;
        let reviewed =
            guards::review_direct(app, &mut decision, i64::from(secs) * 1000, least).await?;
        if let Some(ms) = reviewed.max_ttl_ms {
            duration_secs = Some(u32::try_from(ms / 1000).map_err(CyError::internal)?);
        }
        notes = reviewed.notes;
        if decision.verdict != Verdict::Auto {
            refused_by_guard(app, cluster, role, &decision, &notes)?;
        }
    }
    if decision.verdict != Verdict::Auto {
        if !is_view && decision.verdict != Verdict::Deny {
            crate::approval::waiting(
                app,
                &format!("a kubeconfig with the role {role}"),
                decision.capability.as_deref(),
            );
        }
        let raised_by = notes.iter().find(|n| n.level == Some(decision.verdict));
        let hint = raised_by.map_or_else(
            || only_auto(kind, &decision),
            |n| {
                format!(
                    "{kind} kubeconfigs are minted directly only at `auto`, and plugin {} raised \
                     this one; the owner turns it off with `{}`",
                    n.plugin,
                    guards::turn_off(&n.plugin)
                )
            },
        );
        return Ok(pending(&decision, &notes, &hint));
    }
    let minted = if is_view {
        kube.mint_view(cluster, duration_secs, out)
    } else {
        kube.mint_role(cluster, role, duration_secs, out)
    }
    .map_err(k8s_error)?;
    let mut data = json!({ "namespace": minted.namespace, "expires": minted.expires });
    if !is_view {
        data["role"] = json!(minted.role);
    }
    let mut json = to_json(&minted)?;
    if !notes.is_empty() {
        data["guards"] = json!(notes);
        json["guards"] = json!(notes);
    }
    app.journal()?.store().write(|tx| {
        let action = if is_view {
            "k8s.view.mint"
        } else {
            "k8s.role.mint"
        };
        tx.audit(&Cause::new(K8S), action, &minted.cluster, &data)
    })?;
    let mut text = format!(
        "wrote {} (cluster {}",
        minted.path.display(),
        minted.cluster
    );
    if !is_view {
        let _ = write!(text, ", role {}", minted.role);
    }
    let _ = write!(
        text,
        ", namespace {}, expires {})",
        minted.namespace, minted.expires
    );
    for line in notes.iter().flat_map(Note::lines) {
        let _ = write!(text, "\n{line}");
    }
    Ok(Report::ok(json, text))
}

/// Records that guards kept a kubeconfig from being minted that the rules allow.
fn refused_by_guard(
    app: &App,
    cluster: &Cluster,
    role: &str,
    decision: &Decision,
    notes: &[Note],
) -> CyResult<()> {
    let action = if role == k8s::VIEW {
        "k8s.view.refused"
    } else {
        "k8s.role.refused"
    };
    let by =
        guards::refusal(notes).or_else(|| notes.iter().find(|n| n.level == Some(decision.verdict)));
    let said = decision.reason.clone().or_else(|| {
        let lines: Vec<String> = by?.lines();
        Some(lines.join("\n"))
    });
    app.journal()?.store().write(|tx| {
        tx.audit(
            &Cause::new(K8S),
            action,
            cluster.as_str(),
            &json!({
                "role": role,
                "capability": decision.capability,
                "verdict": decision.verdict,
                "requester": requester_from_env().0,
                "decided_by": DecidedBy::Plugin.as_str(),
                "plugin": by.map(|n| &n.plugin),
                "reason": said.as_deref().map(one_line),
                "guards": notes,
            }),
        )
    })?;
    Ok(())
}

/// Runs `cy ssh-keys generate` (`register == false`) or `cy ssh-keys register`.
///
/// # Errors
///
/// No box name, a bad box name, a config error, a wrong passphrase or a failed key or GitHub
/// operation.
pub async fn ssh_keys(app: &App, name: Option<String>, register: bool) -> CyResult<Report> {
    let host = boot(app).await?;
    let out = ssh_keys_on(app, &host, name, register);
    host.stop().await;
    out
}

fn ssh_keys_on(app: &App, host: &Host, name: Option<String>, register: bool) -> CyResult<Report> {
    let keys: Arc<dyn sshkeys::SshKeys> = host.ssh_keys().ok_or_else(|| {
        CyError::new("ssh_keys.unavailable", "no plugin provides `ssh-keys`")
            .hint("enable `ssh-keys` or install a provider")
    })?;
    let name = name
        .or_else(|| keys.default_box())
        .or_else(|| app.config.box_name.clone())
        .ok_or_else(|| {
            CyError::new("ssh_keys.usage", "this box has no name")
                .hint(
                    "name the box with `--box`, or set `box` in cylinder.toml or in \
                     `[plugins.ssh-keys.config]`",
                )
                .exit(EXIT_USAGE)
        })?;
    let name = BoxName::parse(&name).map_err(ssh_error)?;
    if !register {
        let infos = keys.generate(&name).map_err(ssh_error)?;
        let mut text = String::new();
        for k in &infos {
            let _ = writeln!(
                text,
                "{} key ({}): {}\n  {}\n  {}",
                k.purpose.as_str(),
                if k.created { "created" } else { "existing" },
                k.path.display(),
                k.fingerprint,
                k.public_key
            );
        }
        return Ok(Report::ok(
            json!({ "box": name.as_str(), "keys": infos }),
            text,
        ));
    }
    let mut decision = app
        .config
        .owner
        .kernel(requester_from_env().0)
        .decide(&name.register_capability());
    decision.verdict = sshkeys::register_verdict(decision.verdict);
    let passphrase_hint = "it needs the owner's passphrase at a terminal (`cy passphrase set` \
                           once, then `cy ssh-keys register` at a terminal)";
    let hint = |text: String| format!("registering keys on GitHub is `strong`: {text}");
    if decision.verdict != Verdict::Strong {
        return Ok(pending(&decision, &[], &hint(passphrase_hint.to_owned())));
    }
    let factor = match approve::owner_factor(
        app,
        &format!("register the SSH keys of box {} on GitHub", name.as_str()),
    )? {
        approve::OwnerAnswer::Factor(f) => f,
        answer => {
            crate::approval::waiting(
                app,
                &format!(
                    "registering the SSH keys of box {} on GitHub",
                    name.as_str()
                ),
                decision.capability.as_deref(),
            );
            return Ok(pending(&decision, &[], &hint(answer.hint(passphrase_hint))));
        }
    };
    let approval = Approval {
        factor: Some(factor),
        reason: None,
    };
    let journal = app.journal()?;
    let regs = keys
        .register(journal.store(), &Cause::new(SSH_KEYS), &name, &approval)
        .map_err(ssh_error)?;
    let mut text = String::new();
    for r in &regs {
        let _ = writeln!(
            text,
            "{} key: {} (GitHub id {}, {})",
            r.purpose.as_str(),
            r.status,
            r.github_id,
            r.fingerprint
        );
    }
    Ok(Report::ok(
        json!({ "box": name.as_str(), "registrations": regs }),
        text,
    ))
}
