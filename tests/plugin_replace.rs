//! No first-party plugin is privileged (X-2): disabling the native `github-app` stand-in and
//! installing a protocol plugin that provides `github` keeps typed consumers and the grant flow
//! working. A provider crashing mid-issue rolls the grant back (X-12).
//!
//! The real `github-app` plugin arrives with V2; the stand-in here has its shape: it provides the
//! typed `github` service and the `github` capability provider, and journals a revoke effect.

mod plugin_support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cylinder::kernel::{Kernel, Verdict};
use cylinder::plugins::providers::{CapabilityProvider, IssueRequest, Providers};
use cylinder::plugins::trust::{self, OwnerConfig};
use cylinder::plugins::{Session, bridge, native_config};
use cylinder_core::{
    BoxError, Catalog, Cause, Ctx, EffectKind, Journal, Plugin, ServiceKey, SharedState,
};
use cylinder_plugin_host::{Caller, JsonService};
use futures::future::BoxFuture;
use plugin_support::{end, grant, kernel, options, python_fixture, shared};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The typed `github` contract native consumers use.
trait GitHub: Send + Sync {
    fn token(&self, repo: &str) -> BoxFuture<'static, Result<String, BoxError>>;
}

const GITHUB: ServiceKey<dyn GitHub> = ServiceKey::new("github");

struct NativeGitHub;

impl GitHub for NativeGitHub {
    fn token(&self, repo: &str) -> BoxFuture<'static, Result<String, BoxError>> {
        let repo = repo.to_owned();
        Box::pin(async move { Ok(format!("native-token-{repo}")) })
    }
}

/// A plugin's `github` JSON service behind the typed contract.
struct RemoteGitHub(Arc<dyn JsonService>);

impl GitHub for RemoteGitHub {
    fn token(&self, repo: &str) -> BoxFuture<'static, Result<String, BoxError>> {
        let service = self.0.clone();
        let repo = repo.to_owned();
        Box::pin(async move {
            let caller = Caller {
                plugin: "native".to_owned(),
                ctx: None,
            };
            let out = service
                .call(&caller, "token", json!({ "repo": repo }))
                .await?;
            Ok(out.as_str().unwrap_or_default().to_owned())
        })
    }
}

struct NativeRevoke;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokePayload {
    capability: String,
}

impl EffectKind for NativeRevoke {
    const KIND: &'static str = "github-app.revoke";
    const VERSION: u32 = 1;
    type Payload = RevokePayload;
    type Handle = Value;
}

struct NativeProvider {
    journal: Arc<Journal>,
}

impl CapabilityProvider for NativeProvider {
    fn issue(&self, request: IssueRequest) -> BoxFuture<'static, Result<Value, BoxError>> {
        let journal = self.journal.clone();
        Box::pin(async move {
            let cause = Cause::new("github-app");
            let capability = request.capability.to_string();
            let intent = journal.intent::<NativeRevoke>(
                &cause,
                &request.fiber.id,
                "token",
                &RevokePayload {
                    capability: capability.clone(),
                },
            )?;
            journal.commit::<NativeRevoke>(&cause, intent, &json!({ "token_ref": capability }))?;
            Ok(json!({ "token": format!("native-token-{capability}") }))
        })
    }
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}

/// The native stand-in for V2's `github-app` plugin.
struct GithubApp;

impl Plugin for GithubApp {
    const NAME: &'static str = "github-app";
    type Config = Empty;
    type Deps = ();

    fn provides() -> &'static [&'static str] {
        &["github"]
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the trait asks for an async fn"
    )]
    async fn apply(ctx: Ctx, _config: Empty, (): ()) -> Result<(), BoxError> {
        let journal = ctx.service::<Journal>().ok_or("no journal")?;
        let providers = ctx.service::<Providers>().ok_or("no providers")?;
        let state = ctx.service::<SharedState>().ok_or("no state")?;
        ctx.provide(&GITHUB, Arc::new(NativeGitHub))?;
        providers.register(
            &ctx,
            "github",
            Arc::new(NativeProvider {
                journal: journal.clone(),
            }),
        )?;
        let writer = state.as_plugin("github-app");
        journal.compensator::<NativeRevoke, _, _>(&ctx, move |c| {
            let writer = writer.clone();
            async move {
                writer.put(
                    &format!("shared/revoked/native/{}", c.effect_id),
                    json!(c.payload.capability),
                    None,
                )?;
                Ok(())
            }
        });
        Ok(())
    }
}

const ALT_PLUGIN: &str = "\
@plugin.service('github', 'token')
def token(ctx, p):
    return 'plugin-token-' + p['repo']

@plugin.provider('github')
def issue(ctx, p):
    return {'lease': {'token': 'plugin-token-' + p['capability']}, 'handle': {'token_ref': p['capability']}}

@plugin.provider('deploy')
def deploy(ctx, p):
    if 'crash' in p['capability']:
        os._exit(3)
    return {'lease': {}, 'handle': {}}

@plugin.compensator('github-alt.github.revoke')
def revoke(ctx, p):
    ctx.call('state', 'put', {'key': 'shared/revoked/alt/%d' % p['effect_id'], 'value': {'payload': p['payload'], 'handle': p['handle']}})

@plugin.compensator('github-alt.deploy.revoke')
def revoke_deploy(ctx, p):
    ctx.call('state', 'put', {'key': 'shared/revoked/deploy/%d' % p['effect_id'], 'value': {'payload': p['payload'], 'handle': p['handle']}})
";

fn alt_plugin(root: &Path, with_github: bool) -> std::path::PathBuf {
    let manifest = if with_github {
        "provides = [\"github\"]\ninject = [\"state\"]\n[providers.github]\n[providers.deploy]"
    } else {
        "inject = [\"state\"]\n[providers.deploy]"
    };
    python_fixture(root, "github-alt", manifest, ALT_PLUGIN)
}

fn cylinder_bridge() -> cylinder_plugin_host::Bridge {
    bridge().service::<dyn GitHub, _, _>(
        "github",
        |native| {
            struct Export(Arc<dyn GitHub>);
            impl JsonService for Export {
                fn call(
                    &self,
                    _caller: &Caller,
                    method: &str,
                    params: Value,
                ) -> BoxFuture<'static, Result<Value, cylinder_plugin_sdk::RpcError>>
                {
                    let native = self.0.clone();
                    let method = method.to_owned();
                    Box::pin(async move {
                        match method.as_str() {
                            "token" => native
                                .token(params["repo"].as_str().unwrap_or_default())
                                .await
                                .map(Value::from)
                                .map_err(|e| {
                                    cylinder_plugin_sdk::RpcError::new(-32004, e.to_string())
                                }),
                            other => {
                                Err(cylinder_plugin_sdk::RpcError::new(-32601, other.to_owned()))
                            }
                        }
                    })
                }
            }
            Arc::new(Export(native)) as Arc<dyn JsonService>
        },
        |remote, _plugin| Arc::new(RemoteGitHub(remote)) as Arc<dyn GitHub>,
    )
}

/// Opens the owner config `text` (with `alt` installed through the trust model when given) and
/// a session loading the native catalog from the same file.
async fn open(root: &Path, text: &str, alt: Option<&Path>, k: &Kernel) -> Session {
    let state = root.join("state");
    let config_dir = root.join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(config_dir.join(trust::CONFIG_FILE), text).unwrap();
    let journal = cylinder::state::open(&state).unwrap();
    let mut config = OwnerConfig::load(&config_dir).unwrap();
    if let Some(alt) = alt {
        let cand = trust::candidate(alt, &config.publishers(), true).unwrap();
        trust::pin(
            &state,
            &mut config,
            &journal,
            &cand,
            "plugin.install",
            "auto",
            None,
        )
        .unwrap();
    }
    let approved = cylinder::plugins::approvals::all(journal.store()).unwrap();
    let (plugins, problems) = trust::installed(&state, &config, &approved);
    assert_eq!(problems, Vec::new());
    let native = native_config(&config).unwrap();
    Session::open_with(
        cylinder_bridge(),
        journal,
        k,
        plugins,
        options(Duration::from_secs(20)),
        None,
        |ctx| async move {
            let mut catalog = Catalog::new();
            catalog.register::<GithubApp>();
            for fiber in catalog.load(&ctx, &native).await.unwrap() {
                fiber.ready().unwrap();
            }
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn the_native_github_plugin_grants_end_to_end() {
    let root = tempfile::tempdir().unwrap();
    let k = kernel(vec![("github:*", Verdict::Auto)]);
    let s = open(
        root.path(),
        "[plugins.github-app]\nenabled = true\n",
        None,
        &k,
    )
    .await;
    let (fiber, leases) = grant(&s, &k, &["github:acme/app#contents=read"])
        .await
        .unwrap();
    assert_eq!(
        leases,
        vec![json!({ "token": "native-token-github:acme/app#contents=read" })]
    );
    let typed = s.runtime.ctx().get(&GITHUB).unwrap();
    assert_eq!(
        typed.token("acme/app").await.unwrap(),
        "native-token-acme/app"
    );
    end(&s, &fiber).await;
    assert_eq!(
        shared(&s, "shared/revoked/native/"),
        vec![json!("github:acme/app#contents=read")]
    );
    s.close().await;
}

#[tokio::test]
async fn a_protocol_plugin_replaces_the_github_plugin() {
    let root = tempfile::tempdir().unwrap();
    let alt = alt_plugin(&root.path().join("src"), true);
    let k = kernel(vec![("github:*", Verdict::Auto)]);
    let text = "# owner config\n[plugins.github-app]\nenabled = false\n";
    let s = open(root.path(), text, Some(&alt), &k).await;

    // Typed consumers get the plugin's service under the same contract.
    let typed = s.runtime.ctx().get(&GITHUB).unwrap();
    assert_eq!(
        typed.token("acme/app").await.unwrap(),
        "plugin-token-acme/app"
    );
    assert_eq!(
        s.providers.get("github").map(|p| p.0),
        Some("github-alt".to_owned())
    );

    let (fiber, leases) = grant(&s, &k, &["github:acme/app#contents=read"])
        .await
        .unwrap();
    assert_eq!(
        leases,
        vec![json!({ "token": "plugin-token-github:acme/app#contents=read" })]
    );
    end(&s, &fiber).await;
    let revoked = shared(&s, "shared/revoked/alt/");
    assert_eq!(
        revoked,
        vec![json!({
            "payload": { "capability": "github:acme/app#contents=read" },
            "handle": { "token_ref": "github:acme/app#contents=read" },
        })]
    );
    assert_eq!(shared(&s, "shared/revoked/native/"), Vec::<Value>::new());
    s.close().await;
}

#[tokio::test]
async fn both_enabled_is_a_conflict_not_a_silent_override() {
    let root = tempfile::tempdir().unwrap();
    let alt = alt_plugin(&root.path().join("src"), true);
    let k = kernel(vec![]);
    let s = open(
        root.path(),
        "[plugins.github-app]\nenabled = true\n",
        Some(&alt),
        &k,
    )
    .await;
    let report = s.runtime.diagnostics();
    let fiber = report.fiber("github-alt").unwrap();
    assert!(
        fiber
            .error
            .as_deref()
            .unwrap()
            .contains("`github` is already provided"),
        "{fiber:?}"
    );
    s.close().await;
}

#[tokio::test]
async fn a_provider_crashing_mid_issue_rolls_the_grant_back() {
    let root = tempfile::tempdir().unwrap();
    let alt = alt_plugin(&root.path().join("src"), false);
    let k = kernel(vec![
        ("github:*", Verdict::Auto),
        ("deploy:*", Verdict::Auto),
    ]);
    let s = open(
        root.path(),
        "[plugins.github-app]\nenabled = true\n",
        Some(&alt),
        &k,
    )
    .await;
    let err = grant(
        &s,
        &k,
        &["github:acme/app#contents=read", "deploy:crash-box#run"],
    )
    .await
    .unwrap_err();
    assert!(
        err.contains("plugin `github-alt` crashed (exit status 3)"),
        "{err}"
    );
    // The first capability was revoked, and the crashed provider's own intent was compensated
    // by a fresh plugin process, with no handle (the plugin never committed one).
    assert_eq!(
        shared(&s, "shared/revoked/native/"),
        vec![json!("github:acme/app#contents=read")]
    );
    assert_eq!(
        shared(&s, "shared/revoked/deploy/"),
        vec![json!({ "payload": { "capability": "deploy:crash-box#run" }, "handle": null })]
    );
    assert_eq!(s.host.spawned().len(), 2);
    s.close().await;
}
