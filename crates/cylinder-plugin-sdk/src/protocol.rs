//! Protocol version, method names, error codes and message types.
//!
//! Every message travels as a JSON-RPC 2.0 request, notification or response, one per line.
//! Keys are `snake_case`. The host offers [`SUPPORTED`] at `initialize`; the plugin answers with
//! the one it speaks.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The protocol version this crate speaks.
pub const PROTOCOL_VERSION: &str = "cylinder-plugin/1";

/// Every version the host offers, newest first.
pub const SUPPORTED: &[&str] = &[PROTOCOL_VERSION];

/// Method names. Host-to-plugin first, then plugin-to-host.
pub mod method {
    /// Host → plugin request: version negotiation and the validated config.
    pub const INITIALIZE: &str = "initialize";
    /// Host → plugin request: finish and exit.
    pub const SHUTDOWN: &str = "shutdown";
    /// Host → plugin request: a call on a service the plugin provides.
    pub const SERVICE_CALL: &str = "service/call";
    /// Host → plugin notification: an `emit` event (fire-and-forget).
    pub const EVENT_EMIT: &str = "event/emit";
    /// Host → plugin request: a `parallel` event.
    pub const EVENT_PARALLEL: &str = "event/parallel";
    /// Host → plugin request: a `serial` event; a non-null result stops dispatch.
    pub const EVENT_SERIAL: &str = "event/serial";
    /// Host → plugin request: a `waterfall` event with a single-use `next` token.
    pub const EVENT_WATERFALL: &str = "event/waterfall";
    /// Host → plugin request: run a command the plugin registered.
    pub const COMMAND_RUN: &str = "command/run";
    /// Host → plugin request: hand out access for a capability of the plugin's kind.
    pub const PROVIDER_ISSUE: &str = "provider/issue";
    /// Host → plugin request: undo a durable effect of a kind the plugin declares.
    pub const COMPENSATE: &str = "compensate";
    /// Host → plugin request: judge a new request (plugins with a `[guard]` only).
    pub const GUARD_REVIEW: &str = "guard/review";

    /// Plugin → host request: call a service the plugin injects.
    pub const HOST_CALL: &str = "host/call";
    /// Plugin → host request: delegate a waterfall to the rest of the chain.
    pub const NEXT_INVOKE: &str = "next/invoke";
    /// Plugin → host request: dispatch an event the plugin declares.
    pub const EVENT_DISPATCH: &str = "event/dispatch";
    /// Plugin → host request: confirm a registration (refused unless the manifest declares it).
    pub const REGISTER: &str = "register";
    /// Plugin → host notification: a log line for the host's diagnostics.
    pub const LOG: &str = "log";

    /// Every host → plugin method.
    pub const TO_PLUGIN: &[&str] = &[
        INITIALIZE,
        SHUTDOWN,
        SERVICE_CALL,
        EVENT_EMIT,
        EVENT_PARALLEL,
        EVENT_SERIAL,
        EVENT_WATERFALL,
        COMMAND_RUN,
        PROVIDER_ISSUE,
        COMPENSATE,
        GUARD_REVIEW,
    ];

    /// Every plugin → host method.
    pub const TO_HOST: &[&str] = &[HOST_CALL, NEXT_INVOKE, EVENT_DISPATCH, REGISTER, LOG];
}

/// Error codes. The JSON-RPC 2.0 standard ones, then the protocol's own.
pub mod code {
    /// Invalid JSON.
    pub const PARSE_ERROR: i64 = -32700;
    /// Not a valid request object.
    pub const INVALID_REQUEST: i64 = -32600;
    /// No such method.
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// Invalid parameters.
    pub const INVALID_PARAMS: i64 = -32602;
    /// Internal error.
    pub const INTERNAL_ERROR: i64 = -32603;
    /// An unknown or already spent waterfall `next` token.
    pub const NEXT_TOKEN: i64 = -32001;
    /// A call, dispatch or registration the manifest does not declare.
    pub const UNDECLARED: i64 = -32002;
    /// The service is not available in the plugin's scope.
    pub const UNAVAILABLE: i64 = -32003;
    /// The handler on the other side failed.
    pub const HANDLER_FAILED: i64 = -32004;
    /// A host rule refused the request (namespace, payload, kernel).
    pub const REFUSED: i64 = -32005;

    /// Every code with its name, for generated constants.
    pub const ALL: &[(&str, i64)] = &[
        ("PARSE_ERROR", PARSE_ERROR),
        ("INVALID_REQUEST", INVALID_REQUEST),
        ("METHOD_NOT_FOUND", METHOD_NOT_FOUND),
        ("INVALID_PARAMS", INVALID_PARAMS),
        ("INTERNAL_ERROR", INTERNAL_ERROR),
        ("NEXT_TOKEN", NEXT_TOKEN),
        ("UNDECLARED", UNDECLARED),
        ("UNAVAILABLE", UNAVAILABLE),
        ("HANDLER_FAILED", HANDLER_FAILED),
        ("REFUSED", REFUSED),
    ];
}

/// An event's dispatch mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Synchronous notification; across the boundary, fire-and-forget.
    Emit,
    /// Awaited concurrently, no result.
    Parallel,
    /// Awaited in order; the first non-null result stops dispatch.
    Serial,
    /// Synchronous, in order; never bridged to a process.
    Bail,
    /// Around-middleware with a `next` token.
    Waterfall,
}

impl Mode {
    /// Every mode.
    pub const ALL: [Mode; 5] = [
        Mode::Emit,
        Mode::Parallel,
        Mode::Serial,
        Mode::Bail,
        Mode::Waterfall,
    ];

    /// The lowercase name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Emit => "emit",
            Mode::Parallel => "parallel",
            Mode::Serial => "serial",
            Mode::Bail => "bail",
            Mode::Waterfall => "waterfall",
        }
    }

    /// Whether listeners in this mode can live in another process.
    #[must_use]
    pub fn bridgeable(self) -> bool {
        self != Mode::Bail
    }

    /// The host → plugin method that delivers this mode.
    #[must_use]
    pub fn method(self) -> Option<&'static str> {
        match self {
            Mode::Emit => Some(method::EVENT_EMIT),
            Mode::Parallel => Some(method::EVENT_PARALLEL),
            Mode::Serial => Some(method::EVENT_SERIAL),
            Mode::Waterfall => Some(method::EVENT_WATERFALL),
            Mode::Bail => None,
        }
    }
}

impl std::fmt::Display for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One listener as wired by the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Listen {
    /// The event name.
    pub event: String,
    /// Its mode.
    pub mode: Mode,
}

/// What the host wired for the plugin from its manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Wired {
    /// Provided services.
    #[serde(default)]
    pub services: Vec<String>,
    /// Listened events.
    #[serde(default)]
    pub listen: Vec<Listen>,
    /// Commands.
    #[serde(default)]
    pub commands: Vec<String>,
    /// Capability providers.
    #[serde(default)]
    pub providers: Vec<String>,
    /// Compensator kinds.
    #[serde(default)]
    pub compensators: Vec<String>,
    /// Whether the plugin is asked about new requests; left out when it is not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guard: bool,
}

/// `initialize` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InitializeParams {
    /// Versions the host offers, newest first.
    pub protocol_versions: Vec<String>,
    /// The plugin's installed name.
    pub plugin: String,
    /// The plugin's config, validated against its manifest.
    pub config: Value,
    /// What the host registered from the manifest.
    pub wired: Wired,
}

/// `initialize` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InitializeResult {
    /// The version the plugin speaks; must be one the host offered.
    pub protocol_version: String,
}

/// `service/call` and `host/call` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ServiceCallParams {
    /// The service name.
    pub service: String,
    /// The method.
    pub method: String,
    /// Its parameters.
    #[serde(default)]
    pub params: Value,
    /// The calling plugin, when the call comes from one (host → plugin only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<String>,
}

/// `event/emit`, `event/parallel` and `event/serial` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EventParams {
    /// The event name.
    pub event: String,
    /// The event arguments.
    pub args: Value,
}

/// `event/waterfall` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WaterfallParams {
    /// The event name.
    pub event: String,
    /// The event arguments.
    pub args: Value,
    /// The single-use token for `next/invoke`.
    pub next: String,
}

/// `next/invoke` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NextInvokeParams {
    /// The token from `event/waterfall`.
    pub token: String,
    /// The (possibly changed) arguments for the rest of the chain.
    pub args: Value,
}

/// `event/dispatch` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DispatchParams {
    /// The event name; it must be in the manifest's `dispatch` list.
    pub event: String,
    /// The event arguments.
    pub args: Value,
    /// For a waterfall: the inner default's result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
}

/// `command/run` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CommandRunParams {
    /// The command name.
    pub command: String,
    /// The remaining command-line arguments.
    pub args: Vec<String>,
}

/// `command/run` result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CommandRunResult {
    /// The exit status.
    #[serde(default)]
    pub exit: i32,
    /// Text for standard output; the host renders and redacts it.
    #[serde(default)]
    pub output: String,
}

/// A durable fiber as a plugin sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FiberInfo {
    /// The fiber id.
    pub id: String,
    /// The fiber kind (for cylinder, `grant`).
    pub kind: String,
    /// The host's record of it.
    pub record: Value,
}

/// Values that are credentials, by name. They are shown nowhere: `Debug` names them only.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Hidden(pub BTreeMap<String, String>);

impl std::fmt::Debug for Hidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl Hidden {
    /// Whether there is none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The value of `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }
}

/// `provider/issue` parameters: one capability of the plugin's own kind. It names no other
/// capability of the grant and holds no lease or token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProviderIssueParams {
    /// The provider name.
    pub provider: String,
    /// The canonical capability string.
    pub capability: String,
    /// The grant's durable fiber; its record has the `grant`, the job (`subject`) and the `box`.
    pub fiber: FiberInfo,
    /// The `cy run` this is for; `null` for a kind that hands out access per grant.
    #[serde(default)]
    pub run: Option<String>,
    /// When the access ends at the latest, in Unix milliseconds.
    #[serde(default)]
    pub expires_at: Option<i64>,
    /// The secrets the manifest names, for this call only.
    #[serde(default, skip_serializing_if = "Hidden::is_empty")]
    pub secrets: Hidden,
}

/// `provider/issue` result. The host takes it as untrusted data: an unknown field, a name the
/// manifest does not declare for this access or a declared one that is missing fails the issue.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderIssueResult {
    /// The declared variables of the run, with their values.
    #[serde(default, skip_serializing_if = "Hidden::is_empty")]
    pub variables: Hidden,
    /// The declared files of the run, with their contents.
    #[serde(default, skip_serializing_if = "Hidden::is_empty")]
    pub files: Hidden,
    /// What the take-back step will need. It is stored and shown when that step fails, so it must
    /// be no credential (an id at the other system), and never a path.
    #[serde(default)]
    pub handle: Value,
}

/// `compensate` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CompensateParams {
    /// The effect kind.
    pub kind: String,
    /// The effect's row id.
    pub effect_id: i64,
    /// The durable fiber it belongs to.
    pub fiber: FiberInfo,
    /// The host's fixed roots by role.
    pub roots: BTreeMap<String, String>,
    /// The payload version.
    pub version: u32,
    /// The validated payload.
    pub payload: Value,
    /// The commit handle; absent when the writer crashed before committing. Then the plugin has to
    /// find what it handed out by itself, for example by the grant and the run.
    #[serde(default)]
    pub handle: Option<Value>,
    /// The secrets the manifest names for the kind, for this call only.
    #[serde(default, skip_serializing_if = "Hidden::is_empty")]
    pub secrets: Hidden,
}

/// `guard/review` parameters: a request before it is stored, as an approver would see it. It holds
/// no credential. `cy policy check` and `cy doctor` ask too, about requests nobody makes: then
/// `job`, `profile` and `requester_says` are `null`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GuardReviewParams {
    /// The box the request is made on.
    #[serde(rename = "box")]
    pub box_name: String,
    /// Who asks.
    pub requester: GuardRequester,
    /// The job's name.
    pub job: Option<String>,
    /// The profile it was asked with.
    pub profile: Option<String>,
    /// The repositories, `owner/name`.
    pub repos: Vec<String>,
    /// How credentials are minted: `user` or `app-bot`.
    pub mode: String,
    /// The idle lifetime in milliseconds.
    pub idle_ttl_ms: i64,
    /// The longest lifetime in milliseconds.
    pub max_ttl_ms: i64,
    /// What an approval may cover, for a running job's request: `once`, `job`.
    pub scopes: Option<Vec<String>>,
    /// The command a running job named: its own words.
    pub command: Option<Vec<String>>,
    /// What is asked for, with the level it has by the owner's rules and the projects' policies.
    pub capabilities: Vec<GuardCapability>,
    /// What the requester says it wants and why. It is the requester's text: do not trust it.
    pub requester_says: Option<GuardExplanation>,
}

/// Who makes a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GuardRequester {
    /// `orchestrator` or `job`.
    pub role: String,
    /// The agent harness it names.
    pub harness: Option<String>,
    /// The grant of the running job that asks.
    pub parent_grant: Option<String>,
    /// What the box itself saw; `null` where cylinder runs as the agents' own user.
    pub observed: Option<GuardObserved>,
}

/// What a box saw of the caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GuardObserved {
    /// The calling user's id.
    pub uid: u32,
    /// The calling user's name.
    pub user: Option<String>,
    /// How its role was settled: `lease`, `orchestrator` or `env`.
    pub via: String,
}

/// One capability of a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GuardCapability {
    /// The canonical capability string.
    pub capability: String,
    /// Its level so far: `auto`, `word`, `strong` or `deny`.
    pub level: String,
    /// Its labels, sorted.
    pub labels: Vec<String>,
}

/// The requester's words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GuardExplanation {
    /// What it wants to do.
    pub what: String,
    /// Why it needs the access.
    pub why: String,
}

/// `guard/review` result. An empty object is "no objection". A guard can only make a request
/// stricter: what is looser than it was is ignored. An unknown field, a capability the request does
/// not have, a lifetime below five minutes or a reason that is not one plain line is the guard's
/// failure, and refuses the request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GuardReviewResult {
    /// Capability → `word`, `strong` or `deny`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub levels: BTreeMap<String, String>,
    /// A shorter longest lifetime in milliseconds, at least five minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_ttl_ms: Option<i64>,
    /// Why, for the requester and the owner: one plain line of at most 200 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// What a `register` request names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RegisterKind {
    /// An event listener (`mode` required).
    Listen,
    /// A provided service.
    Service,
    /// A command.
    Command,
    /// A capability provider.
    Provider,
    /// A compensator kind.
    Compensator,
}

/// `register` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RegisterParams {
    /// What is registered.
    pub what: RegisterKind,
    /// Its name.
    pub name: String,
    /// The mode, for listeners.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
}

/// `log` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LogParams {
    /// `debug`, `info`, `warn` or `error`.
    pub level: String,
    /// The message.
    pub message: String,
}

/// Parameters of the host's journal service methods (`journal.intent`, `journal.commit`,
/// `journal.abandon`), callable by plugins that inject `journal`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JournalIntentParams {
    /// The durable fiber.
    pub fiber: String,
    /// A kind the plugin declares.
    pub kind: String,
    /// A label for diagnostics.
    pub label: String,
    /// The payload, checked against the declared fields.
    pub payload: Value,
}

/// `journal.commit` / `journal.abandon` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JournalCommitParams {
    /// The intent id `journal.intent` returned.
    pub intent: i64,
    /// The handle (commit only).
    #[serde(default)]
    pub handle: Value,
}
