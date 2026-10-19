//! The runtime: scopes, the service registry, fibers and the settle loop.
//!
//! One mutex guards all runtime state and is never held across an `await`.
//! Plugins start one at a time from [`Runtime::settle`], which loops until no pending fiber can
//! start, so dependency waiting is deterministic.

use std::any::{Any, TypeId};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard};

use futures::FutureExt;

use crate::effect::Disposer;
use crate::error::{BoxError, Error, MissingService, Result};
use crate::plugin::{Plugin, PluginSpec, Service, ServiceKey};

/// Index of a scope in the runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScopeId(usize);

/// Index of a fiber in the runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FiberId(usize);

/// The lifecycle state of a fiber.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FiberState {
    /// Waiting for required services.
    Pending,
    /// `apply` is running.
    Loading,
    /// Started.
    Active,
    /// Its effects are being torn down.
    Unloading,
    /// Gone for good.
    Disposed,
    /// `apply` failed; its effects were torn down.
    Failed,
}

/// A request to provide a service, shown to provide guards.
#[derive(Debug, Clone)]
pub struct ProvideRequest {
    /// The service name.
    pub name: String,
    /// The plugin (fiber name) providing it.
    pub plugin: String,
}

/// A host-installed check run before any service is provided. Plugins cannot remove guards.
pub type ProvideGuard =
    Arc<dyn Fn(&ProvideRequest) -> std::result::Result<(), String> + Send + Sync>;

struct Slot {
    value: Box<dyn Any + Send + Sync>,
    owner: FiberId,
}

struct ScopeData {
    parent: Option<ScopeId>,
    isolated: HashSet<String>,
    services: HashMap<String, Slot>,
}

struct EffectEntry {
    label: String,
    disposer: Disposer,
}

struct FiberData {
    name: String,
    scope: ScopeId,
    state: FiberState,
    spec: Option<PluginSpec>,
    effects: Vec<EffectEntry>,
    failures: Vec<String>,
    error: Option<String>,
}

pub(crate) struct ListenerEntry {
    pub(crate) id: u64,
    pub(crate) f: Arc<dyn Any + Send + Sync>,
}

pub(crate) struct State {
    scopes: Vec<ScopeData>,
    fibers: Vec<FiberData>,
    pub(crate) listeners: HashMap<TypeId, Arc<[ListenerEntry]>>,
    pub(crate) next_listener: u64,
    pub(crate) emit_failures: Vec<String>,
    guards: Vec<ProvideGuard>,
    known_providers: Vec<(String, Vec<String>)>,
    settling: bool,
}

pub(crate) struct Shared {
    state: Mutex<State>,
}

impl Shared {
    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves plain data; keep going rather than poison the CLI.
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

const MAX_EMIT_FAILURES: usize = 256;

impl State {
    fn storage_scope(&self, mut scope: ScopeId, name: &str) -> ScopeId {
        loop {
            let data = &self.scopes[scope.0];
            if data.isolated.contains(name) {
                return scope;
            }
            match data.parent {
                Some(parent) => scope = parent,
                None => return scope,
            }
        }
    }

    fn has(&self, scope: ScopeId, name: &str) -> bool {
        let s = self.storage_scope(scope, name);
        self.scopes[s.0].services.contains_key(name)
    }

    fn missing(&self, fiber: FiberId) -> Vec<String> {
        let data = &self.fibers[fiber.0];
        let Some(spec) = &data.spec else {
            return Vec::new();
        };
        spec.requirements
            .iter()
            .filter(|r| !r.optional && !self.has(data.scope, r.name))
            .map(|r| r.name.to_owned())
            .collect()
    }

    fn candidates(&self, name: &str, except: &str) -> Vec<String> {
        let mut out = BTreeSet::new();
        for fiber in &self.fibers {
            if fiber.state == FiberState::Disposed || fiber.name == except {
                continue;
            }
            if let Some(spec) = &fiber.spec
                && spec.provides.iter().any(|p| p == name)
            {
                out.insert(fiber.name.clone());
            }
        }
        for (plugin, provides) in &self.known_providers {
            if plugin != except && provides.iter().any(|p| p == name) {
                out.insert(plugin.clone());
            }
        }
        out.into_iter().collect()
    }

    pub(crate) fn declare(&mut self, plugin: &str, services: &[&str]) {
        self.known_providers.push((
            plugin.to_owned(),
            services.iter().map(|s| (*s).to_owned()).collect(),
        ));
    }

    pub(crate) fn record_emit_failure(&mut self, failure: String) {
        if self.emit_failures.len() < MAX_EMIT_FAILURES {
            self.emit_failures.push(failure);
        }
    }
}

/// The owner of all runtime state. Cloning gives another handle to the same runtime.
#[derive(Clone)]
pub struct Runtime {
    shared: Arc<Shared>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

impl Runtime {
    /// A runtime with a root scope and a root fiber named `root`.
    #[must_use]
    pub fn new() -> Self {
        let state = State {
            scopes: vec![ScopeData {
                parent: None,
                isolated: HashSet::new(),
                services: HashMap::new(),
            }],
            fibers: vec![FiberData {
                name: "root".to_owned(),
                scope: ScopeId(0),
                state: FiberState::Active,
                spec: None,
                effects: Vec::new(),
                failures: Vec::new(),
                error: None,
            }],
            listeners: HashMap::new(),
            next_listener: 0,
            emit_failures: Vec::new(),
            guards: Vec::new(),
            known_providers: Vec::new(),
            settling: false,
        };
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(state),
            }),
        }
    }

    /// The root context (scope 0, fiber `root`).
    #[must_use]
    pub fn ctx(&self) -> Ctx {
        Ctx {
            shared: self.shared.clone(),
            scope: ScopeId(0),
            fiber: FiberId(0),
        }
    }

    /// Installs a guard consulted before every service is provided.
    /// Only the host holds the `Runtime`; plugins receive a [`Ctx`] and cannot add or remove guards.
    /// A guard runs under the runtime lock and must not call back into the runtime.
    pub fn guard_provide(&self, guard: ProvideGuard) {
        self.shared.lock().guards.push(guard);
    }

    /// Records that `plugin` (not necessarily loaded) provides `services`, for diagnostics.
    pub fn declare_provider(&self, plugin: &str, services: &[&str]) {
        self.shared.lock().declare(plugin, services);
    }

    /// Starts every pending fiber whose required services are available, until nothing changes.
    pub async fn settle(&self) {
        settle(&self.shared).await;
    }

    /// Disposes every fiber (children before the root's own effects, in reverse order).
    pub async fn dispose(&self) {
        dispose_fiber(&self.shared, FiberId(0), Final::Disposed).await;
    }

    /// A snapshot of every fiber's state, waits, effects and failures, plus dependency cycles.
    #[must_use]
    pub fn diagnostics(&self) -> Diagnostics {
        let state = self.shared.lock();
        let fibers = state
            .fibers
            .iter()
            .enumerate()
            .map(|(i, f)| FiberReport {
                name: f.name.clone(),
                state: f.state,
                waiting_for: if f.state == FiberState::Pending {
                    state.missing(FiberId(i))
                } else {
                    Vec::new()
                },
                effects: f.effects.iter().map(|e| e.label.clone()).collect(),
                failures: f.failures.clone(),
                error: f.error.clone(),
            })
            .collect();
        Diagnostics {
            fibers,
            cycles: cycles(&state),
            emit_failures: state.emit_failures.clone(),
        }
    }
}

/// One fiber in [`Diagnostics`].
#[derive(Debug, Clone)]
pub struct FiberReport {
    /// The plugin name.
    pub name: String,
    /// Its state.
    pub state: FiberState,
    /// Required services it waits for (pending fibers only).
    pub waiting_for: Vec<String>,
    /// Labels of its live effects, in registration order.
    pub effects: Vec<String>,
    /// Disposer failures and panics recorded while unloading.
    pub failures: Vec<String>,
    /// The error that made it fail, if any.
    pub error: Option<String>,
}

/// Runtime diagnostics.
#[derive(Debug, Clone)]
pub struct Diagnostics {
    /// Every fiber, in creation order.
    pub fibers: Vec<FiberReport>,
    /// Dependency cycles among pending fibers, as service names, first name repeated at the end.
    pub cycles: Vec<Vec<String>>,
    /// Errors isolated from `emit` listeners.
    pub emit_failures: Vec<String>,
}

impl Diagnostics {
    /// The report of the first fiber named `name`.
    #[must_use]
    pub fn fiber(&self, name: &str) -> Option<&FiberReport> {
        self.fibers.iter().find(|f| f.name == name)
    }
}

fn cycles(state: &State) -> Vec<Vec<String>> {
    // Edges between pending fibers: f --name--> g when f misses `name` and g declares it.
    let pending: Vec<usize> = (0..state.fibers.len())
        .filter(|&i| state.fibers[i].state == FiberState::Pending)
        .collect();
    let mut edges: HashMap<usize, Vec<(String, usize)>> = HashMap::new();
    for &f in &pending {
        for name in state.missing(FiberId(f)) {
            for &g in &pending {
                if let Some(spec) = &state.fibers[g].spec
                    && spec.provides.contains(&name)
                {
                    edges.entry(f).or_default().push((name.clone(), g));
                }
            }
        }
    }
    let mut found: Vec<Vec<String>> = Vec::new();
    let mut seen_sets: HashSet<BTreeSet<String>> = HashSet::new();
    for &start in &pending {
        let mut stack = vec![(start, Vec::<String>::new(), vec![start])];
        while let Some((node, names, path)) = stack.pop() {
            for (name, next) in edges.get(&node).into_iter().flatten() {
                let mut names = names.clone();
                names.push(name.clone());
                if *next == start {
                    let set: BTreeSet<String> = names.iter().cloned().collect();
                    if seen_sets.insert(set) {
                        let mut cycle = names.clone();
                        cycle.push(names[0].clone());
                        found.push(cycle);
                    }
                } else if !path.contains(next) {
                    let mut path = path.clone();
                    path.push(*next);
                    stack.push((*next, names, path));
                }
            }
        }
    }
    found
}

/// A handle to the current plugin's place in the runtime: its scope and its fiber.
///
/// Everything registered through a `Ctx` (services, listeners, child plugins, effects) is an
/// effect of that fiber and is undone, in reverse order, when the fiber unloads.
#[derive(Clone)]
pub struct Ctx {
    pub(crate) shared: Arc<Shared>,
    scope: ScopeId,
    fiber: FiberId,
}

impl std::fmt::Debug for Ctx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ctx")
            .field("plugin", &self.plugin_name())
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

impl Ctx {
    /// The name of the plugin this context belongs to, used for attribution.
    #[must_use]
    pub fn plugin_name(&self) -> String {
        self.shared.lock().fibers[self.fiber.0].name.clone()
    }

    /// A child scope in which `names` are isolated: services with those names provided inside it
    /// stay inside it. Other names still resolve to the shared registry.
    #[must_use]
    pub fn isolate(&self, names: &[&str]) -> Ctx {
        let mut state = self.shared.lock();
        state.scopes.push(ScopeData {
            parent: Some(self.scope),
            isolated: names.iter().map(|s| (*s).to_owned()).collect(),
            services: HashMap::new(),
        });
        let scope = ScopeId(state.scopes.len() - 1);
        Ctx {
            shared: self.shared.clone(),
            scope,
            fiber: self.fiber,
        }
    }

    /// The service under `key`, if provided and of that type.
    #[must_use]
    pub fn get<T: ?Sized + Send + Sync + 'static>(&self, key: &ServiceKey<T>) -> Option<Arc<T>> {
        let state = self.shared.lock();
        let s = state.storage_scope(self.scope, key.name);
        state.scopes[s.0]
            .services
            .get(key.name)
            .and_then(|slot| slot.value.downcast_ref::<Arc<T>>().cloned())
    }

    /// The service of type `T` under its default name.
    #[must_use]
    pub fn service<T: ?Sized + Service>(&self) -> Option<Arc<T>> {
        self.get(&T::key())
    }

    /// Whether a service named `name` is visible from this scope.
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        self.shared.lock().has(self.scope, name)
    }

    /// Provides `value` under `key` as an effect of this fiber.
    ///
    /// # Errors
    ///
    /// [`Error::Refused`] when a provide guard refuses, [`Error::AlreadyProvided`] when the name is
    /// taken in its storage scope.
    pub fn provide<T: ?Sized + Send + Sync + 'static>(
        &self,
        key: &ServiceKey<T>,
        value: Arc<T>,
    ) -> Result<()> {
        let name = key.name.to_owned();
        {
            let mut state = self.shared.lock();
            let request = ProvideRequest {
                name: name.clone(),
                plugin: state.fibers[self.fiber.0].name.clone(),
            };
            for guard in &state.guards {
                guard(&request).map_err(|reason| Error::Refused {
                    name: name.clone(),
                    plugin: request.plugin.clone(),
                    reason,
                })?;
            }
            let s = state.storage_scope(self.scope, &name);
            if state.scopes[s.0].services.contains_key(&name) {
                return Err(Error::AlreadyProvided(name));
            }
            state.scopes[s.0].services.insert(
                name.clone(),
                Slot {
                    value: Box::new(value),
                    owner: self.fiber,
                },
            );
        }
        let shared = self.shared.clone();
        let scope = self.scope;
        let owner = self.fiber;
        let label = format!("provide {name}");
        self.add_disposer(
            &label,
            Disposer::new(move || async move {
                {
                    let mut state = shared.lock();
                    let s = state.storage_scope(scope, &name);
                    let services = &mut state.scopes[s.0].services;
                    if services.get(&name).is_some_and(|slot| slot.owner == owner) {
                        services.remove(&name);
                    }
                }
                unload_dependents(&shared, &name).await;
                Ok(())
            }),
        );
        Ok(())
    }

    /// Registers `disposer` as an effect of this fiber.
    pub fn add_disposer(&self, label: &str, disposer: Disposer) {
        self.shared.lock().fibers[self.fiber.0]
            .effects
            .push(EffectEntry {
                label: label.to_owned(),
                disposer,
            });
    }

    /// Runs `acquire` and registers the disposer it returns as an effect of this fiber.
    ///
    /// # Errors
    ///
    /// The error of `acquire`; nothing is registered then.
    pub async fn effect<Fut>(&self, label: &str, acquire: Fut) -> Result<(), BoxError>
    where
        Fut: Future<Output = Result<Disposer, BoxError>>,
    {
        let disposer = acquire.await?;
        self.add_disposer(label, disposer);
        Ok(())
    }

    /// Loads a typed plugin with `config` as a child fiber of this one.
    pub async fn plugin<P: Plugin>(&self, config: P::Config) -> FiberHandle {
        self.load(PluginSpec::of::<P>(config)).await
    }

    /// Loads a plugin from its spec as a child fiber in this scope, then settles the runtime.
    pub async fn load(&self, spec: PluginSpec) -> FiberHandle {
        let id = {
            let mut state = self.shared.lock();
            state.fibers.push(FiberData {
                name: spec.name.clone(),
                scope: self.scope,
                state: FiberState::Pending,
                spec: Some(spec.clone()),
                effects: Vec::new(),
                failures: Vec::new(),
                error: None,
            });
            FiberId(state.fibers.len() - 1)
        };
        let shared = self.shared.clone();
        self.add_disposer(
            &format!("plugin {}", spec.name),
            Disposer::new(move || async move {
                dispose_fiber(&shared, id, Final::Disposed).await;
                Ok(())
            }),
        );
        settle(&self.shared).await;
        FiberHandle {
            shared: self.shared.clone(),
            id,
        }
    }
}

/// A handle to a loaded plugin's fiber.
#[derive(Clone)]
pub struct FiberHandle {
    shared: Arc<Shared>,
    id: FiberId,
}

impl std::fmt::Debug for FiberHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FiberHandle")
            .field("name", &self.name())
            .field("state", &self.state())
            .finish()
    }
}

impl FiberHandle {
    /// The plugin's name.
    #[must_use]
    pub fn name(&self) -> String {
        self.shared.lock().fibers[self.id.0].name.clone()
    }

    /// The fiber's state.
    #[must_use]
    pub fn state(&self) -> FiberState {
        self.shared.lock().fibers[self.id.0].state
    }

    /// Succeeds when the plugin is active.
    ///
    /// # Errors
    ///
    /// [`Error::Pending`] naming each missing service and its known providers,
    /// [`Error::PluginFailed`] or [`Error::Disposed`].
    pub fn ready(&self) -> Result<()> {
        let state = self.shared.lock();
        let fiber = &state.fibers[self.id.0];
        match fiber.state {
            FiberState::Active => Ok(()),
            FiberState::Pending | FiberState::Loading => Err(Error::Pending {
                plugin: fiber.name.clone(),
                missing: state
                    .missing(self.id)
                    .into_iter()
                    .map(|name| MissingService {
                        candidates: state.candidates(&name, &fiber.name),
                        name,
                    })
                    .collect(),
            }),
            FiberState::Failed => Err(Error::PluginFailed {
                plugin: fiber.name.clone(),
                message: fiber.error.clone().unwrap_or_default(),
            }),
            FiberState::Unloading | FiberState::Disposed => {
                Err(Error::Disposed(fiber.name.clone()))
            }
        }
    }

    /// Disposes the plugin: its effects are torn down in reverse order and it never restarts.
    pub async fn dispose(&self) {
        dispose_fiber(&self.shared, self.id, Final::Disposed).await;
        settle(&self.shared).await;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Final {
    Pending,
    Disposed,
}

fn panic_message(panic: &(dyn Any + Send)) -> String {
    if let Some(s) = panic.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = panic.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic".to_owned()
    }
}

async fn run_effects(shared: &Arc<Shared>, id: FiberId) {
    let effects = std::mem::take(&mut shared.lock().fibers[id.0].effects);
    for effect in effects.into_iter().rev() {
        let outcome = AssertUnwindSafe(effect.disposer.run()).catch_unwind().await;
        let failure = match outcome {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(format!("{}: {e}", effect.label)),
            Err(panic) => Some(format!(
                "{}: panicked: {}",
                effect.label,
                panic_message(&*panic)
            )),
        };
        if let Some(failure) = failure {
            shared.lock().fibers[id.0].failures.push(failure);
        }
    }
}

fn dispose_fiber(
    shared: &Arc<Shared>,
    id: FiberId,
    end: Final,
) -> futures::future::BoxFuture<'_, ()> {
    Box::pin(async move {
        {
            let mut state = shared.lock();
            let fiber = &mut state.fibers[id.0];
            match fiber.state {
                FiberState::Disposed | FiberState::Unloading => return,
                FiberState::Pending | FiberState::Failed if end == Final::Pending => return,
                _ => fiber.state = FiberState::Unloading,
            }
        }
        run_effects(shared, id).await;
        let mut state = shared.lock();
        state.fibers[id.0].state = match end {
            Final::Pending => FiberState::Pending,
            Final::Disposed => FiberState::Disposed,
        };
    })
}

async fn unload_dependents(shared: &Arc<Shared>, name: &str) {
    let dependents: Vec<FiberId> = {
        let state = shared.lock();
        (0..state.fibers.len())
            .map(FiberId)
            .filter(|&id| {
                let fiber = &state.fibers[id.0];
                fiber.state == FiberState::Active
                    && fiber.spec.as_ref().is_some_and(|spec| {
                        spec.requirements
                            .iter()
                            .any(|r| !r.optional && r.name == name)
                    })
                    && !state.has(fiber.scope, name)
            })
            .collect()
    };
    for id in dependents {
        dispose_fiber(shared, id, Final::Pending).await;
    }
}

async fn settle(shared: &Arc<Shared>) {
    {
        let mut state = shared.lock();
        if state.settling {
            return;
        }
        state.settling = true;
    }
    loop {
        let next = {
            let mut state = shared.lock();
            let ready = (0..state.fibers.len()).map(FiberId).find(|&id| {
                state.fibers[id.0].state == FiberState::Pending && state.missing(id).is_empty()
            });
            let Some(id) = ready else {
                state.settling = false;
                return;
            };
            let fiber = &mut state.fibers[id.0];
            fiber.state = FiberState::Loading;
            fiber.error = None;
            let start = fiber.spec.as_ref().map(|s| s.start.clone());
            start.map(|start| (id, fiber.scope, start))
        };
        let Some((id, scope, start)) = next else {
            continue;
        };
        let ctx = Ctx {
            shared: shared.clone(),
            scope,
            fiber: id,
        };
        let outcome = AssertUnwindSafe(start(ctx)).catch_unwind().await;
        let error = match outcome {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(e.to_string()),
            Err(panic) => Some(format!("panicked: {}", panic_message(&*panic))),
        };
        match error {
            None => {
                let mut state = shared.lock();
                if state.fibers[id.0].state == FiberState::Loading {
                    state.fibers[id.0].state = FiberState::Active;
                }
            }
            Some(error) => {
                run_effects(shared, id).await;
                let mut state = shared.lock();
                state.fibers[id.0].state = FiberState::Failed;
                state.fibers[id.0].error = Some(error);
            }
        }
    }
}
