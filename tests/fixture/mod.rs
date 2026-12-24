//! A project fixture: a bare "origin" repository and a worker's clone of it.

#![allow(
    dead_code,
    reason = "each test file that includes this module uses some of it"
)]

use std::path::{Path, PathBuf};
use std::process::Command;

pub const CAP: &str = "github:acme/app#contents=write";

pub fn rule(capability: &str, verdict: &str) -> String {
    format!("[[rule]]\ncapability = \"{capability}\"\nverdict = \"{verdict}\"\n")
}

/// Runs git in `dir` with a clean git environment and a throwaway identity.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// An origin repository with a default branch and a worker clone.
pub struct Project {
    pub root: tempfile::TempDir,
    pub origin: PathBuf,
    pub work: PathBuf,
}

impl Project {
    /// Creates the origin with `branch` as its default branch and one commit holding `policy`
    /// as `.cylinder/policy.toml`.
    pub fn new(branch: &str, policy: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let origin = root.path().join("origin.git");
        std::fs::create_dir(&origin).unwrap();
        git(&origin, &["init", "--bare", "--quiet", "-b", branch]);
        git(
            root.path(),
            &["clone", "--quiet", origin.to_str().unwrap(), "work"],
        );
        let work = root.path().join("work");
        git(&work, &["checkout", "--quiet", "-b", branch]);
        let project = Self { root, origin, work };
        project.commit_policy(policy, "initial policy");
        git(&project.work, &["push", "--quiet", "origin", branch]);
        project
    }

    /// Writes `.cylinder/policy.toml` in the worker clone and commits it.
    pub fn commit_policy(&self, policy: &str, message: &str) {
        self.commit_file(".cylinder/policy.toml", policy, message);
    }

    /// Writes a file in the worker clone and commits it.
    pub fn commit_file(&self, path: &str, text: &str, message: &str) {
        let file = self.work.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
        git(&self.work, &["add", "-A"]);
        git(&self.work, &["commit", "--quiet", "-m", message]);
    }

    /// The origin path as a URL string.
    pub fn url(&self) -> String {
        self.origin.display().to_string()
    }

    /// The private state directory used by tests.
    pub fn state(&self) -> PathBuf {
        self.root.path().join("state")
    }
}
