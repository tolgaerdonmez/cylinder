//! Shared helpers for the plugin integration tests.

#![allow(
    dead_code,
    reason = "each test file that includes this module uses some of it"
)]

use std::path::Path;
use std::time::Duration;

use cylinder::plugins::Session;
use cylinder_plugin_host::{HostOptions, Installed};
use serde_json::Value;

#[allow(
    unused_imports,
    clippy::allow_attributes,
    reason = "each test file that includes this module uses some of them"
)]
pub use cylinder_plugin_conformance::{copy_tree, python_fixture, repo};

pub mod fixtures;

/// Takes the parts of a sample's manifest that `cy plugin add` refuses, because nothing calls them:
/// its providers and its listeners on the conformance suite's own events; and its guard, which would
/// be asked about every request.
pub fn only_called_parts(dir: &Path) {
    let file = dir.join("cylinder-plugin.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let mut keep = true;
    let mut out = String::new();
    for line in text.lines() {
        if line.starts_with('[') {
            keep = !["[[listen]]", "[providers.", "[guard]"]
                .iter()
                .any(|part| line.starts_with(part));
        }
        if keep {
            out.push_str(line);
            out.push('\n');
        }
    }
    std::fs::write(file, out).unwrap();
}

pub fn options(call_timeout: Duration) -> HostOptions {
    HostOptions {
        start_timeout: Duration::from_secs(20),
        call_timeout,
        shutdown_grace: Duration::from_secs(2),
        ..HostOptions::default()
    }
}

pub async fn session(state: &Path, plugins: Vec<Installed>, timeout: Duration) -> Session {
    let journal = cylinder::state::open(state).unwrap();
    Session::open(journal, plugins, options(timeout), None, None)
        .await
        .unwrap()
}

pub fn installed(dir: &Path) -> Installed {
    Installed::from_dir(dir).unwrap()
}

pub fn script(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

pub fn shared(s: &Session, prefix: &str) -> Vec<Value> {
    s.state
        .as_plugin("test")
        .list(prefix)
        .unwrap()
        .into_iter()
        .map(|e| e.value)
        .collect()
}
