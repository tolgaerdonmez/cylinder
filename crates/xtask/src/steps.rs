//! The other programs `cargo xtask check` runs, side by side.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// One program with its arguments.
pub struct Step {
    pub name: &'static str,
    pub program: &'static str,
    pub args: Vec<String>,
    /// Where it runs, when not in the repository root.
    pub dir: Option<PathBuf>,
}

impl Step {
    pub fn new(name: &'static str, program: &'static str, args: &[&str]) -> Self {
        Self {
            name,
            program,
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            dir: None,
        }
    }
}

/// How a step ended.
pub struct Done {
    pub name: &'static str,
    /// What to show when it failed.
    pub problem: Option<String>,
    pub time: Duration,
}

/// Runs `git` in `root`; its output, or none when it fails.
pub fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A `PATH` with `tools` on it: the caller's when all are there, else one from the flake's
/// nixpkgs. Nothing is installed.
///
/// # Errors
///
/// A tool is missing and nix cannot provide it.
pub fn tool_path(root: &Path, tools: &[&str]) -> Result<String, String> {
    let path = std::env::var("PATH").unwrap_or_default();
    let has = |tool: &&&str| std::env::split_paths(&path).any(|d| d.join(tool).is_file());
    let missing: Vec<&str> = tools.iter().filter(|t| !has(t)).copied().collect();
    if missing.is_empty() {
        return Ok(path);
    }
    let names = missing.join(", ");
    let out = Command::new("nix")
        .args([
            "--extra-experimental-features",
            "nix-command flakes",
            "shell",
            "--inputs-from",
            ".",
        ])
        .args(missing.iter().map(|t| format!("nixpkgs#{t}")))
        .args(["-c", "sh", "-c", "printf %s \"$PATH\""])
        .current_dir(root)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{names}: not on PATH, and nix does not run: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr).into_owned();
        return Err(format!(
            "{names}: not on PATH, and nix cannot provide them:\n{why}"
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn run(root: &Path, path: &str, step: &Step) -> Option<String> {
    let out = Command::new(step.program)
        .args(&step.args)
        .env("PATH", path)
        .current_dir(step.dir.as_deref().unwrap_or(root))
        .stdin(Stdio::null())
        .output();
    match out {
        Ok(out) if out.status.success() => None,
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            Some(text)
        }
        Err(e) => Some(format!("cannot run {}: {e}", step.program)),
    }
}

/// Runs `steps` side by side and hands each result to `report` as it ends.
pub fn run_all(root: &Path, path: &str, steps: &[Step], mut report: impl FnMut(Done)) {
    let (send, results) = mpsc::channel();
    std::thread::scope(|scope| {
        for step in steps {
            let send = send.clone();
            scope.spawn(move || {
                let started = Instant::now();
                let problem = run(root, path, step);
                // The receiver lives until every step has ended.
                let _ = send.send(Done {
                    name: step.name,
                    problem,
                    time: started.elapsed(),
                });
            });
        }
        drop(send);
        for done in results {
            report(done);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failing_program_shows_its_output() {
        let steps = [
            Step::new("good", "sh", &["-c", "echo fine"]),
            Step::new("bad", "sh", &["-c", "echo broken >&2; exit 3"]),
            Step::new("missing", "no-such-program", &[]),
        ];
        let mut done = Vec::new();
        let path = std::env::var("PATH").unwrap();
        run_all(Path::new("."), &path, &steps, |d| {
            done.push((d.name, d.problem));
        });
        done.sort();
        assert_eq!(done[0], ("bad", Some("broken\n".to_owned())));
        assert_eq!(done[1], ("good", None));
        assert!(
            done[2]
                .1
                .as_ref()
                .unwrap()
                .starts_with("cannot run no-such-program")
        );
    }
}
