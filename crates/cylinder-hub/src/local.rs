//! Starts the local box's own sync (`cy approvals sync`). The hub hands it nothing but the start:
//! `cy` fetches from the hub like any box.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;

const EVERY: Duration = Duration::from_mins(1);
const LIMIT: Duration = Duration::from_secs(30);

/// Runs the sync at once, whenever `wake` is notified and every minute, one at a time. A wake
/// during a run starts one more run after it.
pub async fn run(program: PathBuf, wake: Arc<Notify>) {
    let mut warned = false;
    loop {
        let result = sync(&program).await;
        if let Err(e) = &result
            && !warned
        {
            eprintln!("cy-hub: `{} approvals sync`: {e}", program.display());
        }
        warned = result.is_err();
        let _ = tokio::time::timeout(EVERY, wake.notified()).await;
    }
}

async fn sync(program: &Path) -> Result<(), String> {
    let run = tokio::process::Command::new(program)
        .args(["approvals", "sync"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status();
    match tokio::time::timeout(LIMIT, run).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(status.to_string()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("took too long and was stopped".to_owned()),
    }
}

/// The `cy` to run when none is named: the one next to this program, else the one on `PATH`.
#[must_use]
pub fn default_program() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("cy")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("cy"))
}
