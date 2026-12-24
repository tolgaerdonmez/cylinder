//! Kinds: capabilities that an installed plugin stands behind.
//!
//! cylinder decides them like its own, asks the plugin to hand the access out for one run or for one
//! grant, checks what comes back as untrusted data, and asks the plugin to take it back.
//!
//! - **Who stands behind what** ([`Kinds`]) comes from the pinned manifests of enabled plugins.
//!   Without a capability that is not cylinder's own, nothing here reads a file.
//! - **What was decided** ([`Offered`]) is stored with the grant, with the hash of the plugin's tree.
//!   Another version of the plugin hands out nothing under it ([`bound`]).
//! - **What was handed out** stands in the journal, on the grant's fiber, before the plugin is asked.
//!   So the end of the grant finds it whatever happened in between, and a `cy` that cannot take it
//!   back does not call the grant ended.
//! - A value a plugin hands out is a [`Secret`] from the moment it is read: it reaches the run and
//!   nothing else.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::Arc;

use cylinder_approval::WordsOf;
use cylinder_core::journal::LiveEffect;
use cylinder_core::{Cause, DynamicKind, FiberRecord, Journal, Runtime, Service, SharedState};
use cylinder_plugin_host::{Host, HostOptions, Installed, fiber_info};
use cylinder_plugin_sdk::manifest::{
    AccessDecl, Lowest, Manifest, PROVIDER_KIND_VERSION, Per, ProviderDecl, RESOURCE, Reach,
    provider_payload, variable_problem,
};
use cylinder_plugin_sdk::protocol::{Hidden, ProviderIssueParams, ProviderIssueResult, method};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::guards::{self, Effect, FAILED, Note};
use super::names::BUILTIN_PROVIDERS;
use super::trust::{self, OwnerConfig, Pin};
use super::{approvals, secrets};
use crate::app::App;
use crate::fsutil;
use crate::grant::Grant;
use crate::kernel::prompt::{Access, sanitize};
use crate::kernel::{Capability, Decision, Verdict};
use crate::output::{CyError, CyResult, EXIT_USAGE};
use crate::redact::{self, Secret};

/// The code of a request for something nobody on this box gives.
pub const NO_PROVIDER: &str = "grant.no_provider";
/// The code of a request for an access the plugin does not declare.
pub const UNKNOWN_ACCESS: &str = "grant.unknown_access";
/// The code of a request in which two capabilities would deliver the same variable or file.
pub const CLASH: &str = "grant.delivers_twice";
/// The code of a step under a grant that was decided for another version of the plugin.
pub const CHANGED: &str = "grant.plugin_changed";
/// The code of a plugin's answer that cylinder does not accept.
pub const ANSWER: &str = "grant.plugin_answer";

/// The longest value a plugin may hand to a run, in bytes.
const MAX_VALUE: usize = 64 * 1024;
/// The longest handle, as JSON, in bytes.
const MAX_HANDLE: usize = 4 * 1024;
/// Values shorter than this may stand in a handle: they are names or ports, not credentials.
const MIN_CREDENTIAL: usize = 8;

/// A capability of a plugin's kind as it was when it was decided. A grant keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offered {
    /// The canonical capability.
    pub capability: String,
    /// The plugin.
    pub plugin: String,
    /// Its version.
    pub version: String,
    /// The hash of its tree.
    pub hash: String,
    /// The plugin's words for the access, behind `Plugin <name>:`, which cylinder puts there.
    pub words: String,
    /// How far it reaches.
    pub reach: Access,
    /// The level it is never granted below.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lowest: Option<Verdict>,
    /// When it is handed out.
    pub per: Per,
    /// Whether the plugin can take it back.
    pub revocable: bool,
    /// The variables a run receives.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<String>,
    /// The files a run receives.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Whether it is allowed exactly when another access of its resource is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub comes_along: bool,
}

impl Offered {
    fn new(capability: &Capability, access: &AccessDecl, kind: &ProviderDecl, pin: &Kind) -> Self {
        let name = &pin.installed.manifest.name;
        let named = Access::of(&capability.to_string());
        let reach = match access.reach {
            // A name with `admin` in it is not shown as less.
            _ if named == Access::Admin => Access::Admin,
            Reach::Read => Access::Read,
            Reach::Write => Access::Write,
            Reach::Admin => Access::Admin,
        };
        let mut offered = Self {
            capability: capability.to_string(),
            plugin: name.clone(),
            version: pin.installed.manifest.version.clone(),
            hash: pin.hash.clone(),
            words: access.words.replace(RESOURCE, capability.resource()),
            reach,
            lowest: access.lowest.map(|l| match l {
                Lowest::Word => Verdict::Word,
                Lowest::Strong => Verdict::Strong,
            }),
            per: kind.per(),
            revocable: kind.revocable,
            variables: access.variables.clone(),
            files: access.files.clone(),
            comes_along: access.comes_along,
        };
        offered.words.insert_str(0, &offered.words_of().prefix());
        offered
    }

    /// Whose words `words` are.
    #[must_use]
    pub fn words_of(&self) -> WordsOf {
        WordsOf {
            name: self.plugin.clone(),
            version: self.version.clone(),
        }
    }

    /// The kind: what stands before the `:`.
    #[must_use]
    pub fn kind(&self) -> &str {
        self.capability.split_once(':').map_or("", |(kind, _)| kind)
    }

    /// The plugin and its version, as cylinder's sentences name them.
    #[must_use]
    pub fn by(&self) -> String {
        format!("plugin {} {}", self.plugin, self.version)
    }

    /// What the result of a grant says about it.
    #[must_use]
    pub fn told(&self) -> Value {
        json!({
            "capability": self.capability,
            "plugin": self.plugin,
            "version": self.version,
            "text": self.words,
            "per": self.per,
            "variables": self.variables,
            "files": self.files,
            "revocable": self.revocable,
            "usage": self.usage(),
        })
    }

    /// How the holder of an issued grant uses it.
    #[must_use]
    pub fn usage(&self) -> String {
        let gets: Vec<String> = self
            .variables
            .iter()
            .map(|v| format!("the variable {v}"))
            .chain(
                self.files
                    .iter()
                    .map(|f| format!("the file ${}/{f}", crate::delivery::ENV_DIR)),
            )
            .collect();
        match self.per {
            Per::Run if gets.is_empty() => {
                "it holds while a command runs in `cy run`, and only there".to_owned()
            }
            Per::Run => format!(
                "a command in `cy run` gets {}, and nothing outside it does",
                gets.join(" and ")
            ),
            Per::Grant => "it holds from now until the grant ends".to_owned(),
            Per::Command => "it is used through the plugin's own command".to_owned(),
        }
    }
}

/// Whether `capability` is one of cylinder's own, or none at all.
fn builtin(capability: &str) -> bool {
    capability
        .split_once(':')
        .is_none_or(|(provider, _)| BUILTIN_PROVIDERS.contains(&provider))
}

/// One kind of an enabled plugin.
#[derive(Debug)]
struct Kind {
    installed: Arc<Installed>,
    hash: String,
}

/// The kinds of the plugins that are enabled and approved on this box.
#[derive(Debug, Default)]
pub struct Kinds {
    kinds: BTreeMap<String, Kind>,
    /// Plugins that would have kinds and why they give nothing, by plugin name.
    absent: BTreeMap<String, String>,
}

fn trust_error(e: trust::TrustError) -> CyError {
    CyError::internal(e)
}

impl Kinds {
    /// The kinds on this box.
    ///
    /// # Errors
    ///
    /// The owner config or the approvals on this machine cannot be read.
    pub fn of(app: &App) -> CyResult<Self> {
        let mut out = Self::default();
        if !app.config.owner.pinned {
            return Ok(out);
        }
        let config = OwnerConfig::load(&app.config.dir).map_err(trust_error)?;
        let approved = match app.existing_journal()? {
            Some(journal) => approvals::all(journal.store()).map_err(trust_error)?,
            None => BTreeMap::new(),
        };
        for pin in config.pins().into_values() {
            let why = if app.is_privileged() {
                // It would run as the user that holds every key of the box.
                "cannot run on a box with cy-priv yet".to_owned()
            } else if !pin.enabled {
                "is disabled".to_owned()
            } else {
                let ready = trust::ready(&app.state_dir, &config, &pin, approved.get(&pin.name))
                    .and_then(|installed| {
                        trust::check_manifest(&installed.manifest).map_err(|e| e.to_string())?;
                        Ok(installed)
                    });
                match ready {
                    Ok(installed) => {
                        out.add(installed, &pin);
                        continue;
                    }
                    Err(e) => format!("cannot run: {}", sanitize(&e)),
                }
            };
            out.absent.insert(pin.name, why);
        }
        Ok(out)
    }

    /// The kinds on this box when one of `capabilities` is not cylinder's own; else none, without
    /// reading anything.
    ///
    /// # Errors
    ///
    /// As [`Kinds::of`].
    pub fn behind(app: &App, capabilities: &[String]) -> CyResult<Self> {
        if capabilities.iter().all(|c| builtin(c)) {
            return Ok(Self::default());
        }
        Self::of(app)
    }

    fn add(&mut self, installed: Installed, pin: &Pin) {
        let installed = Arc::new(installed);
        for name in installed.manifest.providers.keys() {
            let kind = Kind {
                installed: installed.clone(),
                hash: pin.hash.clone(),
            };
            if let Some(other) = self.kinds.insert(name.clone(), kind) {
                // `cy plugin add` refuses this; whoever wrote the pins by hand gets neither.
                let other = other.installed.manifest.name.clone();
                self.kinds.remove(name);
                self.absent.insert(
                    name.clone(),
                    format!("is claimed by two plugins, {other} and {}", pin.name),
                );
            }
        }
    }

    /// What the plugin behind `capability` offers; `None` for a capability of cylinder's own.
    ///
    /// # Errors
    ///
    /// `grant.no_provider` or `grant.unknown_access`.
    pub fn offered(&self, capability: &Capability) -> CyResult<Option<Offered>> {
        let provider = capability.provider();
        if BUILTIN_PROVIDERS.contains(&provider) {
            return Ok(None);
        }
        let Some(kind) = self.kinds.get(provider) else {
            let why = self
                .absent
                .iter()
                .find(|(name, _)| {
                    provider == name.as_str() || provider.starts_with(&format!("{name}-"))
                })
                .map_or_else(
                    || "no installed plugin has this kind".to_owned(),
                    |(name, why)| format!("the plugin `{name}` {why}"),
                );
            return Err(CyError::new(
                NO_PROVIDER,
                format!("nothing on this box gives `{provider}:` capabilities: {why}"),
            )
            .exit(EXIT_USAGE)
            .hint(
                "the owner installs plugins with `cy plugin add`; `cy plugin doctor` says what is \
                 wrong with an installed one",
            ));
        };
        let m = &kind.installed.manifest;
        let decl = &m.providers[provider];
        let Some(access) = decl.access.get(capability.access()) else {
            let has: Vec<String> = decl.access.keys().map(|a| format!("`#{a}`")).collect();
            return Err(CyError::new(
                UNKNOWN_ACCESS,
                format!(
                    "the plugin `{}` has no access `#{}` for `{provider}:`; it has {}",
                    m.name,
                    capability.access(),
                    has.join(", ")
                ),
            )
            .exit(EXIT_USAGE));
        };
        Ok(Some(Offered::new(capability, access, decl, kind)))
    }

    /// Whether somebody stands behind `capability`, which may be a template with `{repo}`.
    #[must_use]
    pub fn provided(&self, capability: &str) -> bool {
        let example = capability.replace("{repo}", "owner/repo");
        Capability::parse(&example).map_or(true, |c| self.offered(&c).is_ok())
    }

    /// Whether any plugin has a kind here.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty()
    }
}

/// The other installed plugin that has a kind of `manifest`, and that kind.
#[must_use]
pub fn claimed(
    state: &std::path::Path,
    config: &OwnerConfig,
    manifest: &Manifest,
) -> Option<String> {
    config
        .pins()
        .into_values()
        .filter(|pin| pin.name != manifest.name)
        .find_map(|pin| {
            let (other, _) = trust::stored_manifest(state, &pin).ok()?;
            let kind = manifest
                .providers
                .keys()
                .find(|kind| other.providers.contains_key(*kind))?;
            Some(format!(
                "the kind `{kind}` belongs to the installed plugin `{}`",
                pin.name
            ))
        })
}

/// What a request with `offered` and the secrets `secret_env` would deliver twice, if anything:
/// both of its sources are named.
///
/// # Errors
///
/// `grant.delivers_twice`.
pub fn clash(
    offered: &[Offered],
    secret_env: &BTreeMap<String, String>,
    all: &[String],
) -> CyResult<()> {
    let mut from: BTreeMap<&str, String> = secret_env
        .iter()
        .map(|(name, key)| (name.as_str(), format!("the secret `{key}`")))
        .collect();
    let twice = |what: &str, name: &str, first: &str, second: &str| {
        Err(CyError::new(
            CLASH,
            format!("a run would get the {what} `{name}` twice: from {first} and from {second}"),
        )
        .exit(EXIT_USAGE)
        .hint("use a profile that asks for one of them"))
    };
    let mut seen = BTreeSet::new();
    let offered = offered.iter().filter(|o| seen.insert(&o.capability));
    // A secret file lies in a folder named like its owner, beside the files of plugins.
    let owners: BTreeMap<String, &String> = all
        .iter()
        .filter_map(|c| {
            let parsed = Capability::parse(c)
                .ok()
                .filter(|c| c.provider() == "secret")?;
            Some((parsed.account().to_ascii_lowercase(), c))
        })
        .collect();
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    for o in offered {
        let source = format!("`{}`", o.capability);
        for v in &o.variables {
            if let Some(first) = from.insert(v, source.clone()) {
                return twice("variable", v, &first, &source);
            }
        }
        for f in &o.files {
            // Two names that differ by case are one file on a Mac.
            let name = f.to_ascii_lowercase();
            if let Some(secret) = owners.get(&name) {
                return twice("file", f, &format!("`{secret}`"), &source);
            }
            if let Some(first) = files.insert(name, source.clone()) {
                return twice("file", f, &first, &source);
            }
        }
    }
    Ok(())
}

/// What the manifests of plugins did to `decisions`, as the guards' notes say it: every level that is
/// above what the rules had.
#[must_use]
pub fn raised(decisions: &[Decision]) -> Vec<Note> {
    let mut notes: Vec<Note> = Vec::new();
    for d in decisions {
        let Some((o, lowest)) = d.plugin.as_ref().and_then(|o| Some((o, o.lowest?))) else {
            continue;
        };
        if d.floor.is_none_or(|floor| lowest <= floor) {
            continue;
        }
        match notes.iter_mut().find(|n| n.plugin == o.plugin) {
            Some(note) => {
                if !note.capabilities.contains(&o.capability) {
                    note.capabilities.push(o.capability.clone());
                }
                note.level = note.level.max(Some(lowest));
            }
            None => notes.push(Note {
                plugin: o.plugin.clone(),
                effect: Effect::Raised,
                capabilities: vec![o.capability.clone()],
                level: Some(lowest),
                max_ttl_ms: None,
                reason: None,
            }),
        }
    }
    notes
}

/// The warning on every grant with a kind of a plugin, and in `cy doctor`, where the system does not
/// keep plugins apart from cylinder.
pub const ADVISORY: &str = "plugins run as the same user as cylinder and as agents on this box, so \
                            the limits on what a plugin sees and does, and on who uses its access, \
                            are advisory; the limit that holds is the one at the other system";

/// The plugin of each of `offered`, ready to run, when it is still the one the grant was decided for.
///
/// # Errors
///
/// `grant.plugin_changed` naming the first that is not, or [`Kinds::of`]'s errors.
pub fn bound(app: &App, offered: &[&Offered]) -> CyResult<Vec<Installed>> {
    let mut plugins: BTreeMap<String, Installed> = BTreeMap::new();
    if offered.is_empty() {
        return Ok(Vec::new());
    }
    let kinds = Kinds::of(app)?;
    for o in offered {
        let now = kinds.kinds.get(o.kind());
        let problem = match now {
            Some(kind) if kind.hash == o.hash && kind.installed.manifest.name == o.plugin => {
                plugins
                    .entry(o.plugin.clone())
                    .or_insert_with(|| (*kind.installed).clone());
                continue;
            }
            Some(kind) => format!(
                "it is now version {} of {}",
                kind.installed.manifest.version, kind.installed.manifest.name
            ),
            None => kinds.absent.get(&o.plugin).map_or_else(
                || "it is not installed any more".to_owned(),
                |why| format!("it {why}"),
            ),
        };
        return Err(changed(o, &problem));
    }
    Ok(plugins.into_values().collect())
}

/// The error of a step that was decided for another version than there is now.
fn changed(o: &Offered, now: &str) -> CyError {
    CyError::new(
        CHANGED,
        format!(
            "`{}` was decided for the {} with the tree {}, and {now}",
            o.capability,
            o.by(),
            o.hash
        ),
    )
    .hint("ask for a new grant: another version of a plugin needs a new decision")
}

/// The part of `installed` that hands out and takes back. It gets no events here, adds no command and
/// provides nothing.
fn kinds_only(mut installed: Installed) -> Installed {
    let m = &mut installed.manifest;
    m.provides.clear();
    m.dispatch.clear();
    m.listen.clear();
    m.commands.clear();
    m.guard = None;
    installed
}

/// How plugins are run that hand out access or take it back: nothing of the caller's environment, and
/// every text of theirs without the credentials this process knows.
pub(super) fn options() -> HostOptions {
    HostOptions {
        confined: true,
        ..HostOptions::default()
    }
}

/// What a run received from plugins.
#[derive(Default)]
pub struct Given {
    /// Variables by name.
    pub variables: Vec<(String, Secret)>,
    /// Files by name.
    pub files: Vec<(String, Secret)>,
}

/// Plugins that are ready to hand out access and to take it back. Their processes start with the
/// first call.
struct Hands<'a> {
    app: &'a App,
    runtime: Runtime,
    host: Host,
    journal: Arc<Journal>,
}

impl<'a> Hands<'a> {
    async fn open(app: &'a App, plugins: Vec<Installed>) -> CyResult<Self> {
        let journal = app.journal()?;
        let runtime = Runtime::new();
        let ctx = runtime.ctx();
        let state = SharedState::open(journal.store().clone())?;
        ctx.provide(&SharedState::key(), Arc::new(state))?;
        ctx.provide(&Journal::key(), journal.clone())?;
        let host = Host::builder(super::bridge())
            .journal(journal.clone())
            .options(options())
            .scrub(Arc::new(redact::scrub))
            .secrets(secrets::reader(&app.config.dir, &app.state_dir))
            .build();
        for installed in plugins {
            host.install(kinds_only(installed));
        }
        // One that does not load is found out when it is asked, or by its missing take-back step.
        host.load(&ctx).await;
        Ok(Self {
            app,
            runtime,
            host,
            journal,
        })
    }

    async fn close(self) {
        self.host.shutdown().await;
        self.runtime.dispose().await;
    }

    /// Asks the plugin of `o` to hand out its access for `run`, or for the whole grant without one.
    /// What fails after the plugin was asked stays in the journal: the caller takes it back.
    async fn hand_out(
        &self,
        fiber: &FiberRecord,
        o: &Offered,
        run: Option<&str>,
        expires_at: i64,
    ) -> CyResult<Given> {
        let failed = |code, why: &str| {
            CyError::new(
                code,
                format!(
                    "the {} did not hand out `{}`: it {why}",
                    o.by(),
                    o.capability
                ),
            )
        };
        let plugin = self.host.plugin(&o.plugin);
        let installed = plugin
            .installed()
            .map_err(|e| failed(FAILED, &guards::why(&e, options().call_timeout)))?;
        let decl = &installed.manifest.providers[o.kind()];
        let hidden = if decl.secrets.is_empty() {
            Hidden::default()
        } else {
            let read = secrets::reader(&self.app.config.dir, &self.app.state_dir);
            read(
                o.plugin.clone(),
                o.kind().to_owned(),
                decl.secrets.clone(),
                fiber.clone(),
            )
            .await
            .map_err(|e| secrets::error(&o.by(), &*e))?
        };
        let cause = Cause::new(&o.plugin);
        let intent = if decl.takes_back() {
            let fields = provider_payload();
            let kind = DynamicKind {
                kind: installed.manifest.provider_kind(o.kind()),
                version: PROVIDER_KIND_VERSION,
                validate: Arc::new(move |v| fields.validate(v)),
            };
            let mut payload = json!({ "capability": o.capability });
            if let Some(run) = run {
                payload["run"] = json!(run);
            }
            let label = format!("access {}", o.capability);
            let intent = self
                .journal
                .intent_dynamic(&cause, &fiber.id, &kind, &label, &payload)?;
            Some((intent, kind.kind))
        } else {
            None
        };
        let params = ProviderIssueParams {
            provider: o.kind().to_owned(),
            capability: o.capability.clone(),
            fiber: fiber_info(fiber),
            run: run.map(str::to_owned),
            expires_at: Some(expires_at),
            secrets: hidden.clone(),
        };
        let params = serde_json::to_value(&params).map_err(CyError::internal)?;
        let answer = plugin
            .request(method::PROVIDER_ISSUE, params)
            .await
            .map_err(|e| failed(FAILED, &guards::why(&e, options().call_timeout)))?;
        let refused = |why: String| {
            failed(
                ANSWER,
                &format!("gave an answer cylinder does not accept: {why}"),
            )
        };
        let (given, handle) = checked(answer, o, &hidden).map_err(refused)?;
        if let Some((intent, kind)) = intent {
            self.journal
                .commit_dynamic(&cause, intent, &kind, &handle)
                .map_err(|e| refused(redact::scrub(&e.to_string())))?;
        }
        // Only now, when the take-back step knows what there is to take back.
        let given = given.map_err(refused)?;
        self.journal.store().write(|tx| {
            tx.audit(
                &Cause::new(crate::grant::KERNEL),
                "grant.access.issued",
                fiber.record["grant"].as_str().unwrap_or_default(),
                &json!({
                    // What the activity of the owner's apps shows.
                    "detail": format!("the {} handed out `{}`", o.by(), o.capability),
                    "capability": o.capability,
                    "plugin": o.plugin,
                    "version": o.version,
                    "run": run,
                    "variables": o.variables,
                    "files": o.files,
                    "revocable": o.revocable,
                }),
            )
        })?;
        Ok(given)
    }
}

/// `answer` taken apart: what it gives, or in words why cylinder does not take that; and the handle.
/// The outer error is for an answer without a handle that can be kept. No text of the answer is
/// repeated in an error, because it may be the credential in the wrong place.
#[allow(clippy::type_complexity)]
fn checked(
    answer: Value,
    o: &Offered,
    secrets: &Hidden,
) -> Result<(Result<Given, String>, Value), String> {
    if !answer.is_object() {
        return Err("it is not a JSON object".to_owned());
    }
    let ProviderIssueResult {
        variables,
        files,
        handle,
    } = serde_json::from_value(answer).map_err(|_| {
        "it may hold only `variables`, `files` and `handle`, with texts as values".to_owned()
    })?;
    let take = |hidden: Hidden| -> Vec<(String, Secret)> {
        let values = hidden.0.into_iter();
        values
            .map(|(name, value)| (name, Secret::new(value)))
            .collect()
    };
    let given = Given {
        variables: take(variables),
        files: take(files),
    };
    let text = handle.to_string();
    let values = given.variables.iter().chain(&given.files);
    let credentials = values
        .map(|(_, value)| value.expose())
        .chain(secrets.0.values().map(String::as_str))
        .filter(|value| value.len() >= MIN_CREDENTIAL);
    for value in credentials {
        // As it stands in a JSON text, and as it is.
        let quoted = Value::from(value).to_string();
        if text.contains(quoted.trim_matches('"')) || text.contains(value) {
            return Err(
                "its handle holds a credential, and a handle is stored and shown".to_owned(),
            );
        }
    }
    if text.len() > MAX_HANDLE {
        return Err(format!("its handle is longer than {MAX_HANDLE} bytes"));
    }
    let problem = names("variable", &given.variables, &o.variables)
        .and_then(|()| names("file", &given.files, &o.files));
    Ok((problem.map(|()| given), handle))
}

/// Whether `given` is what the manifest declares, all of it and no more, with a value each.
fn names(what: &str, given: &[(String, Secret)], declared: &[String]) -> Result<(), String> {
    if let Some((name, _)) = given.iter().find(|(name, _)| !declared.contains(name)) {
        // A name that is none may be a credential in the wrong place.
        let shown = if what == "variable" && variable_problem(name).is_none_or(is_reserved) {
            format!("the {what} {name}")
        } else {
            format!("a {what}")
        };
        return Err(format!(
            "it holds {shown}, which its manifest does not declare for this access"
        ));
    }
    for name in declared {
        let Some((_, value)) = given.iter().find(|(n, _)| n == name) else {
            return Err(format!(
                "it holds no {what} {name}, which its manifest declares"
            ));
        };
        let value = value.expose();
        if value.is_empty()
            || value.len() > MAX_VALUE
            || (what == "variable" && value.contains('\0'))
        {
            return Err(format!(
                "its {what} {name} is empty, longer than {} KiB or not text",
                MAX_VALUE / 1024
            ));
        }
    }
    Ok(())
}

fn is_reserved(problem: &str) -> bool {
    problem.starts_with("is reserved")
}

/// An access of a plugin that is still open.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Left {
    /// The capability it was handed out for.
    pub capability: String,
    /// The plugin that has to take it back.
    pub plugin: String,
    /// What the plugin knows it by at the other system; `None` when it never said.
    pub handle: Option<Value>,
    /// Why it was not taken back.
    pub why: String,
}

impl std::fmt::Display for Left {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "`{}` was not taken back by the plugin {}: {}; ",
            self.capability,
            self.plugin,
            sanitize(&redact::scrub(&self.why))
        )?;
        match &self.handle {
            Some(handle) => write!(f, "at the other system it is {handle}"),
            None => write!(f, "the plugin did not say what it is at the other system"),
        }
    }
}

/// The plugin of an effect that is the access of a kind, and its capability.
fn access_of(effect: &LiveEffect) -> Option<(&str, &str)> {
    let kind = effect.kind.strip_suffix(".revoke")?;
    let capability = effect.payload["capability"].as_str()?;
    let (plugin, provider) = kind.split_once('.')?;
    capability
        .starts_with(&format!("{provider}:"))
        .then_some((plugin, capability))
}

/// The accesses of plugins that are open on `fiber`.
fn open(journal: &Journal, fiber: &str) -> CyResult<Vec<LiveEffect>> {
    let mut effects = journal.live_effects(fiber)?;
    effects.retain(|e| access_of(e).is_some());
    Ok(effects)
}

/// What each of `effects` still is, and why.
fn still_open(journal: &Journal, effects: &[LiveEffect]) -> Vec<Left> {
    let left = effects.iter().filter_map(|e| {
        let (plugin, capability) = access_of(e)?;
        let why = if !journal.has_compensator(&e.kind) {
            "it is not installed, or cannot run".to_owned()
        } else if let Some(error) = &e.last_error {
            error.clone()
        } else {
            "another process is handing it out or taking it back".to_owned()
        };
        Some(Left {
            capability: capability.to_owned(),
            plugin: plugin.to_owned(),
            handle: e.handle.clone(),
            why,
        })
    });
    left.collect()
}

/// What plugins have not taken back of `fiber`.
///
/// # Errors
///
/// A database error.
pub fn left(journal: &Journal, fiber: &str) -> CyResult<Vec<Left>> {
    Ok(still_open(journal, &open(journal, fiber)?))
}

/// Every installed plugin among `names` that can take back what it handed out, disabled ones that
/// still have to included.
fn takers(app: &App, journal: &Journal, names: &BTreeSet<String>) -> CyResult<Vec<Installed>> {
    let config = OwnerConfig::load(&app.config.dir).map_err(trust_error)?;
    let approved = approvals::all(journal.store()).map_err(trust_error)?;
    let (mut plugins, _) = trust::installed(&app.state_dir, &config, &approved);
    plugins.retain(|p| names.contains(&p.manifest.name));
    Ok(plugins)
}

/// The take-back steps for what is open on a fiber. They are there while this lives.
pub struct Undoing<'a>(Option<Hands<'a>>);

impl<'a> Undoing<'a> {
    /// Loads the plugins that have something open on `fiber`, unless their steps are there already.
    ///
    /// # Errors
    ///
    /// The state or the owner config cannot be read. A plugin that cannot be loaded is no error: its
    /// step is missing, and what it handed out stays open.
    pub async fn of(app: &'a App, journal: &Journal, fiber: &str) -> CyResult<Self> {
        let names: BTreeSet<String> = open(journal, fiber)?
            .iter()
            .filter(|e| !journal.has_compensator(&e.kind))
            .filter_map(|e| Some(access_of(e)?.0.to_owned()))
            .collect();
        if names.is_empty() || app.is_privileged() {
            return Ok(Self(None));
        }
        let plugins = takers(app, journal, &names)?;
        Ok(Self(Some(Hands::open(app, plugins).await?)))
    }

    /// Stops them.
    pub async fn close(self) {
        if let Some(hands) = self.0 {
            hands.close().await;
        }
    }
}

/// Which accesses of a fiber to take back.
#[derive(Debug, Clone, Copy)]
enum Which<'a> {
    /// What this run received.
    Run(&'a str),
    /// What any run received. The caller knows that none is alive.
    DeadRuns,
}

/// What came of taking back.
#[derive(Debug, Default)]
pub struct TakenBack {
    /// How many accesses are closed.
    pub done: usize,
    /// What is still open.
    pub left: Vec<Left>,
}

/// Asks the plugins to take back `which` of `fiber`.
async fn take_back(
    app: &App,
    journal: &Journal,
    fiber: &str,
    which: Which<'_>,
) -> CyResult<TakenBack> {
    let wanted = |e: &LiveEffect| match which {
        Which::Run(run) => e.payload["run"].as_str() == Some(run),
        Which::DeadRuns => e.payload["run"].is_string(),
    };
    let mut effects = open(journal, fiber)?;
    effects.retain(wanted);
    if effects.is_empty() {
        return Ok(TakenBack::default());
    }
    let ids: Vec<i64> = effects.iter().map(|e| e.id).collect();
    let writer_gone = matches!(which, Which::DeadRuns).then(cylinder_core::store::now_ms);
    let undoing = Undoing::of(app, journal, fiber).await?;
    let done = journal
        .dispose_effects(&Cause::new(crate::grant::KERNEL), fiber, &ids, writer_gone)
        .await;
    let left = open(journal, fiber).map(|mut effects| {
        effects.retain(|e| ids.contains(&e.id));
        still_open(journal, &effects)
    });
    undoing.close().await;
    let done = done?.disposed;
    Ok(TakenBack { done, left: left? })
}

/// Takes back what earlier runs of `grant` received that are not alive any more: `cy run` was killed
/// before it could. It holds the grant's run lock meanwhile, and does nothing while a run holds it.
///
/// # Errors
///
/// The state cannot be read.
pub async fn take_back_dead(app: &App, journal: &Journal, grant: &Grant) -> CyResult<TakenBack> {
    let Some(fiber) = grant.fiber_id.as_deref() else {
        return Ok(TakenBack::default());
    };
    if !open(journal, fiber)?
        .iter()
        .any(|e| e.payload["run"].is_string())
    {
        return Ok(TakenBack::default());
    }
    let lock = fsutil::try_lock_existing(&app.run_dir(&grant.id).join("lock"));
    let _held = match lock {
        Ok(Some(held)) => Some(held),
        Ok(None) => return Ok(TakenBack::default()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(CyError::internal(e)),
    };
    take_back(app, journal, fiber, Which::DeadRuns).await
}

/// The accesses of one run, from the moment the first plugin is asked. Whoever has it calls
/// [`RunAccess::take_back`] when the run is over, or ends the grant.
#[derive(Debug, Clone)]
pub struct RunAccess {
    fiber: String,
    run: String,
}

impl RunAccess {
    /// Asks the plugins to take back what the run received; returns what is still open.
    ///
    /// # Errors
    ///
    /// The state cannot be read.
    pub async fn take_back(&self, app: &App, journal: &Journal) -> CyResult<Vec<Left>> {
        let taken = take_back(app, journal, &self.fiber, Which::Run(&self.run)).await?;
        Ok(taken.left)
    }
}

/// `why` with what could not be taken back after it.
fn with_left(mut why: CyError, left: CyResult<Vec<Left>>) -> CyError {
    match left {
        Ok(left) => {
            for l in left {
                let _ = write!(why.message, "\n{l}; `cy gc` tries again");
            }
        }
        Err(e) => {
            let _ = write!(why.message, "\ntaking it back failed: {}", e.message);
        }
    }
    why
}

/// Asks the plugins of `grant` for what one run of it receives. The caller holds the grant's run lock
/// and starts the command only when this succeeds. `None` when no plugin hands anything to a run.
///
/// # Errors
///
/// `grant.plugin_changed`, `grant.plugin_failed` or `grant.plugin_answer`. What was handed out
/// before is taken back then.
pub async fn for_run(
    app: &App,
    journal: &Journal,
    grant: &Grant,
) -> CyResult<Option<(RunAccess, Given)>> {
    let offered = grant.offered();
    // Checked for each of them: the plugin that opened a session for the grant counts too.
    let plugins = bound(app, &offered)?;
    let per_run: Vec<&Offered> = offered.into_iter().filter(|o| o.per == Per::Run).collect();
    if per_run.is_empty() {
        return Ok(None);
    }
    let fiber = journal.fiber(grant.fiber_id.as_deref().unwrap_or_default())?;
    let access = RunAccess {
        fiber: fiber.id.clone(),
        run: format!("r_{}", fsutil::random_hex(8)),
    };
    let expires_at = grant.max_expires_at.unwrap_or_default();
    let hands = Hands::open(app, plugins).await?;
    let mut all = Given::default();
    let mut failed = None;
    for o in per_run {
        match hands
            .hand_out(&fiber, o, Some(&access.run), expires_at)
            .await
        {
            Ok(given) => {
                all.variables.extend(given.variables);
                all.files.extend(given.files);
            }
            Err(e) => {
                failed = Some(e);
                break;
            }
        }
    }
    let failed = match failed {
        Some(e) => {
            let left = access.take_back(app, journal).await;
            let mut e = with_left(e, left);
            e.message.push_str("\nthe command was not started");
            Some(e)
        }
        None => None,
    };
    hands.close().await;
    match failed {
        Some(e) => Err(e),
        None => Ok(Some((access, all))),
    }
}

/// Asks the plugins of `grant` for what holds as long as the grant does, on its new `fiber`.
///
/// # Errors
///
/// `grant.plugin_changed`, `grant.plugin_failed` or `grant.plugin_answer`. What was handed out
/// before stays on the fiber, for the caller to undo.
pub async fn for_grant(
    app: &App,
    journal: &Journal,
    grant: &Grant,
    fiber: &str,
    expires_at: i64,
) -> CyResult<()> {
    let offered = grant.offered();
    if !offered.iter().any(|o| o.per == Per::Grant) {
        return Ok(());
    }
    let hands = Hands::open(app, bound(app, &offered)?).await?;
    let fiber = journal.fiber(fiber)?;
    let mut done = Ok(());
    for o in offered.into_iter().filter(|o| o.per == Per::Grant) {
        if let Err(e) = hands.hand_out(&fiber, o, None, expires_at).await {
            done = Err(e);
            break;
        }
    }
    hands.close().await;
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered(variables: &[&str], files: &[&str]) -> Offered {
        let own = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
        Offered {
            capability: "tailscale:ci#join".to_owned(),
            plugin: "tailscale".to_owned(),
            version: "1.0.0".to_owned(),
            hash: "sha256:00".to_owned(),
            words: "Plugin tailscale: Join".to_owned(),
            reach: Access::Write,
            lowest: None,
            per: Per::Run,
            revocable: true,
            variables: own(variables),
            files: own(files),
            comes_along: false,
        }
    }

    const KEY: &str = "not-a-key-auth-PLANTED";

    fn check(o: &Offered, answer: Value) -> Result<Given, String> {
        let client = [("client".to_owned(), "not-a-key-client-secret".to_owned())];
        checked(answer, o, &Hidden(client.into())).and_then(|(given, _)| given)
    }

    #[test]
    fn an_answer_is_exactly_what_was_declared() {
        let o = offered(&["TS_AUTHKEY"], &["wg.conf"]);
        let good = json!({
            "variables": { "TS_AUTHKEY": KEY }, "files": { "wg.conf": "[Interface]\n" },
            "handle": { "key_id": "k1" },
        });
        let given = check(&o, good.clone()).unwrap();
        assert_eq!(given.variables[0].1.expose(), KEY);
        assert_eq!(given.files[0].0, "wg.conf");
        for (at, value, says) in [
            ("/variables/PATH", json!("/tmp"), "holds the variable PATH"),
            ("/variables/OTHER", json!("x"), "holds the variable OTHER"),
            ("/variables/TS_AUTHKEY", json!(""), "TS_AUTHKEY is empty"),
            (
                "/variables/TS_AUTHKEY",
                json!("a\0b"),
                "TS_AUTHKEY is empty",
            ),
            ("/variables/TS_AUTHKEY", json!(5), "with texts as values"),
            ("/files/..~1evil", json!("x"), "holds a file, which"),
            (
                "/files/wg.conf",
                json!("x".repeat(MAX_VALUE + 1)),
                "wg.conf is empty",
            ),
            ("/handle", json!({ "key": KEY }), "holds a credential"),
            (
                "/handle",
                json!({ "c": "not-a-key-client-secret" }),
                "holds a credential",
            ),
            ("/handle", json!("x".repeat(MAX_HANDLE)), "longer than"),
            ("/lease", json!({}), "may hold only"),
        ] {
            let mut bad = good.clone();
            let (parent, key) = at.rsplit_once('/').unwrap();
            bad.pointer_mut(parent).unwrap()[key.replace("~1", "/")] = value;
            let why = check(&o, bad).err().unwrap_or_else(|| panic!("{at}"));
            assert!(why.contains(says), "{at}: {why}");
        }
        for missing in ["variables", "files"] {
            let mut bad = good.clone();
            bad.as_object_mut().unwrap().remove(missing);
            assert!(check(&o, bad).is_err_and(|e| e.contains("which its manifest declares")));
        }
        for none in [json!(null), json!([]), json!("x")] {
            assert!(check(&o, none).is_err());
        }
    }

    /// A plugin that puts the key where a name belongs does not get it into an error text.
    #[test]
    fn no_error_repeats_a_value() {
        let o = offered(&["TS_AUTHKEY"], &[]);
        for bad in [
            json!({ "variables": { KEY: "TS_AUTHKEY" } }),
            json!({ "files": { KEY: "TS_AUTHKEY" } }),
            json!({ KEY: 1 }),
            json!({ "variables": KEY }),
            json!({ "variables": { "TS_AUTHKEY": KEY }, "handle": [KEY] }),
        ] {
            let why = check(&o, bad.clone()).err().unwrap();
            assert!(!why.contains("not-a-key"), "{bad}: {why}");
        }
    }

    #[test]
    fn nothing_is_delivered_twice() {
        let join = offered(&["TS_AUTHKEY"], &["key.json"]);
        let other = |capability: &str, variables: &[&str], files: &[&str]| Offered {
            capability: capability.to_owned(),
            ..offered(variables, files)
        };
        let none = BTreeMap::new();
        clash(&[join.clone(), join.clone()], &none, &[]).unwrap();
        clash(&[join.clone(), other("b:c#d", &["B"], &["b"])], &none, &[]).unwrap();
        let secret = BTreeMap::from([("TS_AUTHKEY".to_owned(), "acme/app/f/k".to_owned())]);
        let e = clash(std::slice::from_ref(&join), &secret, &[]).unwrap_err();
        assert_eq!(e.code, CLASH);
        assert!(e.message.contains("acme/app/f/k") && e.message.contains("tailscale:ci#join"));
        for second in [
            other("tailscale:db#join", &["TS_AUTHKEY"], &[]),
            other("tailscale:db#join", &[], &["KEY.json"]),
        ] {
            let e = clash(&[join.clone(), second], &none, &[]).unwrap_err();
            assert!(e.message.contains("tailscale:db#join"), "{e:?}");
        }
        let file = other("b:c#d", &[], &["acme"]);
        let all = ["secret:acme/app/agent/key#read".to_owned()];
        clash(&[file], &none, &all).unwrap_err();
    }
}
