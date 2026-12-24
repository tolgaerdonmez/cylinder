//! Guards: installed plugins that are asked about every new request and can only make it stricter.
//!
//! Every guard gets the same request, all at the same time and each in a session of its own part
//! only, so none can keep another from being asked. Their answers are data: [`checked`] accepts
//! stricter levels, a shorter lifetime and one plain line of text, and [`review`] combines them with
//! what the rules said by "the strictest counts". Whatever else a guard does (hang, crash, flood,
//! answer nonsense, not match its pin) refuses the request.
//!
//! Which plugins have a guard stands in the owner config (`guard = true` beside the pin), so that a
//! guard whose files are gone is broken and not forgotten. Without a pinned plugin nothing here
//! reads a file or starts a process.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use cylinder_core::{Ctx, Journal, Runtime, Service, SharedState};
use cylinder_plugin_host::{Host, HostError, HostOptions, Installed};
use cylinder_plugin_sdk::manifest::{MAX_LINE, is_plain_line};
use cylinder_plugin_sdk::protocol::{GuardCapability, GuardReviewParams, GuardReviewResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::approvals;
use super::trust::{self, OwnerConfig, Pin};
use crate::app::App;
use crate::clock::{HOUR, MINUTE, parse_duration};
use crate::grant::requester_from_env;
use crate::kernel::prompt::{quoted, sanitize};
use crate::kernel::{Decision, Verdict};
use crate::output::{CyError, CyResult};

/// How long a guard has for its answer, its start included, unless the owner config says else.
pub const DEFAULT_LIMIT: Duration = Duration::from_secs(5);
/// The limits `[plugins.<name>] guard_timeout` may set.
pub const LIMITS: (Duration, Duration) = (Duration::from_secs(1), Duration::from_secs(30));
/// The shortest lifetime a guard may set.
pub const MIN_TTL_MS: i64 = 5 * MINUTE;
/// Set in the environment of a plugin that judges requests or hands out access, so that a `cy` it
/// calls does not ask the guards again.
const INSIDE: &str = cylinder_plugin_host::INSIDE_VAR;

/// The code of a request a guard denied.
pub const DENIED: &str = "grant.denied_by_plugin";
/// The code of a request that was refused because a guard is broken.
pub const FAILED: &str = "grant.plugin_failed";

/// What one guard did to a request, as the grant's record and the audit log keep it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// The plugin.
    pub plugin: String,
    /// The most that it did.
    pub effect: Effect,
    /// The capabilities it made stricter than the rules had them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// The strictest level it asked for among them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<Verdict>,
    /// The longest lifetime it set, when that is shorter than what was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_ttl_ms: Option<i64>,
    /// Why: the plugin's words, except for a failure, where cylinder says what went wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// See [`Note::effect`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    /// It only shortened the lifetime.
    Shortened,
    /// It raised a level.
    Raised,
    /// It denied a capability, and so the request.
    Denied,
    /// It failed, and so the request is refused.
    Failed,
}

/// The command that turns the guard of `plugin` off.
#[must_use]
pub fn turn_off(plugin: &str) -> String {
    format!("cy plugin disable {plugin}")
}

fn short(ms: i64) -> String {
    if ms % HOUR == 0 {
        format!("{}h", ms / HOUR)
    } else if ms % MINUTE == 0 {
        format!("{}m", ms / MINUTE)
    } else {
        format!("{}s", ms / 1000)
    }
}

impl Note {
    /// The code of a refusal; `None` when the guard did not refuse.
    #[must_use]
    pub fn code(&self) -> Option<&'static str> {
        match self.effect {
            Effect::Denied => Some(DENIED),
            Effect::Failed => Some(FAILED),
            Effect::Raised | Effect::Shortened => None,
        }
    }

    /// What the guard did, in cylinder's words; the plugin's own stand behind them in quotes.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let name = &self.plugin;
        let says = |lead: &str| {
            self.reason
                .as_ref()
                .map_or_else(String::new, |r| format!("{lead}{}", quoted(r)))
        };
        let mut lines = Vec::new();
        match self.effect {
            Effect::Failed => lines.push(format!(
                "plugin {name} guards this box and {}, so the request is refused; the owner turns \
                 it off with\n  {}",
                self.reason.as_deref().unwrap_or("failed"),
                turn_off(name)
            )),
            Effect::Denied => lines.push(format!("refused by plugin {name}{}", says(": "))),
            Effect::Raised | Effect::Shortened => {
                if let Some(level) = self.level {
                    lines.push(format!("raised to {level} by plugin {name}"));
                }
                if let Some(ms) = self.max_ttl_ms {
                    lines.push(format!(
                        "lifetime shortened to {} by plugin {name}",
                        short(ms)
                    ));
                }
                if let Some(first) = lines.first_mut() {
                    first.push_str(&says(", which says: "));
                }
            }
        }
        lines
    }
}

/// The note that decides the refusal of a request, if the guards refused it: a denial before a
/// failure, else the first by name.
#[must_use]
pub fn refusal(notes: &[Note]) -> Option<&Note> {
    [Effect::Denied, Effect::Failed]
        .iter()
        .find_map(|effect| notes.iter().find(|n| n.effect == *effect))
}

/// Every refusal among `notes` as text.
#[must_use]
pub fn refusals(notes: &[Note]) -> String {
    let lines: Vec<String> = notes
        .iter()
        .filter(|n| n.code().is_some())
        .flat_map(Note::lines)
        .collect();
    lines.join("\n")
}

/// One enabled guard: ready to be asked, or why it cannot be.
#[derive(Debug)]
struct Guard {
    limit: Duration,
    installed: Result<Installed, String>,
}

/// The guards of a box, by plugin name.
#[derive(Debug, Default)]
pub struct Guards(BTreeMap<String, Guard>);

/// The part of `installed` that is asked: its guard, and the services it needs for it. It gets no
/// events, adds nothing and provides nothing here.
fn guard_only(mut installed: Installed) -> Installed {
    let m = &mut installed.manifest;
    m.provides.clear();
    m.dispatch.clear();
    m.listen.clear();
    m.commands.clear();
    m.providers.clear();
    m.compensators.clear();
    installed
}

/// The time limit of a pin.
fn limit(pin: &Pin) -> Result<Duration, String> {
    let Some(text) = &pin.guard_timeout else {
        return Ok(DEFAULT_LIMIT);
    };
    let ms = parse_duration(text)
        .ok()
        .and_then(|ms| u64::try_from(ms).ok());
    ms.map(Duration::from_millis)
        .filter(|d| (LIMITS.0..=LIMITS.1).contains(d))
        .ok_or_else(|| {
            format!(
                "has a `guard_timeout` in the owner config that is not between {} and {} seconds",
                LIMITS.0.as_secs(),
                LIMITS.1.as_secs()
            )
        })
}

impl Guards {
    /// The enabled guards of the owner config.
    ///
    /// # Errors
    ///
    /// The owner config or the approvals on this machine cannot be read.
    pub fn of(app: &App) -> CyResult<Self> {
        if !app.config.owner.pinned {
            return Ok(Self::default());
        }
        let trust_error = |e: trust::TrustError| CyError::internal(e);
        let config = OwnerConfig::load(&app.config.dir).map_err(trust_error)?;
        let mut guards = BTreeMap::new();
        let mut approved = None;
        for pin in config.pins().into_values().filter(|p| p.enabled) {
            let stored = trust::stored_manifest(&app.state_dir, &pin);
            let declared = stored.as_ref().is_ok_and(|(m, _)| m.guard.is_some());
            if !pin.guard && !declared {
                continue;
            }
            let approved = match &approved {
                Some(approved) => approved,
                None => approved.insert(match app.existing_journal()? {
                    Some(journal) => approvals::all(journal.store()).map_err(trust_error)?,
                    None => BTreeMap::new(),
                }),
            };
            let limit = limit(&pin);
            let installed = if app.is_privileged() {
                // It would run as the user whose decisions it guards.
                Err("cannot run on a box with cy-priv yet".to_owned())
            } else {
                trust::ready(&app.state_dir, &config, &pin, approved.get(&pin.name))
                    .map_err(|e| format!("cannot run: {}", sanitize(&e)))
            };
            guards.insert(
                pin.name,
                Guard {
                    limit: limit.clone().unwrap_or(DEFAULT_LIMIT),
                    installed: limit.and(installed).map(guard_only),
                },
            );
        }
        Ok(Self(guards))
    }

    /// Whether there is no guard to ask.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Asks every guard about `request`, all at once; each answer, or in words why there is none.
    ///
    /// # Errors
    ///
    /// The state of this box cannot be opened, or this runs inside a guard.
    pub async fn ask(
        &self,
        app: &App,
        request: &GuardReviewParams,
    ) -> CyResult<BTreeMap<String, Result<GuardReviewResult, String>>> {
        if self.is_empty() {
            return Ok(BTreeMap::new());
        }
        if !app.is_privileged() && std::env::var_os(INSIDE).is_some() {
            return Err(CyError::new(
                "grant.asked_by_guard",
                "a plugin that is asked about a request, or for access, cannot ask for a decision",
            ));
        }
        let runtime = Runtime::new();
        let (host, failed) = self.start(&runtime.ctx(), app.journal()?).await?;
        let asked = self.0.iter().map(|(name, guard)| {
            let (host, failed) = (&host, &failed);
            async move {
                let answer = match (&guard.installed, failed.get(name)) {
                    (Err(why), _) => Err(why.clone()),
                    (_, Some(why)) => Err(format!("cannot run: {}", sanitize(why))),
                    _ => match host.plugin(name).review(request, guard.limit).await {
                        Ok(answer) => checked(answer, request),
                        Err(e) => Err(why(&e, guard.limit)),
                    },
                };
                (name.clone(), answer)
            }
        });
        let answers = futures::future::join_all(asked).await.into_iter().collect();
        host.shutdown().await;
        runtime.dispose().await;
        Ok(answers)
    }

    /// A host with nothing but the guards that can run, and why others could not be loaded.
    async fn start(
        &self,
        ctx: &Ctx,
        journal: Arc<Journal>,
    ) -> CyResult<(Host, BTreeMap<String, String>)> {
        let state = SharedState::open(journal.store().clone())?;
        ctx.provide(&SharedState::key(), Arc::new(state))?;
        ctx.provide(&Journal::key(), journal.clone())?;
        // Every limit but the guards' own is out of their reach: `review` keeps the time.
        let host = Host::builder(super::bridge())
            .journal(journal)
            .options(HostOptions {
                start_timeout: 2 * LIMITS.1,
                call_timeout: 2 * LIMITS.1,
                shutdown_grace: Duration::from_millis(500),
                max_starts: 1,
                confined: true,
            })
            .build();
        for guard in self.0.values() {
            if let Ok(installed) = &guard.installed {
                host.install(installed.clone());
            }
        }
        let failed = host
            .load(ctx)
            .await
            .iter()
            .filter_map(|p| Some((p.name(), p.ready().err()?.to_string())))
            .collect();
        Ok((host, failed))
    }
}

/// Why there is no answer, in cylinder's words. What the plugin wrote stands in quotes.
pub(super) fn why(e: &HostError, limit: Duration) -> String {
    match e {
        HostError::Timeout { .. } => format!("did not answer within {} s", limit.as_secs()),
        HostError::Crashed { status, .. } => format!("stopped before it answered ({status})"),
        HostError::Flooded { limit, .. } => format!("wrote more than {limit} bytes"),
        HostError::Tampered { .. } => {
            "does not match what was approved, so its code did not run".to_owned()
        }
        HostError::Rpc { error, .. } => {
            format!("answered with an error: {}", sanitize(&error.message))
        }
        HostError::Script { status, stderr, .. } => {
            let says = if stderr.trim().is_empty() {
                String::new()
            } else {
                format!(": {}", sanitize(stderr))
            };
            format!("failed ({status}){says}")
        }
        other => format!("cannot run: {}", sanitize(&other.to_string())),
    }
}

/// `answer` when it is one a guard may give about `request`, else in words what is wrong with it.
fn checked(answer: Value, request: &GuardReviewParams) -> Result<GuardReviewResult, String> {
    let refused = |what: &str| Err(format!("gave an answer cylinder does not accept: {what}"));
    // A list would pass for an answer without fields.
    if !answer.is_object() {
        return refused("it is not a JSON object");
    }
    let answer: GuardReviewResult = match serde_json::from_value(answer) {
        Ok(answer) => answer,
        Err(e) => return refused(&sanitize(&e.to_string())),
    };
    for (capability, level) in &answer.levels {
        if !request
            .capabilities
            .iter()
            .any(|c| c.capability == *capability)
        {
            return refused(&format!(
                "it names {}, which the request does not have",
                sanitize(capability)
            ));
        }
        if parse_level(level).is_none() {
            return refused(&format!("there is no level {}", sanitize(level)));
        }
    }
    if answer.max_ttl_ms.is_some_and(|ms| ms < MIN_TTL_MS) {
        return refused("its lifetime is shorter than five minutes");
    }
    if answer.reason.as_ref().is_some_and(|r| !is_plain_line(r)) {
        return refused(&format!(
            "its reason is not one plain line of at most {MAX_LINE} characters"
        ));
    }
    Ok(answer)
}

fn parse_level(level: &str) -> Option<Verdict> {
    serde_json::from_value(Value::String(level.to_owned())).ok()
}

/// What the guards made of a request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reviewed {
    /// What each guard that did something did, by plugin name.
    pub notes: Vec<Note>,
    /// The shortest lifetime a guard set, when that is shorter than what was asked.
    pub max_ttl_ms: Option<i64>,
}

/// Asks `guards` about `request` with the capabilities of `decisions`, and raises those to the
/// strictest of what they are and every answer. Nobody is asked when each of them is denied
/// already, and never about `cylinder:` capabilities, so that no plugin can refuse its own removal.
///
/// # Errors
///
/// As [`Guards::ask`]. A guard's failure is no error: it denies.
pub async fn review(
    app: &App,
    guards: &Guards,
    mut request: GuardReviewParams,
    decisions: &mut [Decision],
) -> CyResult<Reviewed> {
    if guards.is_empty() {
        return Ok(Reviewed::default());
    }
    let mut asked: BTreeMap<String, GuardCapability> = BTreeMap::new();
    for d in &*decisions {
        if let Some(capability) = &d.capability
            && !capability.starts_with("cylinder:")
        {
            asked.insert(
                capability.clone(),
                GuardCapability {
                    capability: capability.clone(),
                    level: d.verdict.to_string(),
                    labels: d.labels.clone(),
                },
            );
        }
    }
    if asked.values().all(|c| c.level == Verdict::Deny.to_string()) {
        return Ok(Reviewed::default());
    }
    request.capabilities = asked.into_values().collect();
    let answers = guards.ask(app, &request).await?;
    Ok(combine(&answers, &request, decisions))
}

/// See [`review`]. Every note is measured against `request`, not against what another guard did, so
/// the order of the plugins changes nothing.
fn combine(
    answers: &BTreeMap<String, Result<GuardReviewResult, String>>,
    request: &GuardReviewParams,
    decisions: &mut [Decision],
) -> Reviewed {
    let mut out = Reviewed::default();
    for (plugin, answer) in answers {
        let level_of = |c: &GuardCapability| match answer {
            Err(_) => Some(Verdict::Deny),
            Ok(a) => a.levels.get(&c.capability).and_then(|l| parse_level(l)),
        };
        let raised: Vec<(String, Verdict)> = request
            .capabilities
            .iter()
            .filter_map(|c| {
                let before = parse_level(&c.level).unwrap_or(Verdict::Deny);
                let level = level_of(c).filter(|l| *l > before)?;
                Some((c.capability.clone(), level))
            })
            .collect();
        let level = raised.iter().map(|(_, level)| *level).max();
        let max_ttl_ms = answer
            .as_ref()
            .ok()
            .and_then(|a| a.max_ttl_ms)
            .filter(|ms| *ms < request.max_ttl_ms);
        let effect = match (answer, level, max_ttl_ms) {
            (Err(_), ..) => Effect::Failed,
            (_, Some(Verdict::Deny), _) => Effect::Denied,
            (_, Some(_), _) => Effect::Raised,
            (_, None, Some(_)) => Effect::Shortened,
            (_, None, None) => continue,
        };
        out.max_ttl_ms = [out.max_ttl_ms, max_ttl_ms].into_iter().flatten().min();
        out.notes.push(Note {
            plugin: plugin.clone(),
            effect,
            capabilities: raised.iter().map(|(c, _)| c.clone()).collect(),
            level,
            max_ttl_ms,
            reason: match answer {
                Ok(a) => a.reason.clone(),
                Err(why) => Some(why.clone()),
            },
        });
        for (capability, level) in raised {
            for d in &mut *decisions {
                if d.capability.as_ref() == Some(&capability) {
                    d.verdict = d.verdict.stricter(level);
                }
            }
        }
    }
    for d in decisions {
        if d.verdict == Verdict::Deny && d.reason.is_none() {
            let by: Vec<Note> = out
                .notes
                .iter()
                .filter(|n| {
                    d.capability
                        .as_ref()
                        .is_some_and(|c| n.capabilities.contains(c))
                })
                .cloned()
                .collect();
            let text = refusals(&by);
            d.reason = (!text.is_empty()).then_some(text);
        }
    }
    out
}

/// Asks the guards about `decision`, which the rules made `auto`, before a command hands the access
/// out at once and without a grant; it is to last `ttl_ms`, and cannot last less than `least_ms`. A
/// guard that wants it shorter than that refuses it. Without a guard this reads nothing.
///
/// # Errors
///
/// The pinned plugins cannot be read, and as [`review`].
pub async fn review_direct(
    app: &App,
    decision: &mut Decision,
    ttl_ms: i64,
    least_ms: i64,
) -> CyResult<Reviewed> {
    let guards = Guards::of(app)?;
    if guards.is_empty() {
        return Ok(Reviewed::default());
    }
    let (role, parent) = requester_from_env();
    let mut request = question(app, role)?;
    request.job = match &parent {
        Some(id) => crate::grant::get(&*app.journal()?, id)
            .ok()
            .map(|g| g.subject),
        None => None,
    };
    request.requester.parent_grant = parent;
    request.idle_ttl_ms = ttl_ms;
    request.max_ttl_ms = ttl_ms;
    let mut reviewed = review(app, &guards, request, std::slice::from_mut(decision)).await?;
    for note in &mut reviewed.notes {
        let Some(ms) = note.max_ttl_ms.filter(|ms| *ms < least_ms) else {
            continue;
        };
        if note.code().is_none() {
            decision.verdict = Verdict::Deny;
            note.effect = Effect::Denied;
            note.level = Some(Verdict::Deny);
            note.capabilities = decision.capability.iter().cloned().collect();
            decision.reason = Some(format!(
                "{}\nit allows at most {}, and this access cannot be given for less than {}",
                refusals(std::slice::from_ref(note)),
                short(ms),
                short(least_ms)
            ));
        }
    }
    Ok(reviewed)
}

/// Asks every guard about a harmless request nobody makes, for `cy doctor`: what is wrong with each
/// broken one, by plugin name.
///
/// # Errors
///
/// As [`Guards::ask`].
pub async fn broken(app: &App) -> CyResult<BTreeMap<String, String>> {
    let guards = Guards::of(app)?;
    let mut request = question(app, crate::kernel::Requester::Orchestrator)?;
    request.capabilities = vec![GuardCapability {
        capability: "github:cylinder/doctor#metadata=read".to_owned(),
        level: Verdict::Auto.to_string(),
        labels: Vec::new(),
    }];
    request.repos = vec!["cylinder/doctor".to_owned()];
    let answers = guards.ask(app, &request).await?;
    Ok(answers
        .into_iter()
        .filter_map(|(name, answer)| Some((name, answer.err()?)))
        .collect())
}

/// A request by `role` without a job, a profile or an explanation, with the box's defaults: for
/// `cy policy check` and `cy doctor`, and the start of what [`review_direct`] asks.
///
/// # Errors
///
/// An invalid `[grants]` or GitHub section.
pub fn question(app: &App, role: crate::kernel::Requester) -> CyResult<GuardReviewParams> {
    Ok(GuardReviewParams {
        box_name: app.box_name().unwrap_or_default(),
        requester: cylinder_plugin_sdk::protocol::GuardRequester {
            role: role.to_string(),
            harness: None,
            parent_grant: None,
            observed: None,
        },
        job: None,
        profile: None,
        repos: Vec::new(),
        mode: app.github_config()?.mode.to_string(),
        idle_ttl_ms: app.config.idle_ttl()?,
        max_ttl_ms: app.config.max_ttl()?,
        scopes: None,
        command: None,
        capabilities: Vec::new(),
        requester_says: None,
    })
}
