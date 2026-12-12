//! What a command runs against: the state and config directories, the owner config, the clock,
//! the journal and the root store.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use cylinder_core::Journal;

use crate::clock::{Clock, SystemClock};
use crate::config::Config;
use crate::github::GithubConfig;
use crate::output::{CyError, CyResult};
use crate::presence::{Presence, SystemPresence};
use crate::privileged::client::{self, Client};
use crate::rootstore::RootStore;
use crate::state;

/// The context of one `cy` invocation.
pub struct App {
    /// The state directory.
    pub state_dir: PathBuf,
    /// The owner config.
    pub config: Config,
    /// The clock.
    pub clock: Arc<dyn Clock>,
    /// How the owner confirms owner-only actions in person on a Mac with the Keychain owner key.
    pub presence: Arc<dyn Presence>,
    journal: OnceLock<Arc<Journal>>,
    client: Option<Client>,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App")
            .field("state_dir", &self.state_dir)
            .field("config_dir", &self.config.dir)
            .finish_non_exhaustive()
    }
}

impl App {
    /// The context from the environment (`CYLINDER_STATE_DIR`, `CYLINDER_CONFIG_DIR`, XDG).
    ///
    /// # Errors
    ///
    /// No state or config directory can be found, or the config is invalid.
    pub fn from_env() -> CyResult<Self> {
        let state_dir = state::state_dir().ok_or_else(|| {
            CyError::new("state.no_dir", "cannot find the state directory")
                .hint("set CYLINDER_STATE_DIR or HOME")
        })?;
        // Without a config directory every setting is its default.
        let config_dir = state::config_dir().unwrap_or_else(|| state_dir.join("config"));
        Self::new(&state_dir, &config_dir, Arc::new(SystemClock))
    }

    /// The context of `cy-priv`: the fixed roots and nothing from the environment.
    ///
    /// # Errors
    ///
    /// The config is invalid.
    pub fn privileged(roots: &crate::privileged::Roots, clock: Arc<dyn Clock>) -> CyResult<Self> {
        Self::new(&roots.state, &roots.config, clock)
    }

    /// Whether this is `cy-priv`'s context.
    #[must_use]
    pub fn is_privileged(&self) -> bool {
        crate::privileged::active().is_some_and(|r| r.state == self.state_dir)
    }

    /// A context with explicit directories and clock.
    ///
    /// # Errors
    ///
    /// The config is invalid.
    pub fn new(state_dir: &Path, config_dir: &Path, clock: Arc<dyn Clock>) -> CyResult<Self> {
        Ok(Self {
            state_dir: std::path::absolute(state_dir).unwrap_or_else(|_| state_dir.to_path_buf()),
            config: Config::load(config_dir)?,
            clock,
            presence: Arc::new(SystemPresence),
            journal: OnceLock::new(),
            client: None,
        })
    }

    /// The same context with another presence check (tests put a fixed answer here).
    #[must_use]
    pub fn with_presence(mut self, presence: Arc<dyn Presence>) -> Self {
        self.presence = presence;
        self
    }

    /// The context of `cy` on a privileged box: the config from `/etc/cylinder`, the state only
    /// through `cy-priv` ([`App::journal`] refuses).
    ///
    /// # Errors
    ///
    /// The config is invalid.
    pub fn for_client(client: Client) -> CyResult<Self> {
        let mut app = Self::new(
            &client.roots.state,
            &client.roots.config,
            Arc::new(SystemClock),
        )?;
        let command = app.config.privileged.command();
        app.client = Some(client.with_command(command));
        Ok(app)
    }

    /// The client when this `cy` runs on a privileged box.
    #[must_use]
    pub fn client(&self) -> Option<&Client> {
        self.client.as_ref()
    }

    /// The journal, creating the state directory and database if needed.
    ///
    /// # Errors
    ///
    /// The database cannot be opened.
    pub fn journal(&self) -> CyResult<Arc<Journal>> {
        if self.client.is_some() {
            return Err(client::unsupported("this command"));
        }
        if let Some(j) = self.journal.get() {
            return Ok(j.clone());
        }
        let j = state::open_with(&self.state_dir, &self.workspace_root())
            .map_err(|e| CyError::new("state.open", e))?;
        Ok(self.journal.get_or_init(|| j).clone())
    }

    /// The journal if the state directory already has a database.
    ///
    /// # Errors
    ///
    /// The database cannot be opened.
    pub fn existing_journal(&self) -> CyResult<Option<Arc<Journal>>> {
        if self.client.is_some() {
            return Err(client::unsupported("this command"));
        }
        if self.journal.get().is_some() || state::exists(&self.state_dir) {
            self.journal().map(Some)
        } else {
            Ok(None)
        }
    }

    /// The root store.
    #[must_use]
    pub fn rootstore(&self) -> RootStore {
        RootStore::new(&self.state_dir)
    }

    /// The `github-app` plugin's config.
    ///
    /// # Errors
    ///
    /// An invalid section, located.
    pub fn github_config(&self) -> CyResult<GithubConfig> {
        self.config.plugin_config("github-app")
    }

    /// This box's name: `box` in the owner config, else the box the stored App was set up for.
    ///
    /// # Errors
    ///
    /// Neither is known.
    pub fn box_name(&self) -> CyResult<String> {
        if let Some(name) = &self.config.box_name {
            return Ok(name.clone());
        }
        self.rootstore().app()?.map(|a| a.box_name).ok_or_else(|| {
            CyError::new("config.no_box", "this box has no name").hint(
                "set `box = \"<name>\"` in cylinder.toml or run `cy github import --box <name>`",
            )
        })
    }

    /// The run-lock directory of a grant.
    #[must_use]
    pub fn run_dir(&self, grant: &str) -> PathBuf {
        if let Some(client) = &self.client {
            return client.roots.run.join(grant);
        }
        state::run_root(&self.state_dir).join(grant)
    }

    /// The token-cache directory of a grant.
    #[must_use]
    pub fn token_dir(&self, grant: &str) -> PathBuf {
        self.state_dir.join("tokens").join(grant)
    }

    /// Where workspaces live: `[workspace] root`, else the platform default; under `cy-priv`
    /// always the fixed root.
    #[must_use]
    pub fn workspace_root(&self) -> PathBuf {
        if let Some(roots) = crate::privileged::active() {
            return roots.workspaces.clone();
        }
        if let Some(client) = &self.client {
            return client.roots.workspaces.clone();
        }
        self.config
            .workspace
            .root
            .clone()
            .unwrap_or_else(|| state::workspace_root(&self.state_dir))
    }

    /// The workspace directory of a grant.
    #[must_use]
    pub fn workspace_dir(&self, grant: &str) -> PathBuf {
        self.workspace_root().join(grant)
    }
}
