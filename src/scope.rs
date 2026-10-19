//! Project scopes: one runtime scope per project, holding the `project` service.
//!
//! Decisions for a project are made through its scope, so plugins running there read
//! `ctx.project()` for the project's name, commit and policy state. The `policy` service stays
//! shared with the root scope, so a policy provider the owner installed keeps applying.

use std::sync::Arc;

use cylinder_core::{Ctx, ScopeHandle, Service};

use crate::kernel::{Decision, Kernel, ProjectState};
use crate::policy::ProjectView;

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
