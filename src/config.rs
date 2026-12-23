//! The owner configuration: `cylinder.toml` and `policy.toml` in the config directory.
//!
//! ```toml
//! box = "mac"                         # this box's name (one GitHub App per box)
//!
//! [identity]                          # who commits show as; defaults to git's global user
//! name = "Ada Lovelace"
//! email = "ada@example.com"
//! signing_key = "/home/ada/.ssh/id_ed25519_agent"   # ssh signing key for agent commits
//!
//! [grants]
//! idle_ttl = "24h"
//! max_ttl = "7d"
//! pending_ttl = "1h"
//! approved_ttl = "1h"
//! once_ttl = "1h"
//! hold = "6s"                         # how long a device's answer can be taken back; "0" is off
//!
//! [profiles.worker]
//! capabilities = ["github:{repo}#contents=write", "github:{repo}#pull-requests=write"]
//! harness = "claude"
//!
//! [profiles.deploy]                   # secret keys reach `cy run` as files, or as variables:
//! capabilities = ["secret:acme/ops/agent/age-key#read", "secret:acme/ops/agent/openai#read"]
//! secret_env = { OPENAI_API_KEY = "acme/ops/agent/openai" }
//!
//! [plugins.github-app.config]          # see `github::GithubConfig`
//! accounts = { ada = 1234 }
//! ```
//!
//! The kernel, plugin, project and label settings are read by [`Owner`] (see [`crate::policy`]).
//! Values are plain data; nothing is expanded or executed. Errors name the file and line.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::kernel::{KernelConfig, RuleSet};
use cylinder_core::{ConfigError, ConfigSet};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::clock::{DAY, HOUR, parse_duration};
use crate::output::CyError;
use crate::policy::Owner;
use crate::privileged::PrivConfig;

/// The owner config file name.
pub const CONFIG_FILE: &str = "cylinder.toml";
/// The owner policy file name.
pub const POLICY_FILE: &str = "policy.toml";
/// The default of `[grants] hold`: six seconds.
const HOLD: i64 = 6000;

/// Who commits made under a grant show as.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    /// The developer's name.
    pub name: Option<String>,
    /// The developer's email.
    pub email: Option<String>,
    /// The box's agent ssh signing key (absolute path).
    pub signing_key: Option<PathBuf>,
}

/// `[workspace]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceConfig {
    /// The stable path workspaces use to run `cy`.
    pub cy: Option<PathBuf>,
    /// Where workspaces are created (default: `$XDG_RUNTIME_DIR` on Linux, `$TMPDIR` on macOS).
    pub root: Option<PathBuf>,
}

/// `[grants]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantsConfig {
    /// Sliding idle lifetime (default `24h`).
    pub idle_ttl: Option<String>,
    /// Maximum lifetime the policy allows without escalation (default `7d`).
    pub max_ttl: Option<String>,
    /// How long a pending request can be approved (default `1h`).
    pub pending_ttl: Option<String>,
    /// How long an approved grant can be issued (default `1h`).
    pub approved_ttl: Option<String>,
    /// The longest life of a grant for one run (default `1h`).
    pub once_ttl: Option<String>,
    /// How long an approver device's answer is held before it counts, so that it can be taken back
    /// (default `6s`, at most `30s`, `0` for not at all).
    pub hold: Option<String>,
}

/// A grant profile: capability templates (`{repo}` expands to each requested repository).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Capability templates.
    pub capabilities: Vec<String>,
    /// The agent harness named in attribution, unless the request names one.
    pub harness: Option<String>,
    /// Overrides `[grants] idle_ttl`.
    pub idle_ttl: Option<String>,
    /// Overrides `[grants] max_ttl`.
    pub max_ttl: Option<String>,
    /// Granted secret keys `cy run` hands over as environment variables instead of files:
    /// variable name → `<owner>/<repo>/<file>/<key>` (see [`crate::delivery`]).
    #[serde(default)]
    pub secret_env: BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Top {
    #[serde(rename = "box")]
    box_name: Option<String>,
    #[serde(default)]
    identity: Identity,
    #[serde(default)]
    workspace: WorkspaceConfig,
    #[serde(default)]
    grants: GrantsConfig,
    #[serde(default)]
    profiles: BTreeMap<String, Profile>,
    #[serde(default)]
    kernel: Option<KernelConfig>,
    #[serde(default, rename = "priv")]
    privileged: PrivConfig,
    // Read by `Owner`.
    #[serde(default)]
    plugins: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    projects: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    label: Option<serde::de::IgnoredAny>,
    // Read by `crate::plugins::trust::OwnerConfig`.
    #[serde(default)]
    trust: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    sources: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    indexes: Option<serde::de::IgnoredAny>,
}

/// The loaded owner configuration.
#[derive(Debug)]
pub struct Config {
    /// The config directory.
    pub dir: PathBuf,
    set: ConfigSet,
    /// `box`.
    pub box_name: Option<String>,
    /// `[identity]`.
    pub identity: Identity,
    /// `[workspace]`.
    pub workspace: WorkspaceConfig,
    /// `[grants]`.
    pub grants: GrantsConfig,
    /// Owner profiles (built-in ones are added by [`Config::profile`]).
    pub profiles: BTreeMap<String, Profile>,
    /// `[kernel]`.
    pub kernel: KernelConfig,
    /// `[priv]`: the privileged interface on a Linux box.
    pub privileged: PrivConfig,
    /// The owner rule layer from `policy.toml`, with the `[[label]]` entries.
    pub policy: RuleSet,
    /// The kernel, plugin, project and label settings and the owner rules.
    pub owner: Owner,
}

fn located(e: &ConfigError) -> CyError {
    CyError::new("config.invalid", e.to_string())
        .hint("fix the file named in the message; cylinder never guesses around bad config")
}

fn builtin_profiles() -> BTreeMap<String, Profile> {
    let p = |caps: &[&str]| Profile {
        capabilities: caps.iter().map(|c| (*c).to_owned()).collect(),
        ..Profile::default()
    };
    BTreeMap::from([
        (
            "github-reader".to_owned(),
            p(&["github:{repo}#contents=read", "github:{repo}#metadata=read"]),
        ),
        (
            "github-worker".to_owned(),
            p(&[
                "github:{repo}#contents=write",
                "github:{repo}#pull-requests=write",
                "github:{repo}#issues=write",
                "github:{repo}#metadata=read",
            ]),
        ),
    ])
}

impl Config {
    /// Loads `cylinder.toml` and `policy.toml` from `dir`; missing files mean defaults.
    ///
    /// # Errors
    ///
    /// A syntax or validation error located by file and line.
    pub fn load(dir: &Path) -> Result<Self, CyError> {
        let file = dir.join(CONFIG_FILE);
        let set = ConfigSet::from_files(&[file.as_path()]).map_err(|e| located(&e))?;
        let top: Top = set.get("").map_err(|e| located(&e))?;
        let owner = Owner::load(Some(dir)).map_err(|e| located(&e))?;
        let _ = (
            top.plugins,
            top.projects,
            top.label,
            top.trust,
            top.sources,
            top.indexes,
        );
        let config = Self {
            dir: dir.to_path_buf(),
            set,
            box_name: top.box_name,
            identity: top.identity,
            workspace: top.workspace,
            grants: top.grants,
            profiles: top.profiles,
            kernel: top.kernel.unwrap_or_default(),
            privileged: top.privileged,
            policy: owner.rules.clone(),
            owner,
        };
        // How long an answer can be taken back is never guessed, whichever command runs.
        config.hold()?;
        Ok(config)
    }

    /// Whether `[plugins.<name>] enabled` is not `false`.
    ///
    /// # Errors
    ///
    /// A non-boolean `enabled`, located.
    pub fn plugin_enabled(&self, name: &str) -> Result<bool, CyError> {
        Ok(self
            .set
            .plugins()
            .map_err(|e| located(&e))?
            .into_iter()
            .find(|(n, _)| n == name)
            .is_none_or(|(_, enabled)| enabled))
    }

    /// The typed `[plugins.<name>.config]` section (defaults when absent).
    ///
    /// # Errors
    ///
    /// A validation error located by file and line.
    pub fn plugin_config<T: DeserializeOwned>(&self, name: &str) -> Result<T, CyError> {
        self.set
            .get(&format!("plugins.{name}.config"))
            .map_err(|e| located(&e))
    }

    /// A profile by name: the owner's, else a built-in one.
    #[must_use]
    pub fn profile(&self, name: &str) -> Option<Profile> {
        self.profiles
            .get(name)
            .cloned()
            .or_else(|| builtin_profiles().remove(name))
    }

    fn duration(value: Option<&String>, default: i64, key: &str) -> Result<i64, CyError> {
        value.map_or(Ok(default), |v| {
            parse_duration(v).map_err(|e| CyError::new("config.invalid", format!("{key}: {e}")))
        })
    }

    /// `[grants] idle_ttl` in milliseconds.
    ///
    /// # Errors
    ///
    /// An unparsable duration.
    pub fn idle_ttl(&self) -> Result<i64, CyError> {
        Self::duration(self.grants.idle_ttl.as_ref(), DAY, "grants.idle_ttl")
    }

    /// `[grants] max_ttl` in milliseconds.
    ///
    /// # Errors
    ///
    /// An unparsable duration.
    pub fn max_ttl(&self) -> Result<i64, CyError> {
        Self::duration(self.grants.max_ttl.as_ref(), 7 * DAY, "grants.max_ttl")
    }

    /// `[grants] pending_ttl` in milliseconds.
    ///
    /// # Errors
    ///
    /// An unparsable duration.
    pub fn pending_ttl(&self) -> Result<i64, CyError> {
        Self::duration(self.grants.pending_ttl.as_ref(), HOUR, "grants.pending_ttl")
    }

    /// `[grants] approved_ttl` in milliseconds.
    ///
    /// # Errors
    ///
    /// An unparsable duration.
    pub fn approved_ttl(&self) -> Result<i64, CyError> {
        Self::duration(
            self.grants.approved_ttl.as_ref(),
            HOUR,
            "grants.approved_ttl",
        )
    }

    /// `[grants] once_ttl` in milliseconds.
    ///
    /// # Errors
    ///
    /// An unparsable duration.
    pub fn once_ttl(&self) -> Result<i64, CyError> {
        Self::duration(self.grants.once_ttl.as_ref(), HOUR, "grants.once_ttl")
    }

    /// `[grants] hold` in milliseconds; 0 when answers count at once.
    ///
    /// # Errors
    ///
    /// An unparsable duration, or one that is not 0 or 1 to 30 seconds.
    pub fn hold(&self) -> Result<i64, CyError> {
        let value = self.grants.hold.as_deref().map(str::trim);
        if value.is_some_and(|v| matches!(v, "0" | "0s" | "0m" | "0h" | "0d")) {
            return Ok(0);
        }
        let hold = Self::duration(self.grants.hold.as_ref(), HOLD, "grants.hold")?;
        if cylinder_approval::HOLD_MS.contains(&hold) {
            Ok(hold)
        } else {
            Err(CyError::new(
                "config.invalid",
                "grants.hold: an answer is held for 1 to 30 seconds, or `0` for not at all",
            ))
        }
    }

    /// The developer identity: `[identity]`, else git's global `user.name`/`user.email` (never
    /// under `cy-priv`, which reads only its own config).
    ///
    /// # Errors
    ///
    /// When neither gives a name and an email.
    pub fn identity(&self) -> Result<(String, String), CyError> {
        let git = |key: &str| -> Option<String> {
            if crate::privileged::active().is_some() {
                return None;
            }
            let out = std::process::Command::new("git")
                .args(["config", "--global", "--get", key])
                .output()
                .ok()?;
            let value = String::from_utf8(out.stdout).ok()?.trim().to_owned();
            (out.status.success() && !value.is_empty()).then_some(value)
        };
        let name = self.identity.name.clone().or_else(|| git("user.name"));
        let email = self.identity.email.clone().or_else(|| git("user.email"));
        match (name, email) {
            (Some(name), Some(email)) => Ok((name, email)),
            _ => Err(CyError::new(
                "config.identity_missing",
                "no developer identity for agent commits",
            )
            .hint("set [identity] name and email in cylinder.toml, or git's global user.name and user.email")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_is_zero_or_one_to_thirty_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let hold = |value: Option<&str>| {
            let text = value.map_or_else(String::new, |v| format!("[grants]\nhold = \"{v}\"\n"));
            std::fs::write(dir.path().join(CONFIG_FILE), text).unwrap();
            Config::load(dir.path())?.hold()
        };
        for (value, ms) in [
            (None, 6000),
            (Some("0"), 0),
            (Some("0s"), 0),
            (Some("1s"), 1000),
            (Some("30s"), 30_000),
        ] {
            assert_eq!(hold(value).unwrap(), ms, "{value:?}");
        }
        for bad in ["31s", "45s", "1m", "6", "-1s", "off", ""] {
            let e = hold(Some(bad)).unwrap_err();
            assert_eq!(e.code, "config.invalid", "{bad}");
            assert!(e.message.contains("grants.hold"), "{e}");
        }
    }
}
