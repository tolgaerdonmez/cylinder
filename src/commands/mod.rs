//! Commands that run inside a grant's workspace: the git credential helper, the git hooks, the
//! `gh` shim, `cy token` and `cy run`; the project policy commands (`cy policy`); and the
//! `cy k8s` and `cy ssh-keys` commands.

pub mod credential;
pub mod gh;
pub mod k8s;
pub mod policy;
pub mod run;

use cylinder_core::Journal;

use crate::app::App;
use crate::grant::{self, Grant};
use crate::output::CyResult;

/// Loads a grant and checks it is live now. Never runs garbage collection (hot path).
///
/// # Errors
///
/// The grant does not exist, is not active or has expired.
pub fn live_grant(app: &App, journal: &Journal, id: &str) -> CyResult<Grant> {
    let grant = grant::get(journal, id)?;
    grant::live(journal, &grant, app.clock.now_ms())?;
    Ok(grant)
}

/// `cy git-hook pre-push`: records the pushed refs for the grant's end audit.
///
/// # Errors
///
/// An inactive grant or a database error.
pub fn pre_push(app: &App, id: &str, input: &str) -> CyResult<usize> {
    let journal = app.journal()?;
    let grant = live_grant(app, &journal, id)?;
    grant::record_pushes(&journal, &grant, input, app.clock.now_ms())
}
