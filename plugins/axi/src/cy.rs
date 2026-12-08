//! Running `cy --json ...`.

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::cli::{AxiError, Result, Vars, cwd};
use crate::node::Node;

/// How long one `cy` call may take.
const TIMEOUT: Duration = Duration::from_secs(25);

/// The `cy` executable: the plugin config's `cy`, else `cy` on `PATH`.
pub struct Cy {
    pub path: PathBuf,
    env: Vars,
}

impl Cy {
    pub fn find(config: &serde_json::Value, env: &Vars) -> Result<Self> {
        let configured = config
            .get("cy")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let found = configured
            .or_else(|| which("cy", env.get("PATH").map(String::as_str)))
            .ok_or_else(|| {
                AxiError::new("cannot find the `cy` executable", "CY_NOT_FOUND").help(vec![
                    "Put `cy` on PATH, or set `cy = \"/path/to/cy\"` under \
                     [plugins.axi.config] in the owner config"
                        .to_owned(),
                ])
            })?;
        Ok(Self {
            path: absolute(&found),
            env: env.clone(),
        })
    }

    /// Runs `cy --json <args>` with stdin closed; returns `(exit, json)`. A `cy` error object
    /// becomes an [`AxiError`] with `cy`'s message, code and hint.
    pub fn run(&self, args: &[&str]) -> Result<(i32, Node)> {
        let joined = args.join(" ");
        let mut cmd = Command::new(&self.path);
        cmd.arg("--json")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(dir) = cwd(&self.env) {
            cmd.current_dir(dir);
        }
        let mut child = cmd.spawn().map_err(|e| {
            AxiError::new(
                format!("cannot run {}: {}", self.path.display(), strerror(&e)),
                "CY_NOT_FOUND",
            )
        })?;
        let read = |pipe: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                if let Some(mut pipe) = pipe {
                    let _ = pipe.read_to_end(&mut buf);
                }
                buf
            })
        };
        let stdout = read(
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        );
        let stderr = read(
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        );
        let deadline = Instant::now() + TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(AxiError::new(
                        format!("`cy {joined}` timed out"),
                        "cy.timeout",
                    ));
                }
            }
        };
        let code = status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&stdout.join().unwrap_or_default()).into_owned();
        let stderr = String::from_utf8_lossy(&stderr.join().unwrap_or_default()).into_owned();
        interpret(&joined, code, &stdout, &stderr).map(|data| (code, data))
    }
}

/// The JSON `cy` printed (the whole output or its last line), or the error it reports.
fn interpret(joined: &str, code: i32, stdout: &str, stderr: &str) -> Result<Node> {
    let exit = if code == 2 { 2 } else { 1 };
    let text = stdout.trim();
    let data = [text, text.lines().last().unwrap_or("")]
        .into_iter()
        .find_map(|candidate| Node::parse(candidate).ok());
    if let Some(data) = &data
        && let Some(error @ Node::Map(_)) = data.get("error")
    {
        let message = error
            .str("message")
            .filter(|m| !m.is_empty())
            .map_or_else(|| format!("`cy {joined}` failed"), str::to_owned);
        let code = error
            .str("code")
            .filter(|c| !c.is_empty())
            .unwrap_or("cy.failed");
        let help = error
            .str("hint")
            .filter(|h| !h.is_empty())
            .map(str::to_owned);
        return Err(AxiError::new(message, code)
            .help(help.into_iter().collect())
            .exit(exit));
    }
    data.ok_or_else(|| {
        let source = if text.is_empty() { stderr.trim() } else { text };
        let message = source
            .lines()
            .next()
            .map_or_else(|| format!("`cy {joined}` exited {code}"), str::to_owned);
        let message = message
            .strip_prefix("error: ")
            .unwrap_or(&message)
            .to_owned();
        AxiError::new(message, "cy.failed").exit(exit)
    })
}

/// The OS error text without Rust's ` (os error N)` suffix.
fn strerror(e: &std::io::Error) -> String {
    let text = e.to_string();
    match text.find(" (os error ") {
        Some(i) => text[..i].to_owned(),
        None => text,
    }
}

/// `path` made absolute against the current directory and normalized (symlinks kept).
pub fn absolute(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut out = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The first executable file `name` in the `PATH` directories.
pub fn which(name: &str, path: Option<&str>) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt as _;
    path?.split(':').find_map(|dir| {
        let candidate = Path::new(if dir.is_empty() { "." } else { dir }).join(name);
        let meta = std::fs::metadata(&candidate).ok()?;
        (meta.is_file() && meta.permissions().mode() & 0o111 != 0).then_some(candidate)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cy_errors_keep_their_code_and_hint() {
        let e = interpret(
            "grant show g_1",
            1,
            "{\"error\": {\"message\": \"no grant\", \"code\": \"grant.not_found\", \"hint\": \"list\"}}",
            "",
        )
        .unwrap_err();
        assert_eq!(
            (e.message.as_str(), e.code.as_str(), e.exit),
            ("no grant", "grant.not_found", 1)
        );
        assert_eq!(e.help, ["list"]);
        let e = interpret("x", 2, "", "error: bad flag\nmore").unwrap_err();
        assert_eq!(
            (e.message.as_str(), e.code.as_str(), e.exit),
            ("bad flag", "cy.failed", 2)
        );
        let e = interpret("x y", 1, "", "").unwrap_err();
        assert_eq!(e.message, "`cy x y` exited 1");
        let data = interpret("x", 0, "note\n{\"a\": 1}\n", "").unwrap();
        assert_eq!(data.get("a"), Some(&Node::Int(1)));
    }

    #[test]
    fn relative_paths_are_normalized() {
        assert_eq!(absolute(Path::new("/a/./b/../c")), PathBuf::from("/a/c"));
    }
}
