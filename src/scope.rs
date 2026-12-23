//! Project scopes: one runtime scope per project, holding the `project` service.
//!
//! Decisions for a project are made through its scope: `ctx.project()` there has the project's
//! name, commit and policy state.

use std::collections::BTreeSet;
use std::sync::Arc;

use cylinder_core::{Ctx, ScopeHandle, Service};
use cylinder_plugin_sdk::protocol::GuardReviewParams;

use crate::app::App;
use crate::host::Host;
use crate::kernel::{Capability, Decision, Kernel, ProjectState, Requester, Verdict};
use crate::output::{CyError, CyResult};
use crate::plugins::guards::{self, Guards, Reviewed};
use crate::plugins::kinds::{self, Kinds, Offered};
use crate::policy::ProjectView;
use crate::project::{ProjectId, acceptance};

/// What plugins in a project scope learn about the project.
pub trait Project: Send + Sync {
    /// `owner/repo`.
    fn name(&self) -> &str;
    /// The resolved default-branch commit, if it could be resolved.
    fn commit(&self) -> Option<&str>;
    /// The project's policy state.
    fn state(&self) -> ProjectState;
}

cylinder_core::service!(pub dyn Project => "project", ProjectExt::project);

struct Info {
    name: String,
    commit: Option<String>,
    state: ProjectState,
}

impl Project for Info {
    fn name(&self) -> &str {
        &self.name
    }

    fn commit(&self) -> Option<&str> {
        self.commit.as_deref()
    }

    fn state(&self) -> ProjectState {
        self.state
    }
}

/// An open project scope and the kernel deciding for that project.
#[derive(Debug, Clone)]
pub struct ProjectScope {
    /// The scope; disposing it tears down everything loaded in it.
    pub scope: ScopeHandle,
    /// The kernel with the project's layer.
    pub kernel: Kernel,
}

impl ProjectScope {
    /// Opens `project <owner/repo>` under `ctx`, isolating and providing `project`.
    ///
    /// # Errors
    ///
    /// The `project` service cannot be provided in the new scope.
    pub fn open(ctx: &Ctx, kernel: &Kernel, view: &ProjectView) -> cylinder_core::Result<Self> {
        let scope = ctx.scope(&format!("project {}", view.id), &[<dyn Project>::NAME]);
        let info = Info {
            name: view.id.as_str().to_owned(),
            commit: view.current.as_ref().ok().map(|i| i.commit.clone()),
            state: view.state(),
        };
        scope
            .ctx()
            .provide(&<dyn Project>::key(), Arc::new(info) as Arc<dyn Project>)?;
        Ok(Self {
            scope,
            kernel: kernel.clone().with_project(view.layer.clone()),
        })
    }

    /// The scope's context.
    #[must_use]
    pub fn ctx(&self) -> Ctx {
        self.scope.ctx()
    }

    /// Decides `capability` for the project.
    #[must_use]
    pub fn decide(&self, capability: &str) -> Decision {
        self.kernel.decide(capability)
    }
}

/// How one request is decided: by the owner's rules for whoever asks, tightened by the own policy
/// of every project it touches, tightened by what the manifest of a plugin says about its own kinds,
/// tightened by the guards of installed plugins. `cy grant` and `cy policy check` both decide through
/// this.
#[derive(Debug)]
pub struct Decider {
    kernel: Kernel,
    guards: Guards,
    kinds: Kinds,
    projects: Vec<ProjectScope>,
    /// Projects the owner listed whose policy could never be read, with the reason.
    pub unread: Vec<String>,
    views: Vec<ProjectView>,
}

/// The project a capability belongs to, when its resource starts with `owner/repo`.
fn project_of(capability: &str) -> Option<ProjectId> {
    let capability = Capability::parse(capability).ok()?;
    let mut parts = capability.resource().split('/');
    ProjectId::parse(&format!("{}/{}", parts.next()?, parts.next()?)).ok()
}

impl Decider {
    /// The decider for `role` asking for `capabilities` on `repos`.
    ///
    /// Only projects with something to know are read: those in the owner's `[projects]`, with an
    /// accepted policy, or whose default branch was read before. An ordinary repository is not
    /// asked, so its grants need no network for this. The default branch is fetched, else the last
    /// fetched commit counts. An unusable policy denies, except for a project that was only
    /// listed and never read: nothing says it has one (see [`Decider::unread`]).
    ///
    /// `named` is a project the caller asks about: it is read and counts in any case.
    ///
    /// # Errors
    ///
    /// The pinned plugins or accepted policies cannot be read, a project scope cannot be opened, or nothing provides
    /// `project-source` for a project that needs it.
    pub async fn new(
        app: &App,
        host: &Host,
        role: Requester,
        repos: &[String],
        capabilities: &[String],
        named: Option<&ProjectId>,
    ) -> CyResult<Self> {
        let owner = &app.config.owner;
        let mut decider = Self {
            kernel: owner.kernel(role),
            guards: Guards::of(app)?,
            kinds: Kinds::behind(app, capabilities)?,
            projects: Vec::new(),
            unread: Vec::new(),
            views: Vec::new(),
        };
        let ids: BTreeSet<ProjectId> = named
            .cloned()
            .into_iter()
            .chain(repos.iter().filter_map(|r| ProjectId::parse(r).ok()))
            .chain(capabilities.iter().filter_map(|c| project_of(c)))
            .collect();
        let journal = host.journal().ok();
        let store = journal.as_ref().map(|j| j.store().as_ref());
        let source = host.project_source();
        let mut read = Vec::new();
        for id in &ids {
            let accepted = match store {
                Some(store) => acceptance::load(store, id)
                    .map_err(CyError::internal)?
                    .is_some(),
                None => false,
            };
            let needed = accepted || named == Some(id);
            let Some(source) = &source else {
                if needed {
                    return Err(CyError::new(
                        "policy.error",
                        format!(
                            "no plugin provides `project-source`, which the policy of {id} needs"
                        ),
                    )
                    .hint("enable `project-git` or install a source"));
                }
                continue;
            };
            let needed = needed || source.known(id);
            if needed || owner.projects.contains_key(id) {
                read.push(async move {
                    let view = ProjectView::resolve(&**source, store, id, false).await;
                    // Another process may have read it meanwhile.
                    (needed || source.known(id), view)
                });
            }
        }
        for (needed, view) in futures::future::join_all(read).await {
            let view = view.map_err(CyError::internal)?;
            match &view.current {
                Err(e) if !needed => decider.unread.push(format!("{}: {e}", view.id)),
                _ => {
                    let scope = ProjectScope::open(&host.ctx(), &decider.kernel, &view)
                        .map_err(CyError::internal)?;
                    decider.projects.push(scope);
                    decider.views.push(view);
                }
            }
        }
        Ok(decider)
    }

    /// What was read of the project `id`, when it counts.
    #[must_use]
    pub fn view(&self, id: &ProjectId) -> Option<&ProjectView> {
        self.views.iter().find(|v| v.id == *id)
    }

    /// Decides `capability`: the strictest of the answer without any project, each project's, and the
    /// lowest level a plugin declares for its own kind. What nobody stands behind is denied.
    #[must_use]
    pub fn decide(&self, capability: &str) -> Decision {
        let mut decision = self.kernel.decide(capability);
        for project in &self.projects {
            decision = decision.stricter(project.decide(capability));
        }
        let parsed = decision
            .capability
            .as_ref()
            .and_then(|c| Capability::parse(c).ok());
        match parsed.map(|c| self.kinds.offered(&c)) {
            Some(Ok(Some(offered))) => {
                decision.verdict = decision
                    .verdict
                    .stricter(offered.lowest.unwrap_or(Verdict::Auto));
                decision.plugin = Some(offered);
            }
            Some(Err(e)) => {
                decision.verdict = Verdict::Deny;
                decision.reason.get_or_insert(e.message);
            }
            _ => {}
        }
        decision
    }

    /// What plugins offer of `capabilities`, each once, when somebody stands behind all of them.
    ///
    /// # Errors
    ///
    /// `grant.no_provider` or `grant.unknown_access` for the first that nobody gives.
    pub fn offered(&self, capabilities: &[String]) -> CyResult<Vec<Offered>> {
        let mut out: Vec<Offered> = Vec::new();
        // One that cannot be parsed is denied by the rules, with the reason.
        for c in capabilities
            .iter()
            .filter_map(|c| Capability::parse(c).ok())
        {
            if let Some(offered) = self.kinds.offered(&c)?
                && !out.contains(&offered)
            {
                out.push(offered);
            }
        }
        Ok(out)
    }

    /// Asks every guard once about `request` with the capabilities as [`Decider::decide`] left them,
    /// and makes `decisions` as strict as the strictest answer. What the manifests of plugins raised
    /// stands in the notes too. Call it after the last capability is
    /// decided and before anything is stored or shown.
    ///
    /// # Errors
    ///
    /// The state of this box cannot be opened. A guard's failure is no error: it denies.
    pub async fn review(
        &self,
        app: &App,
        request: GuardReviewParams,
        decisions: &mut [Decision],
    ) -> CyResult<Reviewed> {
        let mut notes = kinds::raised(decisions);
        let mut reviewed = guards::review(app, &self.guards, request, decisions).await?;
        notes.append(&mut reviewed.notes);
        reviewed.notes = notes;
        Ok(reviewed)
    }
}
