//! runtime-diagnostics: scopes, providers and candidates.

use std::sync::Arc;

use cylinder_core::{FiberState, MissingService, PluginSpec, Runtime, ServiceKey};

const PROJECT: ServiceKey<String> = ServiceKey::new("project");

#[tokio::test]
async fn missing_service_names_its_providers() {
    let rt = Runtime::new();
    rt.declare_provider("store-sqlite", &["store"]);
    let consumer = rt
        .ctx()
        .load(PluginSpec::new("consumer", |_ctx| async { Ok(()) }).requires("store"))
        .await;
    assert_eq!(consumer.state(), FiberState::Pending);
    let diag = rt.diagnostics();
    let report = diag.fiber("consumer").unwrap();
    assert_eq!(report.scope, "root");
    assert_eq!(
        report.missing,
        [MissingService {
            name: "store".to_owned(),
            candidates: vec!["store-sqlite".to_owned()],
        }]
    );
}

#[tokio::test]
async fn provided_services_by_scope() {
    let rt = Runtime::new();
    let scope = rt.ctx().scope("project acme/app", &["project"]);
    scope
        .ctx()
        .provide(&PROJECT, Arc::new("acme/app".to_owned()))
        .unwrap();
    scope
        .ctx()
        .load(PluginSpec::new("reader", |_ctx| async { Ok(()) }).requires("project"))
        .await
        .ready()
        .unwrap();
    let diag = rt.diagnostics();
    let report = diag.scope("root > project acme/app").unwrap();
    assert_eq!(report.isolated, ["project"]);
    assert_eq!(report.services.len(), 1);
    assert_eq!(report.services[0].name, "project");
    assert_eq!(report.services[0].provider, "project acme/app");
    assert_eq!(
        diag.fiber("reader").unwrap().scope,
        "root > project acme/app"
    );
    assert_eq!(
        diag.fiber("project acme/app").unwrap().state,
        FiberState::Active
    );

    let json = serde_json::to_value(&diag).unwrap();
    assert_eq!(
        json["scopes"][1]["services"][0]["provider"],
        "project acme/app"
    );
    assert_eq!(json["fibers"][0]["state"], "active");
}
