//! The secrets of other systems that the kinds of plugins need, each for one call.

use std::path::Path;
use std::sync::Arc;

use cylinder_plugin_host::SecretsFn;

use crate::output::CyError;

/// The code of a call that was not made because a secret the plugin needs is not there.
pub const MISSING: &str = "plugin.secret_missing";

/// Reads what a kind needs for one call.
#[must_use]
pub fn reader(_config: &Path, _state: &Path) -> SecretsFn {
    Arc::new(|_plugin, kind, names, _fiber| {
        Box::pin(async move {
            let names = names.join(", ");
            Err(format!("the kind `{kind}` needs {names}, and nothing is mapped to it").into())
        })
    })
}

/// The error of a call `by` a plugin that was not made for want of a secret.
#[must_use]
pub fn error(by: &str, why: &(dyn std::error::Error + Send + Sync)) -> CyError {
    CyError::new(MISSING, format!("the {by} was not asked: {why}"))
}
