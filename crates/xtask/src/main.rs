//! `cargo xtask check`: the checks to run before a commit. See AGENTS.md.

#![warn(clippy::unwrap_used, clippy::panic, clippy::iter_over_hash_type)]

mod baseline;
mod config;
mod imports;
mod layers;
mod rules;
mod source;
mod steps;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use rules::Hit;
use source::Source;
use steps::Step;

const USAGE: &str = "\
cargo xtask check [--no-clippy] [--base REF]   everything to run before a commit
cargo xtask rules                              only the project's own rules (a second or two)
cargo xtask lower                              take a cleaned-up number out of the baseline
cargo xtask list                               what each rule is for

--base names the branch the ratchet is compared with (default: origin/main).";

/// Files that set the rules, and words that silence one. A change to them is shown to the reviewer.
const RULE_FILES: &[&str] = &[
    "quality",
    "clippy.toml",
    "crates/cylinder-approval/clippy.toml",
    "deny.toml",
    ".gitleaks.toml",
    "apps/.swiftlint.yml",
    "crates/xtask",
];
const SILENCERS: &[&str] = &[
    "[allow(",
    "[expect(",
    "// allow(",
    "swiftlint:disable",
    "gitleaks:allow",
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Cargo names the checkout it runs in; worktrees may share one built binary.
    let own = std::env::var("CARGO_MANIFEST_DIR")
        .unwrap_or_else(|_| env!("CARGO_MANIFEST_DIR").to_owned());
    let root = PathBuf::from(own).join("../..");
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let base = args
        .iter()
        .position(|a| a == "--base")
        .and_then(|i| args.get(i + 1))
        .map_or("origin/main", String::as_str);
    let result = match args.first().map(String::as_str) {
        Some("check") => check(&root, base, !has("--no-clippy")),
        Some("rules") => own_rules(&root, base).map(|problems| show("rules", &problems)),
        Some("lower") => lower(&root),
        Some("list") => {
            for (rule, why) in rules::RULES {
                println!("{rule:<15} {why}");
            }
            Ok(true)
        }
        _ => Err(USAGE.to_owned()),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn show(name: &str, problems: &[String]) -> bool {
    if problems.is_empty() {
        println!("ok    {name}");
        return true;
    }
    println!("FAIL  {name}\n{}\n", problems.join("\n"));
    false
}

/// The Rust files of the workspace, sorted, without this crate and compile-fail samples.
fn files(root: &Path, dir: &str, out: &mut Vec<String>) -> Result<(), String> {
    let entries = std::fs::read_dir(root.join(dir)).map_err(|e| format!("{dir}: {e}"))?;
    let mut names: Vec<(String, bool)> = entries
        .flatten()
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                e.path().is_dir(),
            )
        })
        .collect();
    names.sort();
    for (name, is_dir) in names {
        let path = format!("{dir}/{name}");
        if is_dir {
            if path != "crates/xtask" && !path.ends_with("tests/ui") && name != "target" {
                files(root, &path, out)?;
            }
        } else if Path::new(&name).extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

fn sources(root: &Path) -> Result<Vec<Source>, String> {
    let mut paths = Vec::new();
    for dir in ["src", "tests", "crates", "plugins"] {
        files(root, dir, &mut paths)?;
    }
    let parse = |path: &String| {
        let text = std::fs::read_to_string(root.join(path)).map_err(|e| format!("{path}: {e}"))?;
        Source::parse(path, &text)
    };
    let parse = &parse;
    std::thread::scope(|scope| {
        let parts: Vec<_> = paths
            .chunks(paths.len().div_ceil(8).max(1))
            .map(|part| scope.spawn(move || part.iter().map(parse).collect::<Vec<_>>()))
            .collect();
        parts
            .into_iter()
            .flat_map(|p| {
                p.join()
                    .unwrap_or_else(|_| vec![Err("a parser thread stopped".to_owned())])
            })
            .collect()
    })
}

fn hits(root: &Path) -> Result<Vec<Hit>, String> {
    let text = std::fs::read_to_string(root.join("quality/rules.toml"))
        .map_err(|e| format!("quality/rules.toml: {e}"))?;
    let rules: config::Rules =
        toml::from_str(&text).map_err(|e| format!("quality/rules.toml: {e}"))?;
    let mut hits = rules::check(&rules, &sources(root)?);
    hits.extend(layers::crates(&rules, root)?);
    Ok(hits)
}

fn old_counts(root: &Path) -> Result<baseline::Counts, String> {
    match std::fs::read_to_string(root.join("quality/baseline.toml")) {
        Ok(text) => baseline::parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(baseline::Counts::new()),
        Err(e) => Err(format!("quality/baseline.toml: {e}")),
    }
}

/// The commit this branch left `base` at.
fn merge_base(root: &Path, base: &str) -> Option<String> {
    steps::git(root, &["merge-base", "HEAD", base]).map(|s| s.trim().to_owned())
}

fn own_rules(root: &Path, base: &str) -> Result<Vec<String>, String> {
    let old = old_counts(root)?;
    let mut problems = baseline::compare(&hits(root)?, &old);
    match merge_base(root, base) {
        Some(commit) => {
            if let Some(text) =
                steps::git(root, &["show", &format!("{commit}:quality/baseline.toml")])
            {
                problems.extend(baseline::raised(&old, &baseline::parse(&text)?));
            }
        }
        None => problems.push(format!(
            "cannot compare the baseline with `{base}`: fetch it, or pass --base"
        )),
    }
    Ok(problems)
}

fn lower(root: &Path) -> Result<bool, String> {
    let hits = hits(root)?;
    let counts = baseline::lower(&hits, &old_counts(root)?);
    std::fs::write(
        root.join("quality/baseline.toml"),
        baseline::render(&counts),
    )
    .map_err(|e| format!("quality/baseline.toml: {e}"))?;
    println!("wrote quality/baseline.toml");
    Ok(show("rules", &baseline::compare(&hits, &counts)))
}

fn check(root: &Path, base: &str, clippy: bool) -> Result<bool, String> {
    let started = Instant::now();
    let mut tools = vec![
        "cargo-deny",
        "cargo-machete",
        "gitleaks",
        "shellcheck",
        "actionlint",
    ];
    if cfg!(target_os = "macos") {
        tools.push("swiftlint");
    }
    let path = steps::tool_path(root, &tools)?;
    let from = merge_base(root, base);
    let mut all = steps(root, from.as_deref())?;
    if clippy {
        let args = [
            "clippy",
            "--workspace",
            "--all-targets",
            "--quiet",
            "--",
            "-D",
            "warnings",
        ];
        all.push(Step::new("clippy", "cargo", &args));
    }
    let mut good = show("rules", &own_rules(root, base)?);
    steps::run_all(root, &path, &all, |done| {
        let name = format!("{} ({:.1} s)", done.name, done.time.as_secs_f32());
        good &= show(&name, &done.problem.into_iter().collect::<Vec<_>>());
    });
    if let Some(from) = from {
        for_the_reviewer(root, &from);
    }
    println!(
        "{} in {:.0} s",
        if good { "all good" } else { "FAILED" },
        started.elapsed().as_secs_f32()
    );
    Ok(good)
}

fn steps(root: &Path, from: Option<&str>) -> Result<Vec<Step>, String> {
    // The root of the workspace is a package itself: without --workspace cargo-deny checks only that.
    let mut all = vec![
        Step::new("fmt", "cargo", &["fmt", "--check"]),
        Step::new(
            "unused dependencies",
            "cargo-machete",
            &["--skip-target-dir", "."],
        ),
        Step::new(
            "dependencies",
            "cargo-deny",
            &[
                "--workspace",
                "--log-level",
                "error",
                "check",
                "bans",
                "licenses",
                "sources",
            ],
        ),
        Step::new(
            "secrets in history",
            "gitleaks",
            &["git", "--redact", "--no-banner", "-v", "."],
        ),
        Step::new("workflows", "actionlint", &[]),
    ];
    let scripts = steps::git(root, &["ls-files", "*.sh"]).unwrap_or_default();
    let mut shell = vec!["-x", "-P", "SCRIPTDIR"];
    shell.extend(scripts.lines());
    all.push(Step::new("scripts", "shellcheck", &shell));
    if cfg!(target_os = "macos") {
        all.push(Step::new("swift", "apps/scripts/check-swiftlint.sh", &[]));
    }
    let config = root.join(".gitleaks.toml").display().to_string();
    match uncommitted(root) {
        Ok(dir) => all.push(Step {
            dir: Some(dir),
            ..Step::new(
                "secrets not committed",
                "gitleaks",
                &[
                    "dir",
                    "--config",
                    &config,
                    "--redact",
                    "--no-banner",
                    "-v",
                    ".",
                ],
            )
        }),
        Err(e) => return Err(format!("cannot copy the uncommitted files: {e}")),
    }
    // A new advisory must not stop unrelated work, so they are read only when the lockfile
    // changes, and once a week (.github/workflows/quality-weekly.yml).
    let lock_changed = from.is_none_or(|from| {
        steps::git(root, &["diff", "--quiet", from, "--", "Cargo.lock"]).is_none()
    });
    if lock_changed {
        all.push(Step::new(
            "advisories",
            "cargo-deny",
            &["--workspace", "--log-level", "error", "check", "advisories"],
        ));
    }
    Ok(all)
}

/// A folder with a copy of every file that is edited, staged or new, for the search for keys:
/// gitleaks itself does not look at new files before they are committed.
fn uncommitted(root: &Path) -> std::io::Result<PathBuf> {
    let dir = root.join("target/uncommitted");
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    let edited = steps::git(root, &["diff", "--name-only", "-z", "HEAD"]).unwrap_or_default();
    let new =
        steps::git(root, &["ls-files", "-z", "--others", "--exclude-standard"]).unwrap_or_default();
    for name in edited.split('\0').chain(new.split('\0')) {
        let (from, to) = (root.join(name), dir.join(name));
        // A deleted file is in the list too.
        if from.is_file() {
            std::fs::create_dir_all(to.parent().unwrap_or(&dir))?;
            std::fs::copy(from, to)?;
        }
    }
    Ok(dir)
}

/// Lists what this branch changes about the rules, so that nobody has to look for it.
fn for_the_reviewer(root: &Path, from: &str) {
    let mut lines = Vec::new();
    let mut names = vec!["diff", "--stat=100", from, "--"];
    names.extend(RULE_FILES);
    if let Some(stat) = steps::git(root, &names) {
        lines.extend(
            stat.lines()
                .filter(|l| l.contains('|'))
                .map(|l| format!("rule file: {}", l.trim())),
        );
    }
    let diff = steps::git(
        root,
        &[
            "diff",
            "-U0",
            from,
            "--",
            "*.rs",
            "*.swift",
            ":!crates/xtask",
        ],
    );
    lines.extend(silenced(&diff.unwrap_or_default()));
    if lines.is_empty() {
        return;
    }
    println!(
        "\nFor the reviewer, what this branch changes about the rules:\n  {}\n",
        lines.join("\n  ")
    );
    if let Some(summary) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        let text = format!(
            "### Changes to the rules on this branch\n\n```\n{}\n```\n",
            lines.join("\n")
        );
        if let Err(e) = std::fs::write(summary, text) {
            eprintln!("cannot write the step summary: {e}");
        }
    }
}

/// The added lines of a diff that silence a rule; one that goes on is shown whole.
fn silenced(diff: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let (mut file, mut open) = (String::new(), false);
    for line in diff.lines() {
        if let Some(name) = line.strip_prefix("+++ b/") {
            name.clone_into(&mut file);
            open = false;
            continue;
        }
        let Some(added) = line.strip_prefix('+').map(str::trim) else {
            continue;
        };
        if open {
            if let Some(last) = out.last_mut() {
                last.push_str(added);
                last.push(' ');
            }
        } else if SILENCERS.iter().any(|s| added.contains(s)) {
            out.push(format!("silenced: {file}: {added}"));
            open = added.ends_with('(');
        }
        open = open && !added.ends_with(")]");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silenced_rule_is_shown_with_its_reason() {
        let diff = "+++ b/src/a.rs\n+#[expect(\n+    clippy::panic,\n+    reason = \"a hook\"\n+)]\n+fn f() {}\n\
                    -#[allow(old)]\n+// allow(print): the shell reads it\n";
        assert_eq!(
            silenced(diff),
            [
                "silenced: src/a.rs: #[expect(clippy::panic, reason = \"a hook\" )] ",
                "silenced: src/a.rs: // allow(print): the shell reads it"
            ]
        );
    }
}
