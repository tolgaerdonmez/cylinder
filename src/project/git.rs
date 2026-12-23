//! The default project source: a cylinder-private bare repository per project.
//!
//! Resolution asks the project's canonical URL for its default branch, fetches that branch into
//! `<state>/projects/<owner>/<repo>.git` as `refs/cylinder/default` and reads the policy files
//! from the fetched commit. The caller's current directory, its repository's remotes and refs and
//! every inherited `GIT_*` variable are ignored, and git never prompts. When the URL cannot be
//! reached or does not answer in time ([`ANSWER_WITHIN`]), the last fetched commit is used and
//! marked stale. Nothing is downloaded when the default branch did not move.

use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use futures::future::BoxFuture;

use super::{MANIFEST_FILE, POLICY_FILE, ProjectId, ProjectInputs, ProjectSource};

/// The private ref every resolution fetches into.
pub const REF: &str = "refs/cylinder/default";

/// The largest policy file read, in bytes.
pub const MAX_FILE: usize = 1 << 20;

/// How long the remote has to say where its default branch is. A network that hangs shows here.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(5);

/// How long a changed default branch may take to download, once the remote has answered. A
/// transfer over HTTP that stalls is given up after [`ANSWER_WITHIN`].
const DOWNLOAD_WITHIN: Duration = Duration::from_secs(20);

/// The default `project-source`: fetches into private bare repositories.
#[derive(Debug, Clone)]
pub struct GitSource {
    root: PathBuf,
    urls: BTreeMap<ProjectId, String>,
}

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    // Under `cy-priv`: a cleared environment, the fixed PATH, a private HOME.
    crate::privileged::harden(&mut cmd);
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_DIR", dir)
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null());
    cmd
}

fn answer(what: &str, out: std::process::Output) -> Result<Vec<u8>, String> {
    if out.status.success() {
        return Ok(out.stdout);
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    Err(format!("git {what} failed: {}", first.trim()))
}

fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = command(dir, args)
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    answer(args[0], out)
}

/// `git <what> <args>` for calls to a remote: after `limit` git and everything it started are
/// killed.
fn git_within(limit: Duration, dir: &Path, what: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let stall = format!("http.lowSpeedTime={}", ANSWER_WITHIN.as_secs());
    let mut all = vec!["-c", "http.lowSpeedLimit=1", "-c", &stall, what];
    all.extend(args);
    let mut child = command(dir, &all)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Its helpers (`git-remote-https`, `ssh`) hold the connection and the pipes.
        .process_group(0)
        .spawn()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let group = rustix::process::Pid::from_child(&child);
    let (done, waiting) = std::sync::mpsc::channel();
    let pipes: [Option<Box<dyn Read + Send>>; 2] = [
        child.stdout.take().map(|p| Box::new(p) as _),
        child.stderr.take().map(|p| Box::new(p) as _),
    ];
    for (i, pipe) in pipes.into_iter().enumerate() {
        let done = done.clone();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            let _ = done.send((i, bytes));
        });
    }
    let until = Instant::now() + limit;
    let mut read = [Vec::new(), Vec::new()];
    for _ in 0..read.len() {
        let left = until.saturating_duration_since(Instant::now());
        if let Ok((i, bytes)) = waiting.recv_timeout(left) {
            read[i] = bytes;
            continue;
        }
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        let _ = child.wait();
        return Err(format!(
            "git {what}: no answer within {} s",
            limit.as_secs()
        ));
    }
    let status = child.wait().map_err(|e| format!("cannot run git: {e}"))?;
    let [stdout, stderr] = read;
    answer(
        what,
        std::process::Output {
            status,
            stdout,
            stderr,
        },
    )
}

/// `url` without its user information (`https://user:token@host/...` → `https://***@host/...`).
#[must_use]
pub fn redact(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let authority_end = rest.find('/').unwrap_or(rest.len());
            match rest[..authority_end].rfind('@') {
                Some(at) => format!("{scheme}://***{}", &rest[at..]),
                None => url.to_owned(),
            }
        }
        None => url.to_owned(),
    }
}

fn scrub(message: &str, url: &str) -> String {
    let redacted = redact(url);
    let mut out = message.replace(url, &redacted);
    if let Some((_, rest)) = url.split_once("://")
        && let Some(at) = rest[..rest.find('/').unwrap_or(rest.len())].rfind('@')
        && at > 0
    {
        out = out.replace(&rest[..at], "***");
    }
    out
}

fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

impl GitSource {
    /// A source keeping its repositories under `root` (`<state>/projects`), with canonical URL
    /// overrides from the owner config.
    #[must_use]
    pub fn new(root: PathBuf, urls: BTreeMap<ProjectId, String>) -> Self {
        Self { root, urls }
    }

    /// The canonical URL: the owner's override, else `https://github.com/<owner>/<repo>.git`.
    #[must_use]
    pub fn url(&self, project: &ProjectId) -> String {
        self.urls
            .get(project)
            .cloned()
            .unwrap_or_else(|| format!("https://github.com/{project}.git"))
    }

    /// The private repository of `project`: the one that is there, whatever the case it was
    /// named in, so that a project has one last fetched commit.
    #[must_use]
    pub fn repo_dir(&self, project: &ProjectId) -> PathBuf {
        let known = |dir: PathBuf, name: &str| {
            let mut same: Vec<PathBuf> = std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| {
                    e.file_name()
                        .to_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(name))
                })
                .map(|e| e.path())
                .collect();
            same.sort();
            same.into_iter()
                .next()
                .unwrap_or_else(|| dir.join(name.to_ascii_lowercase()))
        };
        known(
            known(self.root.clone(), project.owner()),
            &format!("{}.git", project.repo()),
        )
    }

    fn ensure(dir: &Path) -> Result<(), String> {
        if dir.join("HEAD").exists() {
            return Ok(());
        }
        create_private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        git(dir, &["init", "--bare", "--quiet"]).map(drop)
    }

    /// The commit fetched last, if there is one.
    fn fetched(dir: &Path) -> Option<String> {
        let commit = format!("{REF}^{{commit}}");
        git(dir, &["rev-parse", "--verify", "--quiet", &commit])
            .ok()
            .map(|out| String::from_utf8_lossy(&out).trim().to_owned())
    }

    fn fetch(dir: &Path, url: &str) -> Result<(), String> {
        let asked = ["--symref", "--", url, "HEAD"];
        let head = git_within(ANSWER_WITHIN, dir, "ls-remote", &asked)?;
        let head = String::from_utf8_lossy(&head).into_owned();
        let branch = head
            .lines()
            .find_map(|l| l.strip_prefix("ref: refs/heads/"))
            .and_then(|l| l.split('\t').next())
            .filter(|b| valid_branch(b))
            .ok_or_else(|| format!("{url} reports no usable default branch"))?;
        let known = Self::fetched(dir);
        let there = head.lines().find_map(|l| l.strip_suffix("\tHEAD"));
        if known.is_some() && known.as_deref() == there {
            return Ok(());
        }
        let refspec = format!("+refs/heads/{branch}:{REF}");
        let mut args = vec![
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--force",
        ];
        if known.is_none() {
            // Only files of the newest commit are read, so the first fetch leaves out the history.
            args.push("--depth=1");
        }
        args.extend(["--", url, &refspec]);
        git_within(DOWNLOAD_WITHIN, dir, "fetch", &args).map(drop)
    }

    fn file(dir: &Path, commit: &str, path: &str) -> Result<Option<String>, String> {
        let listing = git(dir, &["ls-tree", "-z", commit, "--", path])?;
        let Some(entry) = listing.split(|b| *b == 0).find(|e| !e.is_empty()) else {
            return Ok(None);
        };
        let entry = String::from_utf8_lossy(entry);
        let (meta, _) = entry.split_once('\t').unwrap_or((&entry, ""));
        let mut parts = meta.split(' ');
        let (mode, kind, oid) = (parts.next(), parts.next(), parts.next());
        match (mode, kind, oid) {
            (Some("100644" | "100755"), Some("blob"), Some(oid)) => {
                let bytes = git(dir, &["cat-file", "blob", oid])?;
                if bytes.len() > MAX_FILE {
                    return Err(format!(
                        "`{path}` at {commit} is larger than {MAX_FILE} bytes"
                    ));
                }
                String::from_utf8(bytes)
                    .map(Some)
                    .map_err(|_| format!("`{path}` at {commit} is not UTF-8"))
            }
            (mode, kind, _) => Err(format!(
                "`{path}` at {commit} is not a regular file (mode {}, {})",
                mode.unwrap_or("?"),
                kind.unwrap_or("?")
            )),
        }
    }

    fn resolve_sync(&self, project: &ProjectId, offline: bool) -> Result<ProjectInputs, String> {
        let dir = self.repo_dir(project);
        if offline && !dir.join("HEAD").exists() {
            return Err(format!("{project} was never fetched (offline)"));
        }
        Self::ensure(&dir)?;
        let url = self.url(project);
        let stale = if offline {
            Some("not fetched (offline)".to_owned())
        } else {
            Self::fetch(&dir, &url)
                .err()
                .map(|e| scrub(&format!("cannot fetch {url}: {e}"), &url))
        };
        let Some(commit) = Self::fetched(&dir) else {
            return Err(match stale {
                Some(why) => format!("{why}; no earlier commit of {project} was fetched"),
                None => format!("{project}: the fetched default branch has no commit"),
            });
        };
        Ok(ProjectInputs {
            policy: Self::file(&dir, &commit, POLICY_FILE)?,
            manifest: Self::file(&dir, &commit, MANIFEST_FILE)?,
            commit,
            stale,
        })
    }
}

impl ProjectSource for GitSource {
    fn known(&self, project: &ProjectId) -> bool {
        let dir = self.repo_dir(project);
        dir.join("HEAD").exists() && Self::fetched(&dir).is_some()
    }

    fn resolve(
        &self,
        project: &ProjectId,
        offline: bool,
    ) -> BoxFuture<'static, Result<ProjectInputs, String>> {
        // On a thread of its own, started now: several projects are fetched at the same time.
        let (done, result) = futures::channel::oneshot::channel();
        let (source, project) = (self.clone(), project.clone());
        std::thread::spawn(move || {
            let _ = done.send(source.resolve_sync(&project, offline));
        });
        Box::pin(async move {
            result
                .await
                .unwrap_or_else(|_| Err("reading the project failed".to_owned()))
        })
    }

    fn file(
        &self,
        project: &ProjectId,
        commit: &str,
        path: &str,
    ) -> BoxFuture<'static, Result<Option<String>, String>> {
        let dir = self.repo_dir(project);
        let result = if !super::readable_path(path) {
            Err(format!(
                "refusing to read `{path}`: not a plain path under .cylinder/"
            ))
        } else if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|b| b.is_ascii_hexdigit())
        {
            Err(format!("refusing to read at `{commit}`: not a commit id"))
        } else if !dir.join("HEAD").exists() {
            Err(format!("{project} was never fetched"))
        } else {
            Self::file(&dir, commit, path)
        };
        Box::pin(async move { result })
    }
}
