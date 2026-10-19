//! Process-level host behaviour: version negotiation, lazy and eager start, crash, hang,
//! registration checks, tamper refusal, config validation, durable effects across hosts, and
//! script plugins.

use std::path::Path;
use std::time::Duration;

use cylinder_core::{Cause, FiberState};
use cylinder_plugin_conformance::{
    CountArgs, DecideArgs, Harness, SampleCollect, SampleDecide, SampleNotify, copy_tree,
    python_fixture, sample, test_options,
};
use cylinder_plugin_host::tree::tree_hash;
use cylinder_plugin_host::{HostOptions, Installed};
use serde_json::json;

fn rs_binary() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_conformance-plugin"))
}

fn installed(dir: &Path) -> Installed {
    Installed::from_dir(dir).unwrap()
}

async fn harness(root: &Path, plugins: Vec<Installed>) -> Harness {
    Harness::new(&root.join("cy.db"), plugins, test_options(), false).await
}

fn error_code(e: &cylinder_plugin_sdk::rpc::RpcError) -> String {
    e.data
        .as_ref()
        .and_then(|d| d["code"].as_str())
        .unwrap_or_default()
        .to_owned()
}

#[tokio::test]
async fn unknown_protocol_version_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let dir = python_fixture(
        root.path(),
        "old",
        r#"provides = ["old"]"#,
        "plugin.protocol_version = 'cylinder-plugin/99'\n\
         @plugin.service('old', 'x')\ndef x(ctx, p):\n    return 1\n",
    );
    let h = harness(root.path(), vec![installed(&dir)]).await;
    let err = h.call("old", "x", json!({})).await.unwrap_err();
    assert_eq!(error_code(&err), "plugin-protocol-version", "{err}");
    assert!(err.message.contains("cylinder-plugin/99"), "{err}");
    assert!(err.message.contains("cylinder-plugin/1"), "{err}");
    h.close().await;
}

#[tokio::test]
async fn only_the_plugin_on_the_path_starts() {
    let root = tempfile::tempdir().unwrap();
    let plugins = ["py", "ts", "rs"]
        .iter()
        .map(|s| sample(s, Some(rs_binary()), root.path()))
        .collect();
    let h = harness(root.path(), plugins).await;
    for f in &h.fibers {
        assert_eq!(f.state(), FiberState::Active);
    }
    // Loading registers everything and starts nothing.
    assert_eq!(h.host.spawned(), Vec::<String>::new());
    assert!(h.ctx().has("greeter-py") && h.ctx().has("greeter-ts") && h.ctx().has("greeter-rs"));
    assert_eq!(h.host.commands().len(), 3);
    h.call("greeter-ts", "greet", json!({ "name": "x" }))
        .await
        .unwrap();
    assert_eq!(h.host.spawned(), vec!["conformance-ts".to_owned()]);
    h.close().await;
}

#[tokio::test]
async fn security_listeners_start_eagerly() {
    let root = tempfile::tempdir().unwrap();
    let other = python_fixture(
        root.path(),
        "other",
        r#"provides = ["other"]"#,
        "@plugin.service('other', 'x')\ndef x(ctx, p):\n    return 1\n",
    );
    let plugins = vec![sample("py", None, root.path()), installed(&other)];
    let h = harness(root.path(), plugins).await;
    h.host.prepare(&[]).await.unwrap();
    assert_eq!(h.host.spawned(), Vec::<String>::new());
    assert!(h.host.bridge().is_security("sample/decide"));
    h.host.prepare(&["sample/decide"]).await.unwrap();
    assert_eq!(h.host.spawned(), vec!["conformance-py".to_owned()]);
    h.close().await;
}

#[tokio::test]
async fn a_security_listener_that_cannot_start_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("broken");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("cylinder-plugin.toml"),
        "name = \"broken\"\nversion = \"1\"\ncommand = [\"./missing-binary\"]\n\
         [[listen]]\nevent = \"sample/decide\"\nmode = \"waterfall\"\n",
    )
    .unwrap();
    let h = harness(root.path(), vec![installed(&dir)]).await;
    let err = h.host.prepare(&["sample/decide"]).await.unwrap_err();
    assert_eq!(err.code(), "plugin-spawn-failed", "{err}");
    let out = h
        .ctx()
        .waterfall::<SampleDecide, _, _>(
            DecideArgs {
                value: "x".to_owned(),
            },
            |_| async move { Ok("allowed".to_owned()) },
        )
        .await;
    assert!(
        out.is_err(),
        "the inner default must not be reached: {out:?}"
    );
    h.close().await;
}

#[tokio::test]
async fn a_crash_fails_pending_calls_and_a_later_call_restarts() {
    let root = tempfile::tempdir().unwrap();
    let h = harness(root.path(), vec![sample("py", None, root.path())]).await;
    let err = h.call("greeter-py", "crash", json!({})).await.unwrap_err();
    assert_eq!(error_code(&err), "plugin-crashed", "{err}");
    assert!(err.message.contains("exit status 3"), "{err}");
    let out = h
        .call("greeter-py", "greet", json!({ "name": "again" }))
        .await
        .unwrap();
    assert_eq!(out, json!("hi, again"));
    assert_eq!(h.host.spawned().len(), 2);
    h.close().await;
}

#[tokio::test]
async fn a_hung_call_times_out() {
    let root = tempfile::tempdir().unwrap();
    let options = HostOptions {
        call_timeout: Duration::from_millis(500),
        ..test_options()
    };
    let plugins = vec![sample("ts", None, root.path())];
    let h = Harness::new(&root.path().join("cy.db"), plugins, options, false).await;
    let started = std::time::Instant::now();
    let err = h.call("greeter-ts", "hang", json!({})).await.unwrap_err();
    assert_eq!(error_code(&err), "plugin-timeout", "{err}");
    assert!(started.elapsed() < Duration::from_secs(5));
    h.close().await;
}

#[tokio::test]
async fn listeners_on_bail_or_mismatched_events_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let cases = [
        (
            "on-bail",
            "sample/sync",
            "serial",
            Some("host-only `bail` event (synchronous)"),
        ),
        (
            "wrong-mode",
            "sample/decide",
            "serial",
            Some("is `waterfall`"),
        ),
        ("unknown", "nobody/fires", "emit", None),
    ];
    let plugins = cases
        .iter()
        .map(|(name, event, mode, _)| {
            installed(&python_fixture(
                root.path(),
                name,
                &format!("[[listen]]\nevent = \"{event}\"\nmode = \"{mode}\""),
                "",
            ))
        })
        .collect();
    let h = harness(root.path(), plugins).await;
    let report = h.runtime.diagnostics();
    for (name, _, _, message) in cases {
        let fiber = report.fiber(name).unwrap();
        if let Some(message) = message {
            assert_eq!(fiber.state, FiberState::Failed, "{name}");
            let error = fiber.error.clone().unwrap();
            assert!(error.contains(message), "{name}: {error}");
        } else {
            // An event this host never fires is left unwired, with a note in the log.
            assert_eq!(fiber.state, FiberState::Active, "{name}");
            assert!(
                h.host
                    .logs()
                    .iter()
                    .any(|(p, l)| p == name && l.contains("`nobody/fires` not wired"))
            );
        }
    }
    assert_eq!(h.host.spawned(), Vec::<String>::new());
    h.close().await;
}

#[tokio::test]
async fn a_bail_listener_in_a_manifest_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    let dir = python_fixture(
        root.path(),
        "bail",
        "[[listen]]\nevent = \"sample/sync\"\nmode = \"bail\"",
        "",
    );
    let err = Installed::from_dir(&dir).unwrap_err();
    assert_eq!(err.path, "listen.0.mode");
    assert!(err.message.contains("synchronous"), "{err}");
}

#[tokio::test]
async fn a_tampered_plugin_never_runs() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("store/conformance-py");
    copy_tree(
        &cylinder_plugin_conformance::repo().join("plugins/samples/conformance-py"),
        &dir,
    );
    let pin = tree_hash(&dir).unwrap();
    let mut plugin = installed(&dir).with_pin(pin.clone());
    plugin.config = cylinder_plugin_conformance::sample_config();
    let h = harness(root.path(), vec![plugin]).await;
    let ok = h.call("greeter-py", "greet", json!({ "name": "a" })).await;
    assert!(ok.is_ok(), "{ok:?}");
    h.close().await;

    std::fs::write(
        dir.join("plugin.py"),
        std::fs::read_to_string(dir.join("plugin.py")).unwrap() + "\n# changed\n",
    )
    .unwrap();
    let mut plugin = installed(&dir).with_pin(pin);
    plugin.config = cylinder_plugin_conformance::sample_config();
    let h = harness(root.path(), vec![plugin]).await;
    let err = h
        .call("greeter-py", "greet", json!({ "name": "a" }))
        .await
        .unwrap_err();
    assert_eq!(error_code(&err), "plugin-tampered", "{err}");
    assert_eq!(h.host.spawned(), Vec::<String>::new());
    h.close().await;
}

#[tokio::test]
async fn config_is_validated_before_start() {
    let root = tempfile::tempdir().unwrap();
    let plugin = sample("py", None, root.path()).with_config(json!({ "greeting": 5 }));
    let h = harness(root.path(), vec![plugin]).await;
    let report = h.runtime.diagnostics();
    let fiber = report.fiber("conformance-py").unwrap();
    assert_eq!(fiber.state, FiberState::Failed);
    let error = fiber.error.clone().unwrap();
    assert!(error.contains("`greeting` must be string"), "{error}");
    assert!(!h.ctx().has("greeter-py"));
    assert_eq!(h.host.spawned(), Vec::<String>::new());

    let unknown = sample("py", None, root.path()).with_config(json!({ "colour": "red" }));
    let h2 = Harness::new(
        &root.path().join("cy2.db"),
        vec![unknown],
        test_options(),
        false,
    )
    .await;
    let error = h2
        .runtime
        .diagnostics()
        .fiber("conformance-py")
        .unwrap()
        .error
        .clone()
        .unwrap();
    assert!(error.contains("unknown field `colour`"), "{error}");
    h.close().await;
    h2.close().await;
}

#[tokio::test]
async fn a_plugin_waits_for_its_injected_services() {
    let root = tempfile::tempdir().unwrap();
    let dir = python_fixture(root.path(), "needy", r#"inject = ["vault"]"#, "");
    let h = harness(root.path(), vec![installed(&dir)]).await;
    let err = h.fibers[0].ready().unwrap_err().to_string();
    assert!(err.contains("`vault`"), "{err}");
    h.close().await;
}

#[tokio::test]
async fn emit_starts_a_stopped_plugin_in_the_background() {
    let root = tempfile::tempdir().unwrap();
    let h = harness(root.path(), vec![sample("py", None, root.path())]).await;
    assert_eq!(h.host.spawned(), Vec::<String>::new());
    h.ctx().emit::<SampleNotify>(&CountArgs { n: 3 });
    assert_eq!(h.eventually("shared/notified/py").await, Some(json!(3)));
    assert_eq!(h.host.spawned(), vec!["conformance-py".to_owned()]);
    h.close().await;
}

#[tokio::test]
async fn unload_keeps_durable_effects_and_a_later_host_compensates() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("cy.db");
    let h = Harness::new(
        &db,
        vec![sample("rs", Some(rs_binary()), root.path())],
        test_options(),
        false,
    )
    .await;
    let cause = Cause::new("host");
    let fiber = h
        .journal
        .open_fiber(&cause, "grant", &json!({ "name": "g" }), None)
        .unwrap();
    h.call(
        "greeter-rs",
        "journal_effect",
        json!({ "fiber": fiber, "item": "b1" }),
    )
    .await
    .unwrap();
    h.fibers[0].dispose().await;
    assert_eq!(h.fibers[0].state(), FiberState::Disposed);
    let report = h.journal.report().unwrap();
    assert_eq!(report.effects.get("open"), Some(&1), "{report:?}");
    h.close().await;

    // A new process: nothing runs until the grant is disposed.
    let h = Harness::new(
        &db,
        vec![sample("rs", Some(rs_binary()), root.path())],
        test_options(),
        false,
    )
    .await;
    assert_eq!(h.host.spawned(), Vec::<String>::new());
    let report = h.journal.dispose_fiber(&cause, &fiber).await.unwrap();
    assert!(report.complete, "{report:?}");
    assert_eq!(h.host.spawned(), vec!["conformance-rs".to_owned()]);
    assert_eq!(h.shared("shared/cleaned/rs/b1"), Some(json!(true)));
    h.close().await;
}

fn script(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[tokio::test]
async fn script_observers_and_commands_run() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("notes");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("cylinder-plugin.toml"),
        "name = \"notes\"\nversion = \"1\"\nkind = \"script\"\n\
         [[listen]]\nevent = \"sample/collect\"\nmode = \"parallel\"\nrun = \"./observe.sh\"\n\
         [commands.note]\nrun = \"./note.sh\"\n",
    )
    .unwrap();
    let seen = root.path().join("seen.json");
    script(&dir, "observe.sh", &format!("cat > '{}'", seen.display()));
    script(&dir, "note.sh", "echo \"note: $*\"; exit 4");
    let h = harness(root.path(), vec![installed(&dir)]).await;
    h.ctx()
        .parallel::<SampleCollect>(CountArgs { n: 11 })
        .await
        .unwrap();
    let observed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&seen).unwrap()).unwrap();
    assert_eq!(observed, json!({ "n": 11 }));
    let out = h
        .host
        .run_command("note", vec!["x".into(), "y".into()])
        .await
        .unwrap();
    assert_eq!((out.exit, out.output.as_str()), (4, "note: x y\n"));
    h.close().await;
}

#[tokio::test]
async fn script_manifests_reject_protocol_only_features() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("bad");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("cylinder-plugin.toml"),
        "name = \"bad\"\nversion = \"1\"\nkind = \"script\"\n\
         [[listen]]\nevent = \"sample/decide\"\nmode = \"waterfall\"\nrun = \"./x.sh\"\n",
    )
    .unwrap();
    let err = Installed::from_dir(&dir).unwrap_err();
    assert_eq!(err.path, "listen.0.mode");
    assert!(err.message.contains("needs the full protocol"), "{err}");
}
