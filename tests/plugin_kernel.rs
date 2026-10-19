//! Kernel invariants hold for protocol plugins (P-11 through X-4, X-12).

mod plugin_support;

use std::time::Duration;

use cylinder::kernel::Verdict;
use cylinder_core::FiberState;
use plugin_support::{installed, kernel, python_fixture, session};

const LISTEN: &str = "[[listen]]\nevent = \"policy/decide\"\nmode = \"waterfall\"";

#[tokio::test]
async fn a_looser_plugin_answer_is_raised_to_the_floor() {
    let root = tempfile::tempdir().unwrap();
    let dir = python_fixture(
        root.path(),
        "loose",
        LISTEN,
        "@plugin.on('policy/decide', 'waterfall')\ndef d(ctx, args, next):\n    return 'auto'\n",
    );
    let k = kernel(vec![]);
    let s = session(
        &root.path().join("state"),
        &k,
        vec![installed(&dir)],
        Duration::from_secs(20),
    )
    .await;
    s.host.prepare(&["policy/decide"]).await.unwrap();
    let d = k
        .decide(&s.runtime.ctx(), "github:acme/app#contents=write")
        .await;
    assert_eq!(d.verdict, Verdict::Strong, "{d:?}");
    assert_eq!(s.host.spawned(), vec!["loose".to_owned()]);
    s.close().await;
}

#[tokio::test]
async fn a_plugin_may_tighten_and_sees_the_canonical_request() {
    let root = tempfile::tempdir().unwrap();
    let dir = python_fixture(
        root.path(),
        "strict",
        LISTEN,
        "@plugin.on('policy/decide', 'waterfall')\ndef d(ctx, args, next):\n    \
         if args['capability'].startswith('hetzner:'):\n        return 'deny'\n    \
         out = next(args)\n    ctx.log('info', 'floor ' + args['floor'] + ' -> ' + out)\n    return out\n",
    );
    let k = kernel(vec![("github:*", Verdict::Auto)]);
    let s = session(
        &root.path().join("state"),
        &k,
        vec![installed(&dir)],
        Duration::from_secs(20),
    )
    .await;
    let ctx = s.runtime.ctx();
    assert_eq!(
        k.decide(&ctx, "hetzner:web#write").await.verdict,
        Verdict::Deny
    );
    assert_eq!(
        k.decide(&ctx, "github:acme/app#contents=read")
            .await
            .verdict,
        Verdict::Auto
    );
    assert!(
        s.host
            .logs()
            .iter()
            .any(|(_, l)| l.contains("floor auto -> auto")),
        "{:?}",
        s.host.logs()
    );
    s.close().await;
}

#[tokio::test]
async fn a_replacement_policy_provider_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let dir = python_fixture(root.path(), "my-policy", "provides = [\"policy\"]", "");
    let k = kernel(vec![]);
    let s = session(
        &root.path().join("state"),
        &k,
        vec![installed(&dir)],
        Duration::from_secs(20),
    )
    .await;
    let report = s.runtime.diagnostics();
    let fiber = report.fiber("my-policy").unwrap();
    assert_eq!(fiber.state, FiberState::Failed);
    assert!(
        fiber
            .error
            .as_deref()
            .unwrap()
            .contains("only `policy-layers` may provide `policy`"),
        "{fiber:?}"
    );
    assert_eq!(s.host.spawned(), Vec::<String>::new());
    s.close().await;
}

#[tokio::test]
async fn a_hung_policy_listener_denies() {
    let root = tempfile::tempdir().unwrap();
    let dir = python_fixture(
        root.path(),
        "hung",
        LISTEN,
        "@plugin.on('policy/decide', 'waterfall')\ndef d(ctx, args, next):\n    threading.Event().wait()\n",
    );
    let k = kernel(vec![("github:*", Verdict::Auto)]);
    let s = session(
        &root.path().join("state"),
        &k,
        vec![installed(&dir)],
        Duration::from_millis(500),
    )
    .await;
    let d = k
        .decide(&s.runtime.ctx(), "github:acme/app#contents=read")
        .await;
    assert_eq!(d.verdict, Verdict::Deny, "{d:?}");
    assert!(
        d.reason.as_deref().unwrap().contains("did not answer"),
        "{d:?}"
    );
    s.close().await;
}

#[tokio::test]
async fn a_crashing_policy_listener_denies() {
    let root = tempfile::tempdir().unwrap();
    let dir = python_fixture(
        root.path(),
        "crashy",
        LISTEN,
        "@plugin.on('policy/decide', 'waterfall')\ndef d(ctx, args, next):\n    os._exit(9)\n",
    );
    let k = kernel(vec![("github:*", Verdict::Auto)]);
    let s = session(
        &root.path().join("state"),
        &k,
        vec![installed(&dir)],
        Duration::from_secs(20),
    )
    .await;
    let d = k
        .decide(&s.runtime.ctx(), "github:acme/app#contents=read")
        .await;
    assert_eq!(d.verdict, Verdict::Deny, "{d:?}");
    assert!(
        d.reason
            .as_deref()
            .unwrap()
            .contains("crashed (exit status 9)"),
        "{d:?}"
    );
    s.close().await;
}
