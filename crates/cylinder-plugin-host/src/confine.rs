//! Plugins that judge requests or hand out access ([`crate::HostOptions::confined`]): an
//! environment without anything of the caller, a process group that is stopped as a whole, and a
//! limit on what they may write. It keeps a hanging or flooding plugin from costing more than its
//! time; it is no sandbox.

use rustix::process::{Pid, Signal, kill_process_group};
use tokio::process::{Child, Command};

/// The most a confined plugin may write to standard output, and to standard error.
pub const OUTPUT_LIMIT: u64 = 1024 * 1024;

/// Set in the environment of a confined plugin, so that the host's own programs can tell.
pub const INSIDE_VAR: &str = "CY_GUARD";

/// The variables of the caller a confined plugin gets. The caller may be a job, whose environment
/// holds its lease and secrets.
const PASSED: [&str; 8] = [
    "PATH", "HOME", "USER", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR", "TZ",
];

/// Gives `cmd` the environment of a confined plugin and a process group of its own.
pub(crate) fn confine(cmd: &mut Command) {
    cmd.env_clear().env(INSIDE_VAR, "1").process_group(0);
    for name in PASSED {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
}

/// The process group of a confined plugin. Dropping it stops every process in it, unless
/// [`Group::release`] was called.
#[derive(Debug)]
pub(crate) struct Group(Option<Pid>);

impl Group {
    /// The group [`confine`] gave `child`.
    pub(crate) fn of(child: &Child) -> Self {
        Self(
            child
                .id()
                .and_then(|id| i32::try_from(id).ok())
                .and_then(Pid::from_raw),
        )
    }

    /// Stops every process of the group now.
    pub(crate) fn kill(&mut self) {
        if let Some(pid) = self.0.take() {
            let _ = kill_process_group(pid, Signal::KILL);
        }
    }

    /// Leaves the group alone: its first process ended by itself.
    pub(crate) fn release(&mut self) {
        self.0 = None;
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.kill();
    }
}
