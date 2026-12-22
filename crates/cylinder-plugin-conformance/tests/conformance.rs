//! The conformance suite against the native twin and the TypeScript, Python and prebuilt Rust
//! samples (real processes).

use std::path::Path;

use cylinder_core::{Cause, DynamicKind};
use cylinder_plugin_conformance::{Harness, sample, scenarios, test_options};
use cylinder_plugin_host::{HostOptions, fiber_info};
use cylinder_plugin_sdk::protocol::{
    GuardCapability, GuardRequester, GuardReviewParams, code, method,
};
use serde_json::json;

fn rs_binary() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_conformance-plugin"))
}

async fn harness(dir: &Path, suffix: &str) -> Harness {
    let installed = sample(suffix, Some(rs_binary()), dir);
    let h = Harness::new(&dir.join("cy.db"), vec![installed], test_options(), false).await;
    for f in &h.fibers {
        f.ready().unwrap();
    }
    h
}

/// Scenarios that only exist across the process boundary.
#[expect(clippy::too_many_lines, reason = "one scenario over every sample")]
async fn protocol_only(h: &Harness, s: &str) {
    let svc = format!("greeter-{s}");
    let p = format!("conformance-{s}");

    // Undeclared host service, dispatch and registration are refused.
    let forbidden = h.call(&svc, "forbidden", json!({})).await.unwrap();
    assert_eq!(forbidden["code"], json!(code::UNDECLARED), "{s}");
    let dispatch = h
        .call(&svc, "undeclared_dispatch", json!({}))
        .await
        .unwrap();
    assert_eq!(dispatch["code"], json!(code::UNDECLARED), "{s}");
    let reg = h.call(&svc, "register", json!({})).await.unwrap();
    assert_eq!(
        reg,
        json!({ "declared": null, "undeclared": code::UNDECLARED }),
        "{s}"
    );

    // A spent `next` token is refused.
    let out = h
        .ctx()
        .waterfall::<cylinder_plugin_conformance::SampleDecide, _, _>(
            cylinder_plugin_conformance::DecideArgs {
                value: "twice".to_owned(),
            },
            |_| async move { Ok("inner".to_owned()) },
        )
        .await
        .unwrap();
    assert_eq!(out, format!("twice:{}", code::NEXT_TOKEN), "{s}");

    // Commands.
    let ok = h
        .host
        .run_command(&format!("hello-{s}"), vec!["a".into(), "b".into()])
        .await
        .unwrap();
    assert_eq!(
        (ok.exit, ok.output.as_str()),
        (0, format!("hello from {p}: a b").as_str())
    );
    let fail = h
        .host
        .run_command(&format!("hello-{s}"), vec!["fail".into()])
        .await
        .unwrap();
    assert_eq!(fail.exit, 5);

    // Provider issue + the provider kind's compensator through the journal.
    let cause = Cause::new("host");
    let fiber = h
        .journal
        .open_fiber(&cause, "grant", &json!({ "name": "g1" }), None)
        .unwrap();
    let record = h.journal.fiber(&fiber).unwrap();
    let capability = format!("sample-{s}:acme/app#read");
    let kind = DynamicKind {
        kind: format!("{p}.sample-{s}.revoke"),
        version: 1,
        validate: std::sync::Arc::new(|_| Ok(())),
    };
    let intent = h
        .journal
        .intent_dynamic(
            &cause,
            &fiber,
            &kind,
            "lease",
            &json!({ "capability": capability, "run": "r_1" }),
        )
        .unwrap();
    let effect_id = intent.id;
    let issued = h
        .host
        .plugin(&p)
        .request(
            method::PROVIDER_ISSUE,
            json!({ "provider": format!("sample-{s}"), "capability": capability, "fiber": fiber_info(&record),
                    "run": "r_1", "expires_at": 1 }),
        )
        .await
        .unwrap();
    assert_eq!(
        issued["variables"],
        json!({ "SAMPLE_TOKEN": format!("tok-{capability}") })
    );
    h.journal
        .commit_dynamic(&cause, intent, &kind.kind, &issued["handle"])
        .unwrap();

    // The plugin journals its own declared kind; an undeclared kind is refused.
    let j = h
        .call(
            &svc,
            "journal_effect",
            json!({ "fiber": fiber, "item": "a1" }),
        )
        .await
        .unwrap();
    assert!(j["intent"].is_i64(), "{s}: {j}");
    let refused = h
        .call(&svc, "journal_undeclared", json!({ "fiber": fiber }))
        .await
        .unwrap();
    assert_eq!(refused["code"], json!(code::UNDECLARED), "{s}");

    let report = h.journal.dispose_fiber(&cause, &fiber).await.unwrap();
    assert!(report.complete, "{s}: {report:?}");
    assert_eq!(report.disposed, 2, "{s}: {report:?}");
    let revoked = h
        .shared(&format!("shared/revoked/{s}/{effect_id}"))
        .unwrap();
    assert_eq!(
        revoked["payload"],
        json!({ "capability": capability, "run": "r_1" })
    );
    assert_eq!(
        revoked["handle"],
        json!({ "token_ref": capability, "run": "r_1" })
    );
    assert_eq!(
        h.shared(&format!("shared/cleaned/{s}/a1")),
        Some(json!(true))
    );

    // A flood of stderr does not break the protocol and reaches the log.
    let logged = h.call(&svc, "log", json!({ "lines": 2000 })).await.unwrap();
    assert_eq!(logged, json!("logged"));
    let greet = h
        .call(&svc, "greet", json!({ "name": "after" }))
        .await
        .unwrap();
    assert_eq!(greet, json!("hi, after"));
    for _ in 0..100 {
        if h.host
            .logs()
            .iter()
            .any(|(pl, l)| *pl == p && l.starts_with("log line 1999"))
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        h.host
            .logs()
            .iter()
            .any(|(pl, l)| *pl == p && l.starts_with("log line 1999")),
        "{s}: stderr lines reach the log"
    );

    // One process served everything.
    assert_eq!(h.host.spawned(), vec![p.clone()], "{s}");
}

fn request(capability: &str) -> GuardReviewParams {
    let requester = GuardRequester {
        role: "job".to_owned(),
        harness: None,
        parent_grant: Some("g_1".to_owned()),
        observed: None,
    };
    GuardReviewParams {
        box_name: "devbox".to_owned(),
        requester,
        job: Some("w1".to_owned()),
        profile: None,
        repos: Vec::new(),
        mode: "user".to_owned(),
        idle_ttl_ms: 1,
        max_ttl_ms: 1,
        scopes: None,
        command: None,
        capabilities: vec![GuardCapability {
            capability: capability.to_owned(),
            level: "auto".to_owned(),
            labels: Vec::new(),
        }],
        requester_says: None,
    }
}

/// The guard: no objection, a denial, and each way to fail, on a host that confines it.
async fn guard(suffix: &str) {
    for (capability, expected) in [
        ("demo:open#read", Ok(json!({}))),
        (
            "demo:forbidden#read",
            Ok(json!({
                "levels": { "demo:forbidden#read": "deny" }, "max_ttl_ms": 600_000,
                "reason": format!("refused by {suffix}"),
            })),
        ),
        ("demo:crash#read", Err("plugin-crashed")),
        ("demo:hang#read", Err("plugin-timeout")),
        ("demo:flood#read", Err("plugin-flooded")),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let installed = sample(suffix, Some(rs_binary()), dir.path());
        let options = HostOptions {
            confined: true,
            ..test_options()
        };
        let h = Harness::new(&dir.path().join("cy.db"), vec![installed], options, false).await;
        let limit =
            std::time::Duration::from_secs(if capability.contains("hang") { 3 } else { 15 });
        let plugin = h.host.plugin(&format!("conformance-{suffix}"));
        let answer = plugin.review(&request(capability), limit).await;
        assert_eq!(
            answer.map_err(|e| e.code()),
            expected,
            "{suffix} {capability}"
        );
        h.close().await;
    }
}

#[tokio::test]
async fn the_typescript_guard_conforms() {
    guard("ts").await;
}

#[tokio::test]
async fn the_python_guard_conforms() {
    guard("py").await;
}

#[tokio::test]
async fn the_prebuilt_rust_guard_conforms() {
    guard("rs").await;
}

async fn conform(suffix: &str) {
    let dir = tempfile::tempdir().unwrap();
    let h = harness(dir.path(), suffix).await;
    scenarios::all(&h, suffix).await;
    protocol_only(&h, suffix).await;
    h.close().await;
}

#[tokio::test]
async fn typescript_sample_conforms() {
    conform("ts").await;
}

#[tokio::test]
async fn python_sample_conforms() {
    conform("py").await;
}

#[tokio::test]
async fn prebuilt_rust_sample_conforms() {
    conform("rs").await;
}

#[tokio::test]
async fn native_twin_passes_the_same_scenarios() {
    let dir = tempfile::tempdir().unwrap();
    let h = Harness::new(&dir.path().join("cy.db"), Vec::new(), test_options(), true).await;
    scenarios::all(&h, "native").await;
    assert_eq!(h.host.spawned(), Vec::<String>::new());
    h.close().await;
}

#[tokio::test]
async fn waterfall_chains_across_plugins() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = vec![
        sample("py", None, dir.path()),
        sample("ts", None, dir.path()),
    ];
    let h = Harness::new(&dir.path().join("cy.db"), plugins, test_options(), true).await;
    let out = h
        .ctx()
        .waterfall::<cylinder_plugin_conformance::SampleDecide, _, _>(
            cylinder_plugin_conformance::DecideArgs {
                value: "x".to_owned(),
            },
            |a| async move { Ok(format!("inner({})", a.value)) },
        )
        .await
        .unwrap();
    // Listener order: the native twin loaded first, then the plugins in name order (py, ts).
    assert_eq!(out, "inner(x+native+py+ts)!ts!py!native");
    h.close().await;
}
