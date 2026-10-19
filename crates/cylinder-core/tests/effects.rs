//! plugin-runtime: reversible in-memory effects.

use std::sync::{Arc, Mutex};

use cylinder_core::{Disposer, PluginSpec, Runtime};

type Log = Arc<Mutex<Vec<String>>>;

fn recorder(log: &Log, name: &'static str) -> Disposer {
    let log = log.clone();
    Disposer::new(move || async move {
        log.lock().unwrap().push(format!("{name} start"));
        tokio::task::yield_now().await;
        log.lock().unwrap().push(format!("{name} end"));
        Ok(())
    })
}

#[tokio::test]
async fn reverse_order_one_at_a_time() {
    let rt = Runtime::new();
    let log = Log::default();
    let l = log.clone();
    let h = rt
        .ctx()
        .load(PluginSpec::new("p", move |ctx| {
            let log = l.clone();
            async move {
                for name in ["e1", "e2", "e3"] {
                    ctx.effect(name, async { Ok(recorder(&log, name)) }).await?;
                }
                Ok(())
            }
        }))
        .await;
    assert_eq!(
        rt.diagnostics().fiber("p").unwrap().effects,
        ["e1", "e2", "e3"]
    );
    h.dispose().await;
    assert_eq!(
        *log.lock().unwrap(),
        [
            "e3 start", "e3 end", "e2 start", "e2 end", "e1 start", "e1 end"
        ]
    );
}

#[tokio::test]
async fn failure_and_panic_are_contained() {
    let rt = Runtime::new();
    let log = Log::default();
    let l = log.clone();
    let h = rt
        .ctx()
        .load(PluginSpec::new("p", move |ctx| {
            let log = l.clone();
            async move {
                ctx.add_disposer("e1", recorder(&log, "e1"));
                ctx.add_disposer("e2", Disposer::sync(|| Err("e2 failed".into())));
                ctx.add_disposer("e3", Disposer::sync(|| panic!("e3 panicked")));
                Ok(())
            }
        }))
        .await;
    h.dispose().await;
    assert_eq!(*log.lock().unwrap(), ["e1 start", "e1 end"]);
    let failures = rt.diagnostics().fiber("p").unwrap().failures.clone();
    assert_eq!(failures.len(), 2, "{failures:?}");
    assert!(failures[0].contains("e3") && failures[0].contains("panicked"));
    assert!(failures[1].contains("e2 failed"));
}

#[tokio::test]
async fn disposal_runs_once() {
    let rt = Runtime::new();
    let count = Arc::new(Mutex::new(0));
    let c = count.clone();
    let h = rt
        .ctx()
        .load(PluginSpec::new("p", move |ctx| {
            let c = c.clone();
            async move {
                ctx.add_disposer(
                    "count",
                    Disposer::sync(move || {
                        *c.lock().unwrap() += 1;
                        Ok(())
                    }),
                );
                Ok(())
            }
        }))
        .await;
    h.dispose().await;
    h.dispose().await;
    rt.dispose().await;
    assert_eq!(*count.lock().unwrap(), 1);
}
