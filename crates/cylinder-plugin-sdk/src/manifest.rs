//! `cylinder-plugin.toml`: what a plugin provides, injects, listens to and registers.
//!
//! The host builds every registration from the manifest without starting the plugin. Values are
//! plain TOML; nothing is evaluated.
//!
//! ```toml
//! name = "greeter"
//! version = "1.0.0"
//! command = ["python3", "-I", "-u", "plugin.py"]   # relative to the plugin directory
//! provides = ["greeter"]
//! inject = ["state"]
//! dispatch = ["sample/ping"]
//! intents = ["writes shared/greetings in state"]
//!
//! [[listen]]
//! event = "render/output"
//! mode = "waterfall"
//!
//! [commands.hello]
//! description = "Say hello"
//!
//! [guard]                            # asked about every new request; can refuse or tighten it
//! description = "No greetings at night"
//!
//! [providers.greeter]                # a kind: capabilities `greeter:<resource>#<access>`
//! per = "run"                        # when it hands out access: "run", "grant" or "command"
//! revocable = true                   # false: what it hands out cannot be taken back
//! secrets = ["api_token"]            # the other system's secrets it needs, by name
//!
//! [providers.greeter.access.greet]   # one entry per access
//! words = "Greet people in {resource}"  # for the approval screen
//! reach = "write"                    # "read", "write" or "admin"
//! lowest = "strong"                  # never granted below this level: "word" or "strong"
//! variables = ["GREETER_KEY"]        # what a run receives
//! files = ["greeter.json"]
//! comes_along = false                # true: allowed exactly with another access of its resource
//!
//! [compensators."greeter.cleanup"]   # kinds are prefixed with the plugin name
//! version = 1
//! payload = { item = "string", count = "integer?" }
//!
//! [config]                           # fields of [plugins.greeter.config]
//! greeting = "string?"
//! ```
//!
//! A script plugin (`kind = "script"`) maps operations to scripts instead of running a protocol
//! process: `[guard] run`, `[providers.<name>] issue` and `revoke`, `[[listen]] run` (emit and
//! parallel only) and `[commands.<name>] run`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::protocol::{Listen, Mode, PROTOCOL_VERSION, SUPPORTED, Wired};

/// The manifest file name inside a plugin directory.
pub const MANIFEST_FILE: &str = "cylinder-plugin.toml";

/// The optional SSH signature over the plugin's tree hash.
pub const SIGNATURE_FILE: &str = "cylinder-plugin.sig";

/// The version of a provider's implicit revoke kind.
pub const PROVIDER_KIND_VERSION: u32 = 1;

/// A manifest problem, located by file, key path and line where known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError {
    /// The manifest file (or label).
    pub file: Option<String>,
    /// The 1-based line, for syntax errors.
    pub line: Option<usize>,
    /// The dotted key path, such as `listen.0.mode`.
    pub path: String,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.file, self.line) {
            (Some(file), Some(line)) => write!(f, "{file}:{line}: ")?,
            (Some(file), None) => write!(f, "{file}: ")?,
            _ => {}
        }
        if !self.path.is_empty() {
            write!(f, "`{}`: ", self.path)?;
        }
        f.write_str(&self.message)
    }
}

impl std::error::Error for ManifestError {}

/// How the host runs the plugin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// An executable speaking the protocol.
    #[default]
    Process,
    /// Scripts the host runs on the plugin's behalf.
    Script,
}

/// A field type in [`Fields`]: one of `string`, `integer`, `number`, `boolean`, `array`,
/// `object` or `any`; a trailing `?` makes the field optional.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    /// A JSON string.
    String,
    /// A JSON integer.
    Integer,
    /// Any JSON number.
    Number,
    /// `true` or `false`.
    Boolean,
    /// A JSON array.
    Array,
    /// A JSON object.
    Object,
    /// Any value.
    Any,
}

impl FieldType {
    fn parse(s: &str) -> Option<(Self, bool)> {
        let (name, optional) = match s.strip_suffix('?') {
            Some(name) => (name, true),
            None => (s, false),
        };
        let t = match name {
            "string" => Self::String,
            "integer" => Self::Integer,
            "number" => Self::Number,
            "boolean" => Self::Boolean,
            "array" => Self::Array,
            "object" => Self::Object,
            "any" => Self::Any,
            _ => return None,
        };
        Some((t, optional))
    }

    fn matches(self, v: &Value) -> bool {
        match self {
            Self::String => v.is_string(),
            Self::Integer => v.is_i64() || v.is_u64(),
            Self::Number => v.is_number(),
            Self::Boolean => v.is_boolean(),
            Self::Array => v.is_array(),
            Self::Object => v.is_object(),
            Self::Any => true,
        }
    }
}

/// A flat record shape: field name → type. Unknown fields are refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Fields(pub BTreeMap<String, String>);

impl Fields {
    /// Checks every type name.
    ///
    /// # Errors
    ///
    /// `(field, message)` for the first unknown type.
    pub fn check(&self) -> Result<(), (String, String)> {
        for (name, t) in &self.0 {
            if FieldType::parse(t).is_none() {
                return Err((
                    name.clone(),
                    format!(
                        "unknown type `{t}` (expected string, integer, number, boolean, array, \
                         object or any, optionally followed by `?`)"
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Validates `value` (an object; `null` reads as `{}`) against the fields.
    ///
    /// # Errors
    ///
    /// The first unknown, missing or mistyped field.
    pub fn validate(&self, value: &Value) -> Result<(), String> {
        let empty = serde_json::Map::new();
        let map = match value {
            Value::Null => &empty,
            Value::Object(map) => map,
            other => return Err(format!("expected an object, found {}", type_name(other))),
        };
        for key in map.keys() {
            if !self.0.contains_key(key) {
                return Err(format!("unknown field `{key}`"));
            }
        }
        for (name, t) in &self.0 {
            let (t, optional) = FieldType::parse(t).unwrap_or((FieldType::Any, true));
            match map.get(name) {
                None | Some(Value::Null) if optional => {}
                None => return Err(format!("missing field `{name}`")),
                Some(v) if !t.matches(v) => {
                    return Err(format!(
                        "field `{name}` must be {}, found {}",
                        self.0[name].trim_end_matches('?'),
                        type_name(v)
                    ));
                }
                Some(_) => {}
            }
        }
        Ok(())
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "an integer",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

/// One `[[listen]]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListenDecl {
    /// The event name.
    pub event: String,
    /// The event's mode; must match the host's.
    pub mode: Mode,
    /// Script plugins: the script to run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

/// One `[commands.<name>]` entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommandDecl {
    /// One line for help output.
    #[serde(default)]
    pub description: String,
    /// Script plugins: the script to run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

/// When a kind hands out access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Per {
    /// For each `cy run`, taken back when it exits. The only way to deliver variables and files.
    Run,
    /// Once, when the grant becomes active, taken back when it ends.
    Grant,
    /// Never: the job calls the plugin's own command.
    Command,
}

impl fmt::Display for Per {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Run => "run",
            Self::Grant => "grant",
            Self::Command => "command",
        })
    }
}

/// How far an access reaches at the other system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Reach {
    /// It reads.
    Read,
    /// It changes things.
    Write,
    /// It administers things.
    Admin,
}

impl Reach {
    /// The lowercase name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Admin => "admin",
        }
    }
}

/// A level no request for an access goes below. It raises what the owner's rules say and never
/// lowers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Lowest {
    /// An orchestrator or the owner decides.
    Word,
    /// Only the owner decides.
    Strong,
}

impl Lowest {
    /// The lowercase name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Word => "word",
            Self::Strong => "strong",
        }
    }
}

/// One `[providers.<name>.access.<access>]` entry: the capability `<name>:<resource>#<access>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AccessDecl {
    /// What it allows, for the approval screen: one plain line of at most 120 characters, in which
    /// `{resource}` stands for the resource. cylinder puts `Plugin <name>:` before it.
    pub words: String,
    /// How far it reaches.
    pub reach: Reach,
    /// The level it is never granted below.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lowest: Option<Lowest>,
    /// The environment variables a run receives.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<String>,
    /// The files a run receives, by plain name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Whether it is allowed exactly when another access of its resource is, instead of being one
    /// an approver can leave out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub comes_along: bool,
}

/// One `[providers.<name>]` entry: a kind, which stands behind `<name>:<resource>#<access>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderDecl {
    /// One line for diagnostics.
    #[serde(default)]
    pub description: String,
    /// When it hands out access; `run` when it delivers variables or files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per: Option<Per>,
    /// Whether what it hands out can be taken back.
    #[serde(default = "yes")]
    pub revocable: bool,
    /// The secrets of the other system it needs, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<String>,
    /// Its accesses.
    #[serde(default)]
    pub access: BTreeMap<String, AccessDecl>,
    /// Script plugins: the issue script.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
    /// Script plugins: the revoke script (the kind's take-back step).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoke: Option<String>,
}

fn yes() -> bool {
    true
}

impl ProviderDecl {
    /// When it hands out access.
    #[must_use]
    pub fn per(&self) -> Per {
        self.per.unwrap_or(Per::Run)
    }

    /// Whether the host asks it to take back what it handed out.
    #[must_use]
    pub fn takes_back(&self) -> bool {
        self.revocable && self.per() != Per::Command
    }
}

/// The `[guard]` table: the plugin is asked about every new request and may only make the answer
/// stricter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GuardDecl {
    /// What it refuses or tightens, one line, shown when the plugin is installed.
    #[serde(default)]
    pub description: String,
    /// Script plugins: the script to run. It gets the request as JSON on standard input and
    /// prints its answer as one JSON object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

/// One `[compensators."<kind>"]` entry: a durable-effect kind the plugin journals and undoes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompensatorDecl {
    /// The payload version.
    #[serde(default = "one")]
    pub version: u32,
    /// The payload's fields.
    #[serde(default)]
    pub payload: Fields,
}

fn one() -> u32 {
    1
}

fn protocol_default() -> String {
    PROTOCOL_VERSION.to_owned()
}

/// A plugin manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// The plugin name: `[a-z0-9-]+`, at most 64 characters.
    pub name: String,
    /// The plugin's version.
    pub version: String,
    /// `process` (default) or `script`.
    #[serde(default)]
    pub kind: Kind,
    /// The protocol version the plugin speaks.
    #[serde(default = "protocol_default")]
    pub protocol: String,
    /// One line about the plugin.
    #[serde(default)]
    pub description: String,
    /// Who wrote it.
    #[serde(default)]
    pub author: String,
    /// Process plugins: the command line; a first element starting with `./` is relative to the
    /// plugin directory, otherwise it is looked up on `PATH`.
    #[serde(default)]
    pub command: Vec<String>,
    /// Services the plugin provides.
    #[serde(default)]
    pub provides: Vec<String>,
    /// Services the plugin needs before it can start.
    #[serde(default)]
    pub inject: Vec<String>,
    /// Services the plugin may call when present.
    #[serde(default)]
    pub optional_inject: Vec<String>,
    /// Events the plugin may dispatch.
    #[serde(default)]
    pub dispatch: Vec<String>,
    /// Events the plugin listens to.
    #[serde(default)]
    pub listen: Vec<ListenDecl>,
    /// Commands the plugin adds to `cy`.
    #[serde(default)]
    pub commands: BTreeMap<String, CommandDecl>,
    /// The plugin's guard, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<GuardDecl>,
    /// Capability providers.
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderDecl>,
    /// Durable-effect kinds the plugin journals itself.
    #[serde(default)]
    pub compensators: BTreeMap<String, CompensatorDecl>,
    /// The fields of the plugin's config.
    #[serde(default)]
    pub config: Fields,
    /// What the plugin says it does (informative, shown and diffed, never enforced).
    #[serde(default)]
    pub intents: Vec<String>,
}

/// The longest guard description and guard reason, in characters.
pub const MAX_LINE: usize = 200;

/// The longest words of an access, in characters.
pub const MAX_WORDS: usize = 120;

/// What stands for the resource in the words of an access.
pub const RESOURCE: &str = "{resource}";

/// Variables no plugin may hand to a run: cylinder sets them or programs rely on them.
pub const RESERVED_VARIABLES: [&str; 10] = [
    "PATH",
    "HOME",
    "SHELL",
    "TMPDIR",
    "USER",
    "LOGNAME",
    "IFS",
    "ENV",
    "BASH_ENV",
    "GITHUB_TOKEN",
];

/// Beginnings of variable names no plugin may use: cylinder's own, those of git and gh, and the
/// dynamic loaders'.
pub const RESERVED_VARIABLE_PREFIXES: [&str; 6] =
    ["CYLINDER_", "CY_", "GIT_", "GH_", "LD_", "DYLD_"];

/// Why `name` cannot be a variable a run receives from a plugin, if it cannot.
#[must_use]
pub fn variable_problem(name: &str) -> Option<&'static str> {
    let shaped = name.len() <= 128
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_uppercase() || b == b'_')
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    if !shaped {
        return Some("is not a variable name: expected [A-Z_][A-Z0-9_]*, at most 128 characters");
    }
    let reserved = RESERVED_VARIABLES.contains(&name)
        || RESERVED_VARIABLE_PREFIXES
            .iter()
            .any(|p| name.starts_with(p));
    reserved.then_some("is reserved: cylinder sets it or programs rely on it")
}

/// Whether `name` is a plain file name: `[A-Za-z0-9._-]`, not starting with a dot, at most 64
/// characters. It holds no separator, so it stays in the run's directory.
#[must_use]
pub fn is_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Whether `s` can stand behind the `#` of a capability: `[a-z0-9-]+`, optionally `=` and another
/// such word.
fn is_access(s: &str) -> bool {
    let word = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    match s.split_once('=') {
        Some((name, value)) => word(name) && word(value),
        None => word(s),
    }
}

/// Whether `s` may stand in cylinder's own sentences as a version: `[A-Za-z0-9.+_-]`, at most 64
/// characters.
fn is_version(s: &str) -> bool {
    s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'_' | b'-'))
}

/// Why `words` cannot be the words of an access, if they cannot.
fn words_problem(words: &str) -> Option<String> {
    if !is_plain_line(words) || words.chars().count() > MAX_WORDS {
        return Some(format!(
            "must be one plain line of at most {MAX_WORDS} characters"
        ));
    }
    words
        .replace(RESOURCE, "")
        .contains(['{', '}'])
        .then(|| format!("may hold no placeholder but `{RESOURCE}`"))
}

/// Whether `s` is one plain line of at most [`MAX_LINE`] characters: something to read in it, and
/// no line break, control character, change of writing direction or invisible character.
#[must_use]
pub fn is_plain_line(s: &str) -> bool {
    let refused = |c: char| {
        c.is_control()
            || matches!(c,
                '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}'
                | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
    };
    s.trim() == s
        && s.chars().any(char::is_alphanumeric)
        && s.chars().count() <= MAX_LINE
        && !s.chars().any(refused)
}

fn is_word(s: &str, extra: &[u8]) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes().enumerate().all(|(i, b)| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || (i > 0 && extra.contains(&b))
        })
}

/// Whether `s` is a valid service or event name: `[a-z0-9][a-z0-9._/-]*`.
#[must_use]
pub fn is_name(s: &str) -> bool {
    is_word(s, b"._/-")
}

/// Whether `s` is a valid plugin or provider name: `[a-z0-9][a-z0-9-]*`, at most 64 characters.
#[must_use]
pub fn is_plugin_name(s: &str) -> bool {
    s.len() <= 64 && is_word(s, b"-")
}

/// Checks one access of a kind, which stands at `path`.
fn validate_access(path: &str, access: &str, a: &AccessDecl) -> Result<(), (String, String)> {
    let err = |path: String, message: String| Err((path, message));
    if !is_access(access) {
        return err(
            path.to_owned(),
            format!("`{access}` must be [a-z0-9-]+ or name=value"),
        );
    }
    if let Some(problem) = words_problem(&a.words) {
        return err(format!("{path}.words"), problem);
    }
    let mut seen = BTreeSet::new();
    for (i, v) in a.variables.iter().enumerate() {
        if let Some(problem) = variable_problem(v) {
            return err(format!("{path}.variables.{i}"), format!("`{v}` {problem}"));
        }
        if !seen.insert(v) {
            return err(
                format!("{path}.variables.{i}"),
                format!("`{v}` is listed twice"),
            );
        }
    }
    for (i, f) in a.files.iter().enumerate() {
        if !is_file_name(f) {
            return err(
                format!("{path}.files.{i}"),
                format!("`{f}` is not a plain file name ([A-Za-z0-9._-], no leading dot)"),
            );
        }
        if !seen.insert(f) {
            return err(
                format!("{path}.files.{i}"),
                format!("`{f}` is listed twice"),
            );
        }
    }
    Ok(())
}

/// Checks the kind `name`.
fn validate_provider(name: &str, p: &ProviderDecl, script: bool) -> Result<(), (String, String)> {
    let path = format!("providers.{name}");
    let err = |path: String, message: String| Err((path, message));
    if !is_plugin_name(name) {
        return err(path, format!("`{name}` must be [a-z0-9-]+"));
    }
    if p.access.is_empty() {
        return err(
            path,
            format!("the kind `{name}` declares no access: add `[providers.{name}.access.<name>]`"),
        );
    }
    for (access, a) in &p.access {
        validate_access(&format!("{path}.access.{access}"), access, a)?;
    }
    let delivers = p
        .access
        .values()
        .any(|a| !a.variables.is_empty() || !a.files.is_empty());
    match p.per {
        Some(per @ (Per::Grant | Per::Command)) if delivers => {
            return err(
                format!("{path}.per"),
                format!(
                    "the kind `{name}` hands out access per {per}, and only a run receives \
                     variables and files"
                ),
            );
        }
        None if !delivers => {
            return err(
                format!("{path}.per"),
                format!(
                    "the kind `{name}` must say when it hands out access: \"run\", \"grant\" or \
                     \"command\""
                ),
            );
        }
        _ => {}
    }
    let mut seen = BTreeSet::new();
    for (i, secret) in p.secrets.iter().enumerate() {
        if !is_word(secret, b"_-") {
            return err(
                format!("{path}.secrets.{i}"),
                format!("`{secret}` must be [a-z0-9][a-z0-9_-]*"),
            );
        }
        if !seen.insert(secret) {
            return err(
                format!("{path}.secrets.{i}"),
                format!("`{secret}` is listed twice"),
            );
        }
    }
    let needs = (script && p.per() != Per::Command, script && p.takes_back());
    match (needs, &p.issue, &p.revoke) {
        ((true, _), None, _) => err(path, "script kinds need `issue`".to_owned()),
        ((_, true), _, None) => err(
            path,
            "script kinds need `revoke`, or `revocable = false`".to_owned(),
        ),
        ((false, _), Some(_), _) | ((_, false), _, Some(_)) => err(
            path,
            if script {
                "it has a script that is never run: `issue` is for kinds per run or grant, and \
                 `revoke` for those that can take access back"
                    .to_owned()
            } else {
                "`issue` and `revoke` are only for script plugins".to_owned()
            },
        ),
        _ => Ok(()),
    }
}

impl Manifest {
    /// Parses and validates a manifest.
    ///
    /// # Errors
    ///
    /// A syntax error with its line, or the first invalid key.
    pub fn parse(text: &str, file: &str) -> Result<Self, ManifestError> {
        let manifest: Self = toml::from_str(text).map_err(|e| ManifestError {
            file: Some(file.to_owned()),
            line: e
                .span()
                .map(|s| text[..s.start.min(text.len())].matches('\n').count() + 1),
            path: String::new(),
            message: e.message().to_owned(),
        })?;
        manifest
            .validate()
            .map_err(|(path, message)| ManifestError {
                file: Some(file.to_owned()),
                line: None,
                path,
                message,
            })?;
        Ok(manifest)
    }

    /// Reads `<dir>/cylinder-plugin.toml`.
    ///
    /// # Errors
    ///
    /// An unreadable file or an invalid manifest.
    pub fn read(dir: &std::path::Path) -> Result<Self, ManifestError> {
        let path = dir.join(MANIFEST_FILE);
        let file = path.display().to_string();
        let text = std::fs::read_to_string(&path).map_err(|e| ManifestError {
            file: Some(file.clone()),
            line: None,
            path: String::new(),
            message: e.to_string(),
        })?;
        Self::parse(&text, &file)
    }

    /// Validates names, kinds and the rules of script plugins.
    ///
    /// # Errors
    ///
    /// `(key path, message)` for the first problem.
    #[expect(
        clippy::too_many_lines,
        reason = "one list of checks, in the order the manifest is written"
    )]
    pub fn validate(&self) -> Result<(), (String, String)> {
        let err = |path: &str, message: String| Err((path.to_owned(), message));
        if !is_plugin_name(&self.name) {
            return err("name", format!("`{}` must be [a-z0-9-]+", self.name));
        }
        if self.version.trim().is_empty() {
            return err("version", "must not be empty".to_owned());
        }
        if !SUPPORTED.contains(&self.protocol.as_str()) {
            return err(
                "protocol",
                format!(
                    "`{}` is not supported (supported: {})",
                    self.protocol,
                    SUPPORTED.join(", ")
                ),
            );
        }
        for (key, list) in [
            ("provides", &self.provides),
            ("inject", &self.inject),
            ("optional_inject", &self.optional_inject),
            ("dispatch", &self.dispatch),
        ] {
            let mut seen = BTreeSet::new();
            for (i, name) in list.iter().enumerate() {
                if !is_name(name) {
                    return err(
                        &format!("{key}.{i}"),
                        format!("`{name}` must be [a-z0-9][a-z0-9._/-]*"),
                    );
                }
                if !seen.insert(name) {
                    return err(&format!("{key}.{i}"), format!("`{name}` is listed twice"));
                }
            }
        }
        let script = self.kind == Kind::Script;
        let mut listened = BTreeSet::new();
        for (i, l) in self.listen.iter().enumerate() {
            let path = format!("listen.{i}");
            if !is_name(&l.event) {
                return err(
                    &format!("{path}.event"),
                    format!("`{}` must be [a-z0-9][a-z0-9._/-]*", l.event),
                );
            }
            if !listened.insert(&l.event) {
                return err(
                    &format!("{path}.event"),
                    format!("`{}` is listened to twice", l.event),
                );
            }
            if !l.mode.bridgeable() {
                return err(
                    &format!("{path}.mode"),
                    format!(
                        "`{}` is a synchronous `bail` event; bail listeners cannot run in a \
                         plugin process",
                        l.event
                    ),
                );
            }
            match (script, &l.run) {
                (true, None) => {
                    return err(
                        &format!("{path}.run"),
                        "script listeners need `run`".to_owned(),
                    );
                }
                (true, Some(_)) if !matches!(l.mode, Mode::Emit | Mode::Parallel) => {
                    return err(
                        &format!("{path}.mode"),
                        format!(
                            "script listeners support only emit and parallel; a `{}` listener \
                             needs the full protocol (an SDK)",
                            l.mode
                        ),
                    );
                }
                (false, Some(_)) => {
                    return err(
                        &format!("{path}.run"),
                        "`run` is only for script plugins".to_owned(),
                    );
                }
                _ => {}
            }
        }
        for (name, c) in &self.commands {
            let path = format!("commands.{name}");
            if !is_plugin_name(name) || name.starts_with(|c: char| c.is_ascii_digit()) {
                return err(&path, format!("`{name}` must be [a-z][a-z0-9-]*"));
            }
            match (script, &c.run) {
                (true, None) => return err(&format!("{path}.run"), "needs `run`".to_owned()),
                (false, Some(_)) => {
                    return err(
                        &format!("{path}.run"),
                        "`run` is only for script plugins".to_owned(),
                    );
                }
                _ => {}
            }
        }
        if let Some(guard) = &self.guard
            && !guard.description.is_empty()
            && !is_plain_line(&guard.description)
        {
            return err(
                "guard.description",
                format!("must be one plain line of at most {MAX_LINE} characters"),
            );
        }
        match (script, self.guard.as_ref().map(|g| &g.run)) {
            (true, Some(None)) => return err("guard.run", "needs `run`".to_owned()),
            (false, Some(Some(_))) => {
                return err("guard.run", "`run` is only for script plugins".to_owned());
            }
            _ => {}
        }
        if !self.providers.is_empty() && !is_version(&self.version) {
            return err(
                "version",
                "must be [A-Za-z0-9.+_-], at most 64 characters, in a plugin with kinds".to_owned(),
            );
        }
        for (name, p) in &self.providers {
            validate_provider(name, p, script)?;
        }
        for (kind, c) in &self.compensators {
            let path = format!("compensators.{kind}");
            if !is_word(kind, b"._-") || !kind.starts_with(&format!("{}.", self.name)) {
                return err(
                    &path,
                    format!(
                        "`{kind}` must be [a-z0-9._-]+ and start with `{}.`",
                        self.name
                    ),
                );
            }
            if self
                .providers
                .keys()
                .any(|p| self.provider_kind(p) == *kind)
            {
                return err(&path, format!("`{kind}` is reserved for a provider"));
            }
            if c.version == 0 {
                return err(&format!("{path}.version"), "must be at least 1".to_owned());
            }
            c.payload
                .check()
                .map_err(|(f, m)| (format!("{path}.payload.{f}"), m))?;
        }
        self.config
            .check()
            .map_err(|(f, m)| (format!("config.{f}"), m))?;
        if script {
            for (key, empty) in [
                ("command", self.command.is_empty()),
                ("provides", self.provides.is_empty()),
                ("inject", self.inject.is_empty()),
                ("optional_inject", self.optional_inject.is_empty()),
                ("dispatch", self.dispatch.is_empty()),
                ("compensators", self.compensators.is_empty()),
            ] {
                if !empty {
                    return err(
                        key,
                        format!("script plugins cannot declare `{key}`; use the full protocol"),
                    );
                }
            }
        } else if self.command.is_empty() || self.command[0].is_empty() {
            return err("command", "process plugins need a command line".to_owned());
        }
        Ok(())
    }

    /// The journal kind of what a provider hands out: its take-back step is called for it.
    #[must_use]
    pub fn provider_kind(&self, provider: &str) -> String {
        format!("{}.{provider}.revoke", self.name)
    }

    /// Every compensator kind with its version and payload fields, explicit and implicit.
    #[must_use]
    pub fn kinds(&self) -> BTreeMap<String, (u32, Fields)> {
        let mut out: BTreeMap<String, (u32, Fields)> = self
            .compensators
            .iter()
            .map(|(k, c)| (k.clone(), (c.version, c.payload.clone())))
            .collect();
        for (provider, _) in self.providers.iter().filter(|(_, p)| p.takes_back()) {
            out.insert(
                self.provider_kind(provider),
                (PROVIDER_KIND_VERSION, provider_payload()),
            );
        }
        out
    }

    /// What the host wires for this manifest.
    #[must_use]
    pub fn wired(&self) -> Wired {
        Wired {
            services: self.provides.clone(),
            listen: self
                .listen
                .iter()
                .map(|l| Listen {
                    event: l.event.clone(),
                    mode: l.mode,
                })
                .collect(),
            commands: self.commands.keys().cloned().collect(),
            providers: self.providers.keys().cloned().collect(),
            compensators: self.kinds().into_keys().collect(),
            guard: self.guard.is_some(),
        }
    }

    /// The manifest as display lines (`key: value`), for install prompts.
    #[must_use]
    pub fn summary(&self) -> Vec<(String, String)> {
        let list = |v: &[String]| {
            if v.is_empty() {
                "none".to_owned()
            } else {
                v.join(", ")
            }
        };
        let mut out = vec![
            ("name".to_owned(), self.name.clone()),
            ("version".to_owned(), self.version.clone()),
            (
                "kind".to_owned(),
                match self.kind {
                    Kind::Process => "process".to_owned(),
                    Kind::Script => "script".to_owned(),
                },
            ),
            ("command".to_owned(), self.command.join(" ")),
            ("provides".to_owned(), list(&self.provides)),
            ("inject".to_owned(), list(&self.inject)),
            ("listen".to_owned(), list(&listen_lines(self))),
            ("dispatch".to_owned(), list(&self.dispatch)),
            (
                "commands".to_owned(),
                list(&self.commands.keys().cloned().collect::<Vec<_>>()),
            ),
            ("guard".to_owned(), guard_line(self)),
            (
                "kinds".to_owned(),
                list(&self.providers.keys().cloned().collect::<Vec<_>>()),
            ),
        ];
        out.extend(kind_lines(self));
        out.push((
            "compensators".to_owned(),
            list(&self.kinds().into_keys().collect::<Vec<_>>()),
        ));
        out.push(("intents".to_owned(), list(&self.intents)));
        out
    }
}

/// The payload of a provider's implicit revoke kind: the capability, and the `cy run` it was handed
/// to when it was for one run.
#[must_use]
pub fn provider_payload() -> Fields {
    Fields(BTreeMap::from([
        ("capability".to_owned(), "string".to_owned()),
        ("run".to_owned(), "string?".to_owned()),
    ]))
}

/// What a person approves with each kind of `m`: one line for the kind and one per access, as
/// `(key, text)`. The words are in quotes, because the author of the plugin wrote them.
fn kind_lines(m: &Manifest) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, p) in &m.providers {
        let mut line = match p.per() {
            Per::Run => "hands out access for each run".to_owned(),
            Per::Grant => "gives access while a grant is active".to_owned(),
            Per::Command => "gives access only inside its own command".to_owned(),
        };
        if p.per() != Per::Command {
            line.push_str(if p.revocable {
                " and takes it back"
            } else {
                "; it CANNOT take it back"
            });
        }
        if !p.secrets.is_empty() {
            line.push_str("; needs your secret ");
            line.push_str(&p.secrets.join(", "));
        }
        out.push((format!("kind {name}"), line));
        for (access, a) in &p.access {
            let mut line = format!("{:?}; {} access", a.words, a.reach.as_str());
            if let Some(lowest) = a.lowest {
                line.push_str("; at least ");
                line.push_str(lowest.as_str());
            }
            let gets: Vec<&str> = a
                .variables
                .iter()
                .chain(&a.files)
                .map(String::as_str)
                .collect();
            if !gets.is_empty() {
                line.push_str("; a run receives ");
                line.push_str(&gets.join(", "));
            }
            if a.comes_along {
                line.push_str("; comes along with the others of its resource");
            }
            out.push((format!("kind {name}#{access}"), line));
        }
    }
    out
}

fn kind_texts(m: &Manifest) -> Vec<String> {
    let lines = kind_lines(m).into_iter();
    lines.map(|(key, text)| format!("{key}: {text}")).collect()
}

fn guard_line(m: &Manifest) -> String {
    m.guard.as_ref().map_or_else(
        || "none".to_owned(),
        |g| {
            let says = if g.description.is_empty() {
                String::new()
            } else {
                format!(": {}", g.description)
            };
            format!(
                "asked about every new request, and can refuse it or make it stricter; when it \
                 fails, the request is refused{says}"
            )
        },
    )
}

fn listen_lines(m: &Manifest) -> Vec<String> {
    m.listen
        .iter()
        .map(|l| format!("{} ({})", l.event, l.mode))
        .collect()
}

/// One difference between two manifests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Change {
    /// The manifest key, such as `listen`.
    pub field: String,
    /// `added`, `removed` or `changed`.
    pub change: String,
    /// The item (or `old -> new` for a change).
    pub value: String,
}

/// What changed from `old` to `new`, in key order, for upgrade prompts.
#[must_use]
pub fn diff(old: &Manifest, new: &Manifest) -> Vec<Change> {
    let mut out = Vec::new();
    let mut scalar = |field: &str, a: String, b: String| {
        if a != b {
            out.push(Change {
                field: field.to_owned(),
                change: "changed".to_owned(),
                value: format!("{a} -> {b}"),
            });
        }
    };
    scalar("version", old.version.clone(), new.version.clone());
    scalar("kind", format!("{:?}", old.kind), format!("{:?}", new.kind));
    scalar("command", old.command.join(" "), new.command.join(" "));
    let kinds = |m: &Manifest| {
        m.kinds()
            .into_iter()
            .map(|(k, (v, _))| format!("{k} (v{v})"))
            .collect::<Vec<_>>()
    };
    let guard = |m: &Manifest| m.guard.iter().map(|_| guard_line(m)).collect::<Vec<_>>();
    let sets: [(&str, Vec<String>, Vec<String>); 11] = [
        ("provides", old.provides.clone(), new.provides.clone()),
        ("inject", old.inject.clone(), new.inject.clone()),
        (
            "optional_inject",
            old.optional_inject.clone(),
            new.optional_inject.clone(),
        ),
        ("dispatch", old.dispatch.clone(), new.dispatch.clone()),
        ("listen", listen_lines(old), listen_lines(new)),
        (
            "commands",
            old.commands.keys().cloned().collect(),
            new.commands.keys().cloned().collect(),
        ),
        ("guard", guard(old), guard(new)),
        ("kinds", kind_texts(old), kind_texts(new)),
        ("compensators", kinds(old), kinds(new)),
        (
            "config",
            old.config
                .0
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect(),
            new.config
                .0
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect(),
        ),
        ("intents", old.intents.clone(), new.intents.clone()),
    ];
    for (field, a, b) in sets {
        let a: BTreeSet<String> = a.into_iter().collect();
        let b: BTreeSet<String> = b.into_iter().collect();
        for removed in a.difference(&b) {
            out.push(Change {
                field: field.to_owned(),
                change: "removed".to_owned(),
                value: removed.clone(),
            });
        }
        for added in b.difference(&a) {
            out.push(Change {
                field: field.to_owned(),
                change: "added".to_owned(),
                value: added.clone(),
            });
        }
    }
    out
}
