//! Project scopes: one runtime scope per project, holding the `project` service.
//!
//! Decisions for a project are made through its scope, so plugins running there read
//! `ctx.project()` for the project's name, commit and policy state. The `policy` service stays
//! shared with the root scope, so a policy provider the owner installed keeps applying.

use std::collections::BTreeSet;
use std::sync::Arc;

use cylinder_core::{Ctx, ScopeHandle, Service};

use crate::host::Host;
use crate::kernel::{Capability, Decision, Kernel, ProjectState, Requester};
use crate::output::{CyError, CyResult};
use crate::policy::{Owner, ProjectView};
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

    /// Decides `capability` for the project, inside its scope.
    pub async fn decide(&self, capability: &str) -> Decision {
        self.kernel.decide(&self.ctx(), capability).await
    }
}

/// How one request is decided: by the owner's rules for whoever asks, tightened by the own policy
/// of every project it touches. `cy grant` and `cy policy check` both decide through this.
#[derive(Debug)]
pub struct Decider {
    ctx: Ctx,
    kernel: Kernel,
    projects: Vec<ProjectScope>,
    /// Projects the owner listed whose policy could never be read, with the reason.
    pub unread: Vec<String>,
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
    /// # Errors
    ///
    /// The accepted policies cannot be read or a project scope cannot be opened.
    pub async fn new(
        host: &Host,
        owner: &Owner,
        role: Requester,
        repos: &[String],
        capabilities: &[String],
    ) -> CyResult<Self> {
        let mut decider = Self {
            ctx: host.ctx(),
            kernel: owner.kernel(role),
            projects: Vec::new(),
            unread: Vec::new(),
        };
        let ids: BTreeSet<ProjectId> = repos
            .iter()
            .filter_map(|r| ProjectId::parse(r).ok())
            .chain(capabilities.iter().filter_map(|c| project_of(c)))
            .collect();
        let journal = host.journal().ok();
        let store = journal.as_ref().map(|j| j.store().as_ref());
        let source = host.project_source();
        for id in ids {
            let accepted = match store {
                Some(store) => acceptance::load(store, &id)
                    .map_err(CyError::internal)?
                    .is_some(),
                None => false,
            };
            let Some(source) = &source else {
                if accepted {
                    return Err(CyError::new(
                        "policy.error",
                        format!(
                            "{id} has an accepted policy, but no plugin provides `project-source`"
                        ),
                    ));
                }
                continue;
            };
            let known = accepted || source.known(&id);
            if !known && !owner.projects.contains_key(&id) {
                continue;
            }
            let view = ProjectView::resolve(&**source, store, &id, false)
                .await
                .map_err(CyError::internal)?;
            match &view.current {
                Err(e) if !known && !source.known(&id) => {
                    decider.unread.push(format!("{id}: {e}"));
                }
                _ => decider.add(&view)?,
            }
        }
        Ok(decider)
    }

    /// Lets the policy of `view` tighten every decision from now on.
    ///
    /// # Errors
    ///
    /// The project scope cannot be opened.
    pub fn add(&mut self, view: &ProjectView) -> CyResult<()> {
        self.projects
            .push(ProjectScope::open(&self.ctx, &self.kernel, view).map_err(CyError::internal)?);
        Ok(())
    }

    /// Decides `capability`: the strictest of the answer without any project and each project's.
    pub async fn decide(&self, capability: &str) -> Decision {
        let mut decision = self.kernel.decide(&self.ctx, capability).await;
        for project in &self.projects {
            decision = decision.stricter(project.decide(capability).await);
        }
        decision
    }
}
