//! Capability providers: who issues `provider:resource#access` for a grant.
//!
//! The `providers` service maps a provider name (the part before `:`) to whatever issues it - a
//! native plugin, or a protocol or script plugin registered by [`ProviderExtension`]. No
//! provider is privileged: disabling one plugin and installing another that declares the same
//! provider name replaces it.
//!
//! For plugin providers the host journals the intent (the provider's revoke kind, payload
//! `{capability}`) before asking the plugin to issue, and commits the plugin's handle after.
//! If the plugin crashes in between, the intent stays journaled and a rollback or `cy gc`
//! compensates it with no handle.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use cylinder_core::{BoxError, Cause, Ctx, Disposer, DynamicKind, FiberRecord, Journal, Service};
use cylinder_plugin_host::{Extension, PluginRef, fiber_info};
use cylinder_plugin_sdk::manifest::{PROVIDER_KIND_VERSION, provider_payload};
use cylinder_plugin_sdk::protocol::{ProviderIssueParams, ProviderIssueResult, method};
use futures::future::BoxFuture;
use serde_json::{Value, json};

use crate::kernel::Capability;

/// What a provider issues for.
#[derive(Debug, Clone)]
pub struct IssueRequest {
    /// The capability.
    pub capability: Capability,
    /// The grant's durable fiber.
    pub fiber: FiberRecord,
}

/// Issues leases for one provider name.
pub trait CapabilityProvider: Send + Sync {
    /// Issues `request.capability` for the grant; returns what the grant result carries.
    /// Undo steps are journaled on `request.fiber` before their side effects.
    fn issue(&self, request: IssueRequest) -> BoxFuture<'static, Result<Value, BoxError>>;
}

type Entry = (String, Arc<dyn CapabilityProvider>);

/// The `providers` service.
#[derive(Default)]
pub struct Providers {
    map: Mutex<BTreeMap<String, Entry>>,
}

impl std::fmt::Debug for Providers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Providers")
            .field("names", &self.names())
            .finish()
    }
}

impl Service for Providers {
    const NAME: &'static str = "providers";
}

impl Providers {
    fn map(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Entry>> {
        self.map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Registers `provider` under `name` as an effect of the plugin behind `ctx`.
    ///
    /// # Errors
    ///
    /// Another plugin already provides `name`.
    pub fn register(
        self: &Arc<Self>,
        ctx: &Ctx,
        name: &str,
        provider: Arc<dyn CapabilityProvider>,
    ) -> Result<(), String> {
        let plugin = ctx.plugin_name();
        {
            let mut map = self.map();
            if let Some((other, _)) = map.get(name) {
                return Err(format!(
                    "capability provider `{name}` is already provided by `{other}`"
                ));
            }
            map.insert(name.to_owned(), (plugin.clone(), provider));
        }
        let this = self.clone();
        let name = name.to_owned();
        ctx.add_disposer(
            &format!("provider {name}"),
            Disposer::sync(move || {
                let mut map = this.map();
                if map.get(&name).is_some_and(|(p, _)| *p == plugin) {
                    map.remove(&name);
                }
                Ok(())
            }),
        );
        Ok(())
    }

    /// The provider for `name` and the plugin that registered it.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<(String, Arc<dyn CapabilityProvider>)> {
        self.map().get(name).cloned()
    }

    /// Every registered provider name.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.map().keys().cloned().collect()
    }
}

/// Registers every provider a loaded plugin's manifest declares.
pub struct ProviderExtension {
    journal: Arc<Journal>,
}

impl ProviderExtension {
    /// The extension, journaling plugin providers' intents in `journal`.
    #[must_use]
    pub fn new(journal: Arc<Journal>) -> Self {
        Self { journal }
    }
}

impl Extension for ProviderExtension {
    fn apply(&self, plugin: &PluginRef, ctx: &Ctx) -> Result<(), String> {
        let installed = plugin.installed().map_err(|e| e.to_string())?;
        let m = &installed.manifest;
        if m.providers.is_empty() {
            return Ok(());
        }
        let providers = ctx
            .service::<Providers>()
            .ok_or("the `providers` service is not available")?;
        for name in m.providers.keys() {
            providers.register(
                ctx,
                name,
                Arc::new(PluginProvider {
                    plugin: plugin.clone(),
                    provider: name.clone(),
                    kind: m.provider_kind(name),
                    journal: self.journal.clone(),
                }),
            )?;
        }
        Ok(())
    }
}

struct PluginProvider {
    plugin: PluginRef,
    provider: String,
    kind: String,
    journal: Arc<Journal>,
}

impl CapabilityProvider for PluginProvider {
    fn issue(&self, request: IssueRequest) -> BoxFuture<'static, Result<Value, BoxError>> {
        let plugin = self.plugin.clone();
        let provider = self.provider.clone();
        let journal = self.journal.clone();
        let fields = provider_payload();
        let kind = DynamicKind {
            kind: self.kind.clone(),
            version: PROVIDER_KIND_VERSION,
            validate: Arc::new(move |v| fields.validate(v)),
        };
        Box::pin(async move {
            let cause = Cause::new(plugin.name());
            let capability = request.capability.to_string();
            let intent = journal.intent_dynamic(
                &cause,
                &request.fiber.id,
                &kind,
                &format!("lease {capability}"),
                &json!({ "capability": capability }),
            )?;
            let params = ProviderIssueParams {
                provider,
                capability,
                fiber: fiber_info(&request.fiber),
            };
            // On failure the intent stays: the side effect may have happened, so rollback
            // compensates it with no handle.
            let out = plugin
                .request(method::PROVIDER_ISSUE, serde_json::to_value(&params)?)
                .await?;
            let result: ProviderIssueResult = serde_json::from_value(out)?;
            journal.commit_dynamic(&cause, intent, &kind.kind, &result.handle)?;
            Ok(result.lease)
        })
    }
}
