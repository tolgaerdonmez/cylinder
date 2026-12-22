//! Errors, argument parsing and dispatch.

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::cy::Cy;
use crate::node::Node;
use crate::{commands, setup, text, toon};

/// The plugin process's environment (which is `cy`'s).
pub type Vars = BTreeMap<String, String>;

/// A structured error: `error`, `code`, `help[]`; exit 1, or 2 for usage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AxiError {
    pub message: String,
    pub code: String,
    pub help: Vec<String>,
    pub exit: i32,
}

impl AxiError {
    pub fn new(message: impl Into<String>, code: &str) -> Self {
        Self {
            message: message.into(),
            code: code.to_owned(),
            help: Vec::new(),
            exit: 1,
        }
    }

    #[must_use]
    pub fn help(mut self, help: Vec<String>) -> Self {
        self.help = help;
        self
    }

    #[must_use]
    pub fn exit(mut self, exit: i32) -> Self {
        self.exit = exit;
        self
    }

    fn output(&self) -> Node {
        let mut out = Node::object([
            ("error", self.message.as_str().into()),
            ("code", self.code.as_str().into()),
        ]);
        if !self.help.is_empty() {
            out.set("help", self.help.clone());
        }
        out
    }
}

pub type Result<T> = std::result::Result<T, AxiError>;

/// A usage error for `cy axi <command>` (exit 2).
pub fn usage(command: &str, message: impl Into<String>) -> AxiError {
    let name = format!("cy axi {command}").trim().to_owned();
    let first = text::help(command.split(' ').next().unwrap_or(""))
        .and_then(|h| h.lines().next())
        .map(|l| l.get("usage: ".len()..).unwrap_or("").to_owned());
    let template = first.unwrap_or_else(|| format!("{name} [args] [flags]"));
    AxiError::new(message, "VALIDATION_ERROR")
        .help(vec![template, format!("Run `{name} --help` for usage")])
        .exit(2)
}

/// A flag a command accepts.
#[derive(Clone, Copy)]
pub struct Flag {
    pub name: &'static str,
    /// Takes a value (`--x v` or `--x=v`).
    pub value: bool,
    /// May be given more than once.
    pub repeat: bool,
}

impl Flag {
    pub const fn switch(name: &'static str) -> Self {
        Self {
            name,
            value: false,
            repeat: false,
        }
    }

    pub const fn value(name: &'static str) -> Self {
        Self {
            name,
            value: true,
            repeat: false,
        }
    }

    pub const fn repeated(name: &'static str) -> Self {
        Self {
            name,
            value: true,
            repeat: true,
        }
    }
}

/// Parsed flags.
#[derive(Default, Debug)]
pub struct Opts(BTreeMap<&'static str, Vec<String>>);

impl Opts {
    /// Whether the flag was given.
    pub fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    /// The flag's value.
    pub fn one(&self, name: &str) -> Option<&str> {
        self.0.get(name).and_then(|v| v.first()).map(String::as_str)
    }

    /// Every value of a repeatable flag.
    pub fn all(&self, name: &str) -> &[String] {
        self.0.get(name).map_or(&[], Vec::as_slice)
    }
}

/// Parses `args` strictly: unknown, repeated or valueless flags are usage errors. `positionals`
/// is the allowed range of positional arguments (`None`: no upper bound).
pub fn parse(
    command: &str,
    args: &[String],
    flags: &[Flag],
    positionals: (usize, Option<usize>),
) -> Result<(Opts, Vec<String>)> {
    let mut opts = Opts::default();
    let mut pos = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            pos.extend(args[i + 1..].iter().cloned());
            break;
        }
        if arg.starts_with('-') && arg != "-" {
            let (name, value) = match arg.split_once('=') {
                Some((n, v)) => (n, Some(v.to_owned())),
                None => (arg.as_str(), None),
            };
            let Some(spec) = flags.iter().find(|f| f.name == name) else {
                return Err(usage(
                    command,
                    format!("unknown flag for cy axi {command}: {name}"),
                ));
            };
            let value = if spec.value {
                if let Some(v) = value {
                    v
                } else {
                    i += 1;
                    args.get(i)
                        .cloned()
                        .ok_or_else(|| usage(command, format!("flag {name} needs a value")))?
                }
            } else if value.is_some() {
                return Err(usage(command, format!("flag {name} takes no value")));
            } else {
                String::new()
            };
            let values = opts.0.entry(spec.name).or_default();
            if !spec.repeat && !values.is_empty() {
                return Err(usage(command, format!("flag {name} given more than once")));
            }
            values.push(value);
        } else {
            pos.push(arg.clone());
        }
        i += 1;
    }
    let (low, high) = positionals;
    if pos.len() < low {
        return Err(usage(
            command,
            format!("missing argument for cy axi {command}"),
        ));
    }
    if let Some(high) = high
        && pos.len() > high
    {
        return Err(usage(
            command,
            format!("unexpected argument for cy axi {command}: {}", pos[high]),
        ));
    }
    Ok((opts, pos))
}

/// What a command sees: the plugin config, the environment and the `cy` runner.
pub struct Ctx {
    pub config: serde_json::Value,
    pub env: Vars,
    cy: OnceCell<Cy>,
}

impl Ctx {
    #[must_use]
    pub fn new(config: serde_json::Value, env: Vars) -> Self {
        Self {
            config,
            env,
            cy: OnceCell::new(),
        }
    }

    /// The `cy` executable, found on first use.
    ///
    /// # Errors
    ///
    /// `CY_NOT_FOUND` when neither the plugin config nor `PATH` names one.
    pub fn cy(&self) -> Result<&Cy> {
        if let Some(cy) = self.cy.get() {
            return Ok(cy);
        }
        let cy = Cy::find(&self.config, &self.env)?;
        Ok(self.cy.get_or_init(|| cy))
    }

    /// The directory `cy axi` was started in (`PWD`): the plugin itself runs in its store.
    pub fn cwd(&self) -> Option<PathBuf> {
        cwd(&self.env)
    }

    /// `path` with the home directory written as `~`.
    pub fn tilde(&self, path: &str) -> String {
        tilde(path, &self.env)
    }
}

/// `PWD` when it is an absolute, existing directory.
pub fn cwd(env: &Vars) -> Option<PathBuf> {
    let path = PathBuf::from(env.get("PWD")?);
    (path.is_absolute() && path.is_dir()).then_some(path)
}

/// `path` with `HOME` written as `~`.
pub fn tilde(path: &str, env: &Vars) -> String {
    let Some(home) = env.get("HOME").filter(|h| !h.is_empty()) else {
        return path.to_owned();
    };
    let base = home.trim_end_matches('/');
    if path == home || path.starts_with(&format!("{base}/")) {
        format!("~{}", &path[base.len()..])
    } else {
        path.to_owned()
    }
}

const COMMANDS: [&str; 7] = [
    "grants", "grant", "request", "whoami", "secrets", "doctor", "setup",
];

fn render(value: &Node) -> String {
    format!("{}\n", toon::encode(value))
}

/// Runs `cy axi <args>`; returns `(exit, text)`.
pub fn run(args: &[String], ctx: &Ctx) -> (i32, String) {
    match dispatch(args, ctx) {
        Ok(Output::Text(text)) => (0, text.to_owned()),
        Ok(Output::Node(node)) => (0, render(&node)),
        Err(e) => (e.exit, render(&e.output())),
    }
}

enum Output {
    Text(&'static str),
    Node(Node),
}

fn dispatch(args: &[String], ctx: &Ctx) -> Result<Output> {
    let command = args.first().map_or("", String::as_str);
    if command.starts_with('-') && command != "--help" && command != "-h" {
        let name = command.split('=').next().unwrap_or(command);
        return Err(usage("", format!("unknown flag for cy axi: {name}")));
    }
    if command == "--help" || command == "-h" {
        return Ok(Output::Text(text::help("").unwrap_or_default()));
    }
    if !command.is_empty() && !COMMANDS.contains(&command) {
        return Err(usage("", format!("unknown command: {command}")));
    }
    let rest = args.get(1..).unwrap_or_default();
    // What follows `--` is the command a job names, with flags of its own.
    let mut own = rest.iter().take_while(|a| *a != "--");
    if own.any(|a| a == "--help" || a == "-h") {
        return Ok(Output::Text(text::help(command).unwrap_or_default()));
    }
    let out = match command {
        "" => {
            let out = commands::home(ctx, rest)?;
            let cy = ctx.cy()?;
            let mut head = Node::object([
                ("bin", ctx.tilde(&cy.path.to_string_lossy()).into()),
                ("description", text::DESCRIPTION.into()),
            ]);
            if let (Node::Map(head), Node::Map(rest)) = (&mut head, out) {
                head.extend(rest);
            }
            head
        }
        "grants" => commands::grants(ctx, rest)?,
        "grant" => commands::grant(ctx, rest)?,
        "request" => commands::request(ctx, rest)?,
        "whoami" => commands::whoami(ctx, rest)?,
        "secrets" => commands::secrets(ctx, rest)?,
        "doctor" => commands::doctor(ctx, rest)?,
        _ => setup::setup(ctx, rest)?,
    };
    Ok(Output::Node(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn flags_are_strict() {
        let flags = [
            Flag::value("--state"),
            Flag::switch("--full"),
            Flag::repeated("--repo"),
        ];
        let (opts, pos) = parse(
            "grants",
            &args(&[
                "a",
                "--state=x",
                "--repo",
                "r1",
                "--repo=r2",
                "--full",
                "--",
                "--b",
            ]),
            &flags,
            (0, None),
        )
        .unwrap();
        assert_eq!(opts.one("--state"), Some("x"));
        assert_eq!(opts.all("--repo"), ["r1", "r2"]);
        assert!(opts.has("--full"));
        assert_eq!(pos, ["a", "--b"]);
        let e = parse("grants", &args(&["--full=1"]), &flags, (0, None)).unwrap_err();
        assert_eq!(e.message, "flag --full takes no value");
        assert_eq!(e.help[0], "cy axi grants [flags]");
        assert_eq!(e.exit, 2);
    }

    #[test]
    fn tilde_shortens_the_home_directory_only() {
        let env: Vars = [("HOME".to_owned(), "/home/a/".to_owned())].into();
        assert_eq!(tilde("/home/a/bin/cy", &env), "~/bin/cy");
        assert_eq!(tilde("/home/ab/cy", &env), "/home/ab/cy");
    }
}
