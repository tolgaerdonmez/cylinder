//! The core error type.

use std::fmt;

/// A boxed error returned by plugin code: listeners, disposers, `apply`, compensators.
pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// A service a pending plugin waits for, and the plugins known to provide it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MissingService {
    /// The service name.
    pub name: String,
    /// Plugins that declare they provide this service.
    pub candidates: Vec<String>,
}

impl fmt::Display for MissingService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.candidates.is_empty() {
            write!(f, "`{}` (no known provider)", self.name)
        } else {
            write!(
                f,
                "`{}` (provided by {})",
                self.name,
                self.candidates.join(", ")
            )
        }
    }
}

fn list(missing: &[MissingService]) -> String {
    missing
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Errors raised by the runtime, the configuration loader, the store and the journal.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A service name is already provided in the storage scope.
    #[error("service `{0}` is already provided in this scope")]
    AlreadyProvided(String),
    /// A provide guard refused a service registration.
    #[error("providing `{name}` from plugin `{plugin}` was refused: {reason}")]
    Refused {
        /// The service name.
        name: String,
        /// The plugin that tried to provide it.
        plugin: String,
        /// Why the guard refused.
        reason: String,
    },
    /// A plugin is still waiting for services.
    #[error("plugin `{plugin}` is waiting for {}", list(.missing))]
    Pending {
        /// The pending plugin.
        plugin: String,
        /// The services it waits for.
        missing: Vec<MissingService>,
    },
    /// A plugin failed to start.
    #[error("plugin `{plugin}` failed: {message}")]
    PluginFailed {
        /// The failed plugin.
        plugin: String,
        /// Its error.
        message: String,
    },
    /// A plugin has been disposed.
    #[error("plugin `{0}` is disposed")]
    Disposed(String),
    /// An awaited event listener failed.
    #[error("listener of `{event}` failed: {message}")]
    Listener {
        /// The event name.
        event: &'static str,
        /// The listener's error.
        message: String,
    },
    /// Configuration could not be loaded or validated.
    #[error(transparent)]
    Config(#[from] crate::config::ConfigError),
    /// The SQLite store failed.
    #[error("store: {0}")]
    Store(#[from] rusqlite::Error),
    /// A journal operation was refused or failed.
    #[error("journal: {0}")]
    Journal(String),
}

/// A shorthand for results with the core error.
pub type Result<T, E = Error> = std::result::Result<T, E>;
