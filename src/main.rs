//! `cy`: the cylinder command-line interface.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use cylinder::state;
use cylinder_core::journal::{EffectRef, GcReport, JournalReport};
use cylinder_core::{Cause, Journal};

/// Scoped keys, secrets and permissions for AI agents.
#[derive(Debug, Parser)]
#[command(name = "cy", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Undo what crashed or expired: compensate stale intents, finish interrupted disposals and
    /// dispose expired grants.
    Gc {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Report journal and audit health, including open effects nothing can undo.
    Doctor {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
}

/// The plugin name `cy`'s own kernel commands are attributed to in audit.
const KERNEL: &str = "kernel";

fn main() -> ExitCode {
    let cli = Cli::parse();
    let Some(command) = cli.command else {
        return ExitCode::SUCCESS;
    };
    let Some(dir) = state::state_dir() else {
        eprintln!("error: cannot find the state directory; set CYLINDER_STATE_DIR or HOME");
        return ExitCode::FAILURE;
    };
    let result = match command {
        Command::Gc { json } => gc(&dir, json),
        Command::Doctor { json } => doctor(&dir, json),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn open(dir: &Path) -> Result<Option<std::sync::Arc<Journal>>, String> {
    if state::exists(dir) {
        state::open(dir).map(Some)
    } else {
        Ok(None)
    }
}

fn gc(dir: &Path, json: bool) -> Result<bool, String> {
    let report = match open(dir)? {
        None => GcReport::default(),
        Some(journal) => tokio::runtime::Builder::new_current_thread()
            .build()
            .map_err(|e| e.to_string())?
            .block_on(journal.gc(&Cause::new(KERNEL)))
            .map_err(|e| e.to_string())?,
    };
    let clean = report
        .fibers
        .iter()
        .all(|f| f.missing.is_empty() && f.failed == 0 && f.refused == 0);
    if json {
        let out = serde_json::json!({ "state_dir": dir, "clean": clean, "gc": report });
        println!("{out}");
    } else {
        println!(
            "gc: {} expired, {} resumed, {} recovered",
            report.expired, report.resumed, report.recovered
        );
        for f in &report.fibers {
            if !f.missing.is_empty() {
                println!(
                    "  {}: left open, no compensator for {}",
                    f.fiber,
                    f.missing.join(", ")
                );
            }
            if f.failed > 0 {
                println!(
                    "  {}: {} compensation(s) failed; run cy doctor",
                    f.fiber, f.failed
                );
            }
            if f.refused > 0 {
                println!("  {}: {} untrusted row(s) refused", f.fiber, f.refused);
            }
        }
    }
    Ok(clean)
}

fn print_refs(title: &str, refs: &[EffectRef]) {
    for r in refs {
        let detail = r
            .detail
            .as_deref()
            .map_or(String::new(), |d| format!(": {d}"));
        println!(
            "{title}: effect {} (kind {}, fiber {}, {}){detail}",
            r.id, r.kind, r.fiber, r.state
        );
    }
}

fn doctor(dir: &Path, json: bool) -> Result<bool, String> {
    let report = match open(dir)? {
        None => JournalReport {
            audit_records: Some(0),
            ..JournalReport::default()
        },
        Some(journal) => journal.report().map_err(|e| e.to_string())?,
    };
    let healthy = report.healthy();
    if json {
        let out = serde_json::json!({
            "state_dir": PathBuf::from(dir),
            "healthy": healthy,
            "journal": report,
        });
        println!("{out}");
        return Ok(healthy);
    }
    println!("state: {}", dir.display());
    let counts = |m: &std::collections::BTreeMap<String, usize>| {
        if m.is_empty() {
            "none".to_owned()
        } else {
            m.iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" ")
        }
    };
    println!("fibers: {}", counts(&report.fibers));
    println!("effects: {}", counts(&report.effects));
    match (&report.audit_break, report.audit_records) {
        (Some(b), _) => println!("audit: {b}"),
        (None, Some(n)) => println!("audit: {n} records, chain intact"),
        (None, None) => println!("audit: unknown"),
    }
    print_refs("missing compensator", &report.missing_compensators);
    print_refs("refused", &report.refused);
    print_refs("failed", &report.failed);
    println!("{}", if healthy { "ok" } else { "problems found" });
    Ok(healthy)
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }
}
