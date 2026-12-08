//! `cy axi setup hooks` and `cy axi setup skill`.
//!
//! Hooks: Claude Code and Codex get a `SessionStart` command hook in their JSON settings (the
//! shape `axi-sdk-js` writes); `OpenCode` gets a plugin file that adds the home view to each
//! session's system context. A file that is a symlink (a home-manager link, say), or that does not
//! parse, is left untouched and reported.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::cli::{AxiError, Ctx, Flag, Result, Vars, parse, tilde, usage};
use crate::cy::{Cy, which};
use crate::node::Node;
use crate::text::{SKILL_NAME, skill_text};

/// The timeout, in seconds, of the Claude Code and Codex hook entries.
const HOOK_TIMEOUT: i64 = 10;

/// How long `setup hooks` waits for answers at a terminal: the host gives a command 30 s.
const ASK_BUDGET: Duration = Duration::from_secs(20);

/// The line that marks the `OpenCode` plugin file as written by `cy axi`.
const OPENCODE_MARKER: &str = "// Written by `cy axi setup hooks`";

/// The agents `setup hooks` knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
    OpenCode,
}

impl Agent {
    pub const ALL: [Agent; 3] = [Agent::Claude, Agent::Codex, Agent::OpenCode];

    /// The `--agent` value.
    pub fn flag(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
        }
    }

    /// The row label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "claude-code",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
        }
    }

    /// The agent's config directory: `~/.claude`, `~/.codex`, or `OpenCode`'s under
    /// `$XDG_CONFIG_HOME` (default `~/.config`).
    fn dir(self, home: &Path, env: &Vars) -> PathBuf {
        match self {
            Self::Claude => home.join(".claude"),
            Self::Codex => home.join(".codex"),
            Self::OpenCode => env
                .get("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(".config"))
                .join("opencode"),
        }
    }

    /// The file the hook goes into.
    fn file(self, dir: &Path) -> PathBuf {
        match self {
            Self::Claude => dir.join("settings.json"),
            Self::Codex => dir.join("hooks.json"),
            Self::OpenCode => dir.join("plugins/cy-axi.js"),
        }
    }
}

/// A terminal to ask on.
pub trait Terminal {
    /// Prints `text`.
    fn say(&mut self, text: &str);
    /// Prints `prompt` and reads one answer; `None` at the end of input or when time is up.
    fn ask(&mut self, prompt: &str) -> Option<String>;
}

/// The controlling terminal, when `cy axi` runs in its foreground: never for agents and scripts
/// (no terminal, or `CYLINDER_NO_TTY` or `CI` set).
pub fn tty(env: &Vars) -> Option<Box<dyn Terminal>> {
    if env.contains_key("CYLINDER_NO_TTY") || env.contains_key("CI") {
        return None;
    }
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()?;
    let foreground = rustix::termios::tcgetpgrp(&tty).ok()?;
    if foreground != rustix::process::getpgrp() {
        return None;
    }
    let reader = tty.try_clone().ok()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    Some(Box::new(Tty {
        out: tty,
        answers: rx,
        deadline: Instant::now() + ASK_BUDGET,
    }))
}

struct Tty {
    out: std::fs::File,
    answers: mpsc::Receiver<String>,
    deadline: Instant,
}

impl Terminal for Tty {
    fn say(&mut self, text: &str) {
        let _ = self.out.write_all(text.as_bytes());
        let _ = self.out.flush();
    }

    fn ask(&mut self, prompt: &str) -> Option<String> {
        self.say(prompt);
        let left = self.deadline.checked_duration_since(Instant::now())?;
        self.answers.recv_timeout(left).ok()
    }
}

/// Asks which agents get the hook; an agent whose config directory exists defaults to yes.
/// Returns whether each agent in `found` was chosen.
pub fn choose(terminal: &mut dyn Terminal, found: &[(Agent, bool, String)]) -> Vec<bool> {
    terminal.say(
        "cy axi setup hooks: add a session-start hook that gives new agent sessions the \
         `cy axi` home view.\n",
    );
    let mut answering = true;
    let mut chosen = Vec::new();
    for (agent, exists, dir) in found {
        let default = *exists;
        let mut pick = default;
        if answering {
            let state = if *exists { "found" } else { "not found" };
            let options = if default { "[Y/n]" } else { "[y/N]" };
            let prompt = format!("  {} ({dir} {state})? {options} ", agent.title());
            loop {
                let Some(answer) = terminal.ask(&prompt) else {
                    terminal.say("\n  (no answer; the rest use their defaults)\n");
                    answering = false;
                    break;
                };
                match answer.trim().to_ascii_lowercase().as_str() {
                    "" => break,
                    "y" | "yes" => {
                        pick = true;
                        break;
                    }
                    "n" | "no" => {
                        pick = false;
                        break;
                    }
                    _ => terminal.say("  Please answer y or n.\n"),
                }
            }
        }
        chosen.push(pick);
    }
    chosen
}

pub fn setup(ctx: &Ctx, args: &[String]) -> Result<Node> {
    match args.first().map(String::as_str) {
        Some("hooks") => hooks(ctx, &args[1..]),
        Some("skill") => skill(ctx, &args[1..]),
        None => Err(usage(
            "setup",
            "missing argument for cy axi setup: hooks or skill",
        )),
        Some(other) => Err(usage(
            "setup",
            format!("unknown setup action: {other}; use hooks or skill"),
        )),
    }
}

fn shell_quote(path: &str) -> String {
    let plain = !path.is_empty()
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./~+-".contains(c));
    if plain {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

/// The program the hooks run: `cy` when `cy` on `PATH` is this executable, else its path.
fn hook_program(cy: &Cy, env: &Vars) -> String {
    let same = which("cy", env.get("PATH").map(String::as_str)).is_some_and(|found| {
        match (
            std::fs::canonicalize(found),
            std::fs::canonicalize(&cy.path),
        ) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    });
    if same {
        "cy".to_owned()
    } else {
        cy.path.to_string_lossy().into_owned()
    }
}

/// The program of a hook command `<cy> axi` (`'<path>' axi` when quoted).
fn managed_program(command: &str) -> Option<&str> {
    let command = command.trim();
    let rest_is_axi =
        |rest: &str| rest.starts_with(char::is_whitespace) && rest.trim_start() == "axi";
    if let Some(inner) = command.strip_prefix('\'')
        && let Some(end) = inner.find('\'')
        && rest_is_axi(&inner[end + 1..])
    {
        return Some(&inner[..end]);
    }
    let end = command.find(char::is_whitespace)?;
    let (program, rest) = command.split_at(end);
    rest_is_axi(rest).then_some(program)
}

/// Whether `hook` is the entry `setup hooks` manages: a command running a `cy` with `axi`.
fn is_managed(hook: &Node) -> bool {
    hook.str("command")
        .and_then(managed_program)
        .is_some_and(|program| program.rsplit('/').next() == Some("cy"))
}

/// Adds or repairs the managed `SessionStart` hook; returns the status.
fn hook_update(settings: &mut Node, command: &str) -> std::result::Result<&'static str, String> {
    if settings.get_mut("hooks").is_none() {
        settings.set("hooks", Node::map());
    }
    let hooks = settings
        .get_mut("hooks")
        .filter(|h| matches!(h, Node::Map(_)));
    let hooks = hooks.ok_or("`hooks` is not an object")?;
    if hooks.get_mut("SessionStart").is_none() {
        hooks.set("SessionStart", Node::List(Vec::new()));
    }
    let Some(Node::List(groups)) = hooks.get_mut("SessionStart") else {
        return Err("`hooks.SessionStart` is not a list".to_owned());
    };
    let want = [
        ("type", Node::from("command")),
        ("command", Node::from(command)),
        ("timeout", Node::Int(HOOK_TIMEOUT)),
    ];
    for group in groups.iter_mut() {
        let Some(Node::List(entries)) = group.get_mut("hooks") else {
            continue;
        };
        if let Some(hook) = entries.iter_mut().find(|h| is_managed(h)) {
            if want
                .iter()
                .all(|(k, v)| hook.get(k).is_some_and(|x| x.same(v)))
            {
                return Ok("unchanged");
            }
            for (k, v) in want {
                hook.set(k, v);
            }
            return Ok("updated");
        }
    }
    groups.push(Node::object([
        ("matcher", "".into()),
        ("hooks", Node::List(vec![Node::object(want)])),
    ]));
    Ok("installed")
}

/// Turns on `[features] hooks = true` in Codex's `config.toml`; returns the text and whether it
/// changed.
pub fn codex_feature(content: &str) -> (String, bool) {
    let nl = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    if content.trim().is_empty() {
        return (format!("[features]{nl}hooks = true{nl}"), true);
    }
    let mut lines: Vec<String> = content
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
        .collect();
    let mut in_features = false;
    let mut saw = false;
    for i in 0..lines.len() {
        if let Some((open, name, close)) = section(&lines[i]) {
            if open != close {
                continue;
            }
            if in_features {
                lines.insert(i, "hooks = true".to_owned());
                return (lines.join(nl), true);
            }
            in_features = name.trim() == "features";
            saw = saw || in_features;
            continue;
        }
        if !in_features {
            continue;
        }
        match hooks_flag(&lines[i]) {
            Some(true) => return (content.to_owned(), false),
            Some(false) => {
                lines[i] = lines[i].replacen("false", "true", 1);
                return (lines.join(nl), true);
            }
            None => {}
        }
    }
    if saw {
        let sep = if content.ends_with(nl) { "" } else { nl };
        return (format!("{content}{sep}hooks = true{nl}"), true);
    }
    let sep = if content.ends_with(nl) {
        nl.to_owned()
    } else {
        format!("{nl}{nl}")
    };
    (
        format!("{content}{sep}[features]{nl}hooks = true{nl}"),
        true,
    )
}

/// A TOML table header line: `(brackets opened, name, brackets closed)`.
fn section(line: &str) -> Option<(usize, &str, usize)> {
    let s = line.trim_start();
    let comment_or_end = |rest: &str| {
        let rest = rest.trim_start();
        rest.is_empty() || rest.starts_with('#')
    };
    for open in [2, 1] {
        if s.len() < open || !s.as_bytes()[..open].iter().all(|b| *b == b'[') {
            continue;
        }
        let after = &s[open..];
        let end = after.find(']').unwrap_or(after.len());
        if end == 0 || end == after.len() {
            continue;
        }
        let (name, tail) = after.split_at(end);
        let closing = tail.bytes().take_while(|b| *b == b']').count();
        for close in [2, 1] {
            if closing >= close && comment_or_end(&tail[close..]) {
                return Some((open, name, close));
            }
        }
    }
    None
}

/// `hooks = true|false` (with an optional comment).
fn hooks_flag(line: &str) -> Option<bool> {
    let rest = line.trim_start().strip_prefix("hooks")?.trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let (value, rest) = if let Some(rest) = rest.strip_prefix("true") {
        (true, rest)
    } else {
        (false, rest.strip_prefix("false")?)
    };
    let rest = rest.trim_start();
    (rest.is_empty() || rest.starts_with('#')).then_some(value)
}

/// Writes `text` atomically, keeping an existing file's mode (0600 for a new one).
fn write_file(path: &Path, text: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let failed = |e: &std::io::Error| {
        AxiError::new(
            format!("cannot write {}: {e}", path.display()),
            "SETUP_FAILED",
        )
    };
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| failed(&e))?;
    let mode = std::fs::metadata(path).map_or(0o600, |m| m.permissions().mode() & 0o7777);
    let mut tmp = tempfile::Builder::new()
        .prefix(".cy-axi-")
        .tempfile_in(dir)
        .map_err(|e| failed(&e))?;
    tmp.write_all(text.as_bytes()).map_err(|e| failed(&e))?;
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(mode))
        .map_err(|e| failed(&e))?;
    tmp.persist(path).map_err(|e| failed(&e.error))?;
    Ok(())
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// The current text of `path` (`None` when it does not exist).
fn read(path: &Path) -> std::result::Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!(
            "{} cannot be read ({e}); nothing was written",
            path.display()
        )),
    }
}

/// Installs the hook into a Claude Code or Codex JSON settings file; returns the status and a
/// note.
fn install_json_hook(path: &Path, command: &str) -> Result<(&'static str, Option<String>)> {
    if is_symlink(path) {
        return Ok((
            "skipped",
            Some(format!(
                "{} is a symlink; add a SessionStart hook running `{command}` where it is managed",
                path.display()
            )),
        ));
    }
    let text = match read(path) {
        Ok(text) => text.unwrap_or_default(),
        Err(note) => return Ok(("skipped", Some(note))),
    };
    let parsed = if text.trim().is_empty() {
        Ok(Node::map())
    } else {
        Node::parse(&text).map_err(|e| e.to_string())
    };
    let updated = parsed
        .and_then(|s| match s {
            Node::Map(_) => Ok(s),
            _ => Err("not a JSON object".to_owned()),
        })
        .and_then(|mut s| hook_update(&mut s, command).map(|status| (s, status)));
    let (settings, status) = match updated {
        Ok(done) => done,
        Err(why) => {
            return Ok((
                "skipped",
                Some(format!(
                    "{} is not valid settings ({why}); nothing was written",
                    path.display()
                )),
            ));
        }
    };
    if status != "unchanged" {
        write_file(path, &format!("{}\n", settings.to_pretty()))?;
    }
    Ok((status, None))
}

/// The `OpenCode` plugin running `program axi` once per session.
pub fn opencode_plugin(program: &str) -> String {
    let program = serde_json::to_string(program).unwrap_or_default();
    format!(
        r#"// cy axi: cylinder's home view (`cy axi`) in the context of every OpenCode session.
{OPENCODE_MARKER}, which rewrites this file; delete it to remove the hook.
import {{ execFile }} from "node:child_process"

const PROGRAM = {program}
const TIMEOUT_MS = {timeout}

const views = new Map()

// Runs `cy axi` once per session; an error leaves the context unchanged.
function homeView(sessionID) {{
  if (!views.has(sessionID)) {{
    views.set(sessionID, new Promise((resolve) => {{
      execFile(PROGRAM, ["axi"], {{ timeout: TIMEOUT_MS, maxBuffer: 1 << 20 }}, (error, stdout) => {{
        resolve(error ? "" : String(stdout ?? "").trim())
      }})
    }}))
  }}
  return views.get(sessionID)
}}

export default {{
  id: "cy-axi",
  // Plugin API v2: the context hook runs before each model call and edits only that call.
  async setup(ctx) {{
    await ctx.session.hook("context", async (event) => {{
      const text = await homeView(event.sessionID)
      if (text) event.system.push({{ type: "text", text }})
    }})
  }},
  // Plugin API v1 object entrypoint: the same through experimental.chat.system.transform.
  async server() {{
    return {{
      "experimental.chat.system.transform": async (input, output) => {{
        const text = await homeView(input?.sessionID ?? "")
        if (text && Array.isArray(output?.system)) output.system.push(text)
      }},
    }}
  }},
}}
"#,
        timeout = HOOK_TIMEOUT * 1000,
    )
}

/// Installs the `OpenCode` plugin file; returns the status and a note.
fn install_opencode(
    path: &Path,
    program: &str,
    command: &str,
) -> Result<(&'static str, Option<String>)> {
    if is_symlink(path) {
        return Ok((
            "skipped",
            Some(format!(
                "{} is a symlink; add an OpenCode plugin running `{command}` where it is managed",
                path.display()
            )),
        ));
    }
    let want = opencode_plugin(program);
    let status = match read(path) {
        Err(note) => return Ok(("skipped", Some(note))),
        Ok(None) => "installed",
        Ok(Some(current)) if current == want => return Ok(("unchanged", None)),
        Ok(Some(current)) if current.contains(OPENCODE_MARKER) => "updated",
        Ok(Some(_)) => {
            return Ok((
                "skipped",
                Some(format!(
                    "{} was not written by cy axi; nothing was written",
                    path.display()
                )),
            ));
        }
    };
    write_file(path, &want)?;
    Ok((status, None))
}

/// Turns on Codex's hooks feature next to its `hooks.json`; returns a note when it cannot.
fn enable_codex_hooks(dir: &Path) -> Result<Option<String>> {
    let config = dir.join("config.toml");
    if is_symlink(&config) {
        return Ok(Some(format!(
            "{} is a symlink; set `[features] hooks = true` where it is managed",
            config.display()
        )));
    }
    let current = match read(&config) {
        Ok(text) => text.unwrap_or_default(),
        Err(note) => return Ok(Some(note)),
    };
    let (updated, changed) = codex_feature(&current);
    if changed {
        write_file(&config, &updated)?;
    }
    Ok(None)
}

/// Why an agent gets no hook.
enum Pick {
    Install,
    NotFound,
    Declined,
}

/// Which agents get the hook: the named ones; else, at a terminal (unless `ask` is false), the
/// ones the owner picks; else every agent whose config directory exists.
fn picks(named: &[Agent], ask: bool, home: &Path, env: &Vars) -> Vec<(Agent, Pick)> {
    let found: Vec<(Agent, bool, String)> = Agent::ALL
        .into_iter()
        .map(|a| {
            let dir = a.dir(home, env);
            (a, dir.is_dir(), tilde(&dir.to_string_lossy(), env))
        })
        .collect();
    if !named.is_empty() {
        Agent::ALL
            .into_iter()
            .filter(|a| named.contains(a))
            .map(|a| (a, Pick::Install))
            .collect()
    } else if let Some(mut terminal) = ask.then(|| tty(env)).flatten() {
        let chosen = choose(terminal.as_mut(), &found);
        found
            .iter()
            .zip(chosen)
            .map(|((a, _, _), yes)| (*a, if yes { Pick::Install } else { Pick::Declined }))
            .collect()
    } else {
        found
            .iter()
            .map(|(a, exists, _)| {
                (
                    *a,
                    if *exists {
                        Pick::Install
                    } else {
                        Pick::NotFound
                    },
                )
            })
            .collect()
    }
}

fn hooks(ctx: &Ctx, args: &[String]) -> Result<Node> {
    let flags = [Flag::repeated("--agent"), Flag::switch("--yes")];
    let (opts, _) = parse("setup hooks", args, &flags, (0, Some(0)))?;
    let mut named = Vec::new();
    for name in opts.all("--agent") {
        let agent = Agent::ALL
            .into_iter()
            .find(|a| a.flag() == name)
            .ok_or_else(|| {
                usage(
                    "setup hooks",
                    format!("unknown agent {name}; use claude, codex or opencode"),
                )
            })?;
        named.push(agent);
    }
    let home = ctx
        .env
        .get("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| AxiError::new("HOME is not set", "VALIDATION_ERROR").exit(2))?;
    let cy = ctx.cy()?;
    let program = hook_program(cy, &ctx.env);
    let command = format!("{} axi", shell_quote(&program));
    let picks = picks(&named, !opts.has("--yes"), &home, &ctx.env);
    let mut rows = Vec::new();
    let mut notes = Vec::new();
    for (agent, pick) in picks {
        let dir = agent.dir(&home, &ctx.env);
        let path = agent.file(&dir);
        let (status, note) = match pick {
            Pick::NotFound => (
                "skipped",
                Some(format!(
                    "{} not found; run `cy axi setup hooks --agent {}` to install anyway",
                    tilde(&dir.to_string_lossy(), &ctx.env),
                    agent.flag()
                )),
            ),
            Pick::Declined => (
                "skipped",
                Some(format!(
                    "{} not chosen; run `cy axi setup hooks --agent {}` to install it",
                    agent.label(),
                    agent.flag()
                )),
            ),
            Pick::Install => match agent {
                Agent::OpenCode => install_opencode(&path, &program, &command)?,
                Agent::Claude | Agent::Codex => install_json_hook(&path, &command)?,
            },
        };
        if agent == Agent::Codex && matches!(pick, Pick::Install) && status != "skipped" {
            notes.extend(enable_codex_hooks(&dir)?);
        }
        rows.push(Node::object([
            ("agent", agent.label().into()),
            ("status", status.into()),
            ("path", tilde(&path.to_string_lossy(), &ctx.env).into()),
        ]));
        notes.extend(note);
    }
    let changed = rows
        .iter()
        .any(|r| matches!(r.str("status"), Some("installed" | "updated")));
    let mut out = Node::object([("hooks", rows.into()), ("command", command.into())]);
    if !notes.is_empty() {
        out.set("notes", notes);
    }
    let mut help = Vec::new();
    if changed {
        help.push("Restart your agent session to get cy axi ambient context".to_owned());
    }
    help.push("Run `cy axi setup skill` to install the cy-axi skill".to_owned());
    out.set("help", help);
    Ok(out)
}

fn skill(ctx: &Ctx, args: &[String]) -> Result<Node> {
    let (opts, _) = parse("setup skill", args, &[Flag::value("--dir")], (0, Some(0)))?;
    let dir = match opts.one("--dir") {
        None => ctx
            .env
            .get("HOME")
            .filter(|h| !h.is_empty())
            .map(|h| Path::new(h).join(".claude/skills"))
            .ok_or_else(|| {
                AxiError::new(
                    "HOME is not set; pass --dir <skills-dir>",
                    "VALIDATION_ERROR",
                )
                .exit(2)
            })?,
        Some(dir) if Path::new(dir).is_absolute() => PathBuf::from(dir),
        Some(dir) => ctx
            .cwd()
            .ok_or_else(|| {
                usage(
                    "setup skill",
                    "a relative --dir needs PWD; pass an absolute path",
                )
            })?
            .join(dir),
    };
    let path = dir.join(SKILL_NAME).join("SKILL.md");
    if is_symlink(&path) {
        return Err(AxiError::new(
            format!("{} is a symlink; nothing was written", path.display()),
            "SETUP_REFUSED",
        )
        .help(vec![
            "Update the file it points to, or pass --dir <skills-dir>".to_owned(),
        ]));
    }
    let text = skill_text();
    let current = read(&path).map_err(|note| AxiError::new(note, "SETUP_FAILED"))?;
    let status = match current {
        Some(current) if current == text => "unchanged",
        Some(_) => "updated",
        None => "installed",
    };
    if status != "unchanged" {
        write_file(&path, &text)?;
    }
    Ok(Node::object([
        (
            "skill",
            Node::object([
                ("name", SKILL_NAME.into()),
                ("status", status.into()),
                ("path", ctx.tilde(&path.to_string_lossy()).into()),
            ]),
        ),
        (
            "help",
            vec![
                "Agents that load skills now find cy-axi; `cy axi` stays the live source"
                    .to_owned(),
            ]
            .into(),
        ),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Script {
        answers: Vec<Option<&'static str>>,
        said: String,
    }

    impl Terminal for Script {
        fn say(&mut self, text: &str) {
            self.said.push_str(text);
        }

        fn ask(&mut self, prompt: &str) -> Option<String> {
            self.say(prompt);
            self.answers.remove(0).map(str::to_owned)
        }
    }

    fn found() -> Vec<(Agent, bool, String)> {
        vec![
            (Agent::Claude, true, "~/.claude".to_owned()),
            (Agent::Codex, false, "~/.codex".to_owned()),
            (Agent::OpenCode, true, "~/.config/opencode".to_owned()),
        ]
    }

    #[test]
    fn the_prompt_defaults_to_the_agents_that_are_there() {
        let mut t = Script {
            answers: vec![Some(""), Some("maybe"), Some("YES"), Some("n")],
            said: String::new(),
        };
        assert_eq!(choose(&mut t, &found()), [true, true, false]);
        assert!(
            t.said.contains("  Claude Code (~/.claude found)? [Y/n] "),
            "{}",
            t.said
        );
        assert!(
            t.said.contains("  Codex (~/.codex not found)? [y/N] "),
            "{}",
            t.said
        );
        assert!(t.said.contains("Please answer y or n."), "{}", t.said);
    }

    #[test]
    fn no_answer_keeps_the_defaults() {
        let mut t = Script {
            answers: vec![Some("no"), None],
            said: String::new(),
        };
        assert_eq!(choose(&mut t, &found()), [false, false, true]);
        assert!(t.said.contains("(no answer; the rest use their defaults)"));
    }

    #[test]
    fn managed_hooks_run_a_cy_with_axi() {
        for (command, managed) in [
            ("cy axi", true),
            ("/nix/store/x/bin/cy axi", true),
            ("'/old/nix store/bin/cy'  axi", true),
            ("other-axi", false),
            ("cy axi --x", false),
            ("notcy axi", false),
            ("'x' y axi", false),
        ] {
            let hook = Node::object([("command", command.into())]);
            assert_eq!(is_managed(&hook), managed, "{command}");
        }
        assert_eq!(shell_quote("/a b/it's/cy"), "'/a b/it'\\''s/cy'");
        assert_eq!(shell_quote("/usr/bin/cy"), "/usr/bin/cy");
    }

    #[test]
    fn hook_update_adds_repairs_and_refuses() {
        let mut s = Node::parse(r#"{"model": "x", "hooks": {"Stop": []}}"#).unwrap();
        assert_eq!(hook_update(&mut s, "cy axi"), Ok("installed"));
        assert_eq!(hook_update(&mut s, "cy axi"), Ok("unchanged"));
        assert_eq!(hook_update(&mut s, "/bin/cy axi"), Ok("updated"));
        assert_eq!(
            serde_json::to_string(&s).unwrap(),
            r#"{"model":"x","hooks":{"Stop":[],"SessionStart":[{"matcher":"","hooks":[{"type":"command","command":"/bin/cy axi","timeout":10}]}]}}"#
        );
        let mut bad = Node::parse(r#"{"hooks": []}"#).unwrap();
        assert_eq!(
            hook_update(&mut bad, "cy axi"),
            Err("`hooks` is not an object".to_owned())
        );
    }

    #[test]
    fn codex_feature_turns_hooks_on() {
        for (before, after) in [
            ("", "[features]\nhooks = true\n"),
            (
                "model = \"m\"\n",
                "model = \"m\"\n\n[features]\nhooks = true\n",
            ),
            (
                "[features]\nhooks = true # on\n",
                "[features]\nhooks = true # on\n",
            ),
            (
                "[features]\nhooks=false\n[x]\n",
                "[features]\nhooks=true\n[x]\n",
            ),
            (
                "[features]\nother = 1",
                "[features]\nother = 1\nhooks = true\n",
            ),
            (
                "a = 1\r\n[features]\r\n[t]\r\n",
                "a = 1\r\n[features]\r\nhooks = true\r\n[t]\r\n",
            ),
            (
                "[[features]]\nhooks = false\n",
                "[[features]]\nhooks = true\n",
            ),
        ] {
            let (text, changed) = codex_feature(before);
            assert_eq!(text, after, "{before:?}");
            assert_eq!(changed, before != after, "{before:?}");
        }
    }

    #[test]
    fn the_opencode_plugin_names_the_program_as_json() {
        let text = opencode_plugin("/a \"b\"/cy");
        assert!(
            text.contains("const PROGRAM = \"/a \\\"b\\\"/cy\"\n"),
            "{text}"
        );
        assert!(text.contains(OPENCODE_MARKER));
        assert!(text.contains("ctx.session.hook(\"context\""));
    }
}
