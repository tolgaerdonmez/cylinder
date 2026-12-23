//! Shared helpers for the plugin integration tests.

#![allow(dead_code)]

use std::path::Path;
use std::time::Duration;

use cylinder::kernel::{Capability, Kernel, KernelConfig, Layers, Rule, RuleSet, Verdict};
use cylinder::plugins::Session;
use cylinder::plugins::providers::IssueRequest;
use cylinder_core::Cause;
use cylinder_plugin_host::{HostOptions, Installed};
use serde_json::{Value, json};

#[allow(unused_imports)]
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

pub fn kernel(owner: Vec<(&str, Verdict)>) -> Kernel {
    let rules = owner
        .into_iter()
        .map(|(capability, verdict)| Rule::new(capability, verdict))
        .collect();
    Kernel::new(
        KernelConfig::default(),
        Layers {
            builtin: RuleSet::default(),
            owner: RuleSet::of(rules),
            project: None,
        },
    )
}

pub async fn session(state: &Path, plugins: Vec<Installed>, timeout: Duration) -> Session {
    let journal = cylinder::state::open(state).unwrap();
    Session::open(journal, plugins, options(timeout), None)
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

/// A minimal grant: decide every capability, issue each through `providers`, roll back on
/// failure (V2's `cy grant` does the same through the same registry).
pub async fn grant(s: &Session, k: &Kernel, caps: &[&str]) -> Result<(String, Vec<Value>), String> {
    let cause = Cause::new("kernel");
    let fiber = s
        .journal
        .open_fiber(&cause, "grant", &json!({ "name": "g" }), None)
        .unwrap();
    let record = s.journal.fiber(&fiber).unwrap();
    let mut leases = Vec::new();
    for cap in caps {
        let decision = k.decide(cap);
        let capability = Capability::parse(cap).unwrap();
        let provider = s.providers.get(capability.provider());
        let issued = match (decision.verdict, provider) {
            (Verdict::Auto, Some((_, provider))) => {
                provider
                    .issue(IssueRequest {
                        capability,
                        fiber: record.clone(),
                    })
                    .await
            }
            (verdict, provider) => {
                Err(format!("{cap}: {verdict}, provider {:?}", provider.map(|p| p.0)).into())
            }
        };
        match issued {
            Ok(lease) => leases.push(lease),
            Err(e) => {
                let report = s.journal.dispose_fiber(&cause, &fiber).await.unwrap();
                assert!(
                    report.complete,
                    "{report:?} {:?} {:?}",
                    s.journal.report().unwrap().failed,
                    s.host.logs()
                );
                return Err(e.to_string());
            }
        }
    }
    Ok((fiber, leases))
}

pub async fn end(s: &Session, fiber: &str) {
    let report = s
        .journal
        .dispose_fiber(&Cause::new("kernel"), fiber)
        .await
        .unwrap();
    assert!(report.complete, "{report:?}");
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
