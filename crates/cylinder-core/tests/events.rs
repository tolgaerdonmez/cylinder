//! plugin-runtime: compile-time event dispatch modes.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use cylinder_core::{BoxError, Event, Next, On, PluginSpec, Runtime, mode};

type Log = Arc<Mutex<Vec<String>>>;

struct Changed;
impl Event for Changed {
    const NAME: &'static str = "test/changed";
    type Args = String;
    type Out = ();
    type Mode = mode::Emit;
}

struct Issued;
impl Event for Issued {
    const NAME: &'static str = "test/issued";
    type Args = u32;
    type Out = ();
    type Mode = mode::Parallel;
}

struct Approve;
impl Event for Approve {
    const NAME: &'static str = "test/approve";
    type Args = u32;
    type Out = String;
    type Mode = mode::Serial;
}

struct Pick;
impl Event for Pick {
    const NAME: &'static str = "test/pick";
    type Args = u32;
    type Out = String;
    type Mode = mode::Bail;
}

struct Decide;
impl Event for Decide {
    const NAME: &'static str = "test/decide";
    type Args = String;
    type Out = String;
    type Mode = mode::Waterfall;
}

#[tokio::test]
async fn waterfall_short_circuit_and_delegation() {
    let rt = Runtime::new();
    let ctx = rt.ctx();
    let inner_ran = Arc::new(Mutex::new(false));
    // L1 delegates and transforms the result.
    ctx.on_waterfall::<Decide, _, _>(
        On::default(),
        |args: String, next: Next<Decide>| async move {
            let out = next(format!("{args}+l1")).await?;
            Ok(format!("l1({out})"))
        },
    );
    // L2 short-circuits.
    ctx.on_waterfall::<Decide, _, _>(On::default(), |args: String, _next| async move {
        Ok(format!("l2[{args}]"))
    });
    let ran = inner_ran.clone();
    let out = ctx
        .waterfall::<Decide, _, _>("x".to_owned(), move |a| async move {
            *ran.lock().unwrap() = true;
            Ok(format!("inner {a}"))
        })
        .await
        .unwrap();
    assert_eq!(out, "l1(l2[x+l1])");
    assert!(!*inner_ran.lock().unwrap());
}

#[tokio::test]
async fn waterfall_reaches_inner_and_prepend_runs_first() {
    let rt = Runtime::new();
    let ctx = rt.ctx();
    ctx.on_waterfall::<Decide, _, _>(On::default(), |a: String, next: Next<Decide>| async move {
        next(format!("{a}>late")).await
    });
    ctx.on_waterfall::<Decide, _, _>(On::first(), |a: String, next: Next<Decide>| async move {
        next(format!("{a}>early")).await
    });
    let out = ctx
        .waterfall::<Decide, _, _>("x".to_owned(), |a| async move { Ok(a) })
        .await
        .unwrap();
    assert_eq!(out, "x>early>late");
}

#[tokio::test]
async fn waterfall_error_propagates() {
    let rt = Runtime::new();
    let ctx = rt.ctx();
    ctx.on_waterfall::<Decide, _, _>(On::default(), |_: String, _| async move {
        Err::<String, BoxError>("listener broke".into())
    });
    let err = ctx
        .waterfall::<Decide, _, _>("x".to_owned(), |a| async move { Ok(a) })
        .await
        .unwrap_err();
    assert!(err.to_string().contains("listener broke"));
}

#[tokio::test]
async fn serial_and_bail_stop_at_the_first_result() {
    let rt = Runtime::new();
    let ctx = rt.ctx();
    let log = Log::default();
    for (i, answer) in [None, Some("second"), Some("third")]
        .into_iter()
        .enumerate()
    {
        let l = log.clone();
        ctx.on_serial::<Approve, _, _>(On::default(), move |_| {
            let l = l.clone();
            async move {
                l.lock().unwrap().push(format!("serial {i}"));
                Ok(answer.map(str::to_owned))
            }
        });
        let l = log.clone();
        ctx.on_bail::<Pick, _>(On::default(), move |_| {
            l.lock().unwrap().push(format!("bail {i}"));
            Ok(answer.map(str::to_owned))
        });
    }
    assert_eq!(
        ctx.serial::<Approve>(1).await.unwrap().as_deref(),
        Some("second")
    );
    assert_eq!(ctx.bail::<Pick>(&1).unwrap().as_deref(), Some("second"));
    assert_eq!(
        *log.lock().unwrap(),
        ["serial 0", "serial 1", "bail 0", "bail 1"]
    );
}

#[tokio::test]
async fn serial_with_no_result_returns_none() {
    let rt = Runtime::new();
    assert_eq!(rt.ctx().serial::<Approve>(1).await.unwrap(), None);
    assert_eq!(rt.ctx().bail::<Pick>(&1).unwrap(), None);
}

#[tokio::test]
async fn emit_isolates_errors() {
    let rt = Runtime::new();
    let ctx = rt.ctx();
    let log = Log::default();
    ctx.on_emit::<Changed, _>(On::default(), |_| Err("first failed".into()));
    let l = log.clone();
    ctx.on_emit::<Changed, _>(On::default(), move |a: &String| {
        l.lock().unwrap().push(a.clone());
        Ok(())
    });
    ctx.emit::<Changed>(&"hello".to_owned());
    assert_eq!(*log.lock().unwrap(), ["hello"]);
    let failures = rt.diagnostics().emit_failures;
    assert_eq!(failures.len(), 1);
    assert!(failures[0].contains("test/changed") && failures[0].contains("first failed"));
}

#[tokio::test]
async fn parallel_runs_concurrently_and_propagates_errors() {
    let rt = Runtime::new();
    let ctx = rt.ctx();
    let log = Log::default();
    for name in ["a", "b"] {
        let l = log.clone();
        ctx.on_parallel::<Issued, _, _>(On::default(), move |_| {
            let l = l.clone();
            async move {
                l.lock().unwrap().push(format!("{name} start"));
                tokio::time::sleep(Duration::from_millis(10)).await;
                l.lock().unwrap().push(format!("{name} end"));
                Ok(())
            }
        });
    }
    ctx.parallel::<Issued>(7).await.unwrap();
    let log = log.lock().unwrap().clone();
    // Both started before either finished.
    assert_eq!(&log[..2], ["a start", "b start"]);
    ctx.on_parallel::<Issued, _, _>(On::default(), |_| async { Err("nope".into()) });
    assert!(
        ctx.parallel::<Issued>(7)
            .await
            .unwrap_err()
            .to_string()
            .contains("nope")
    );
}

#[tokio::test]
async fn dispatch_uses_a_snapshot() {
    let rt = Runtime::new();
    let ctx = rt.ctx();
    let log = Log::default();
    let (c, l) = (ctx.clone(), log.clone());
    ctx.on_bail::<Pick, _>(On::default(), move |_| {
        l.lock().unwrap().push("first".to_owned());
        let l2 = l.clone();
        // Registered during dispatch: must not run in this dispatch.
        c.on_bail::<Pick, _>(On::default(), move |_| {
            l2.lock().unwrap().push("added".to_owned());
            Ok(None)
        });
        Ok(None)
    });
    ctx.bail::<Pick>(&0).unwrap();
    assert_eq!(*log.lock().unwrap(), ["first"]);
    ctx.bail::<Pick>(&0).unwrap();
    assert_eq!(
        log.lock().unwrap().iter().filter(|s| *s == "added").count(),
        1
    );
}

#[tokio::test]
async fn listeners_are_removed_when_their_plugin_unloads() {
    let rt = Runtime::new();
    let h = rt
        .ctx()
        .load(PluginSpec::new("l", |ctx| async move {
            ctx.on_bail::<Pick, _>(On::default(), |_| Ok(Some("from plugin".to_owned())));
            Ok(())
        }))
        .await;
    assert_eq!(
        rt.ctx().bail::<Pick>(&0).unwrap().as_deref(),
        Some("from plugin")
    );
    h.dispose().await;
    assert_eq!(rt.ctx().bail::<Pick>(&0).unwrap(), None);
}
