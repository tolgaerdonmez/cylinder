//! audit-log: in-transaction, attributed, append-only hash chain.

mod common;

use cylinder_core::audit::{records, verify};
use cylinder_core::{Cause, Name, PluginSpec, Runtime};

use common::{FileKind, FilePayload};

fn count(journal: &cylinder_core::Journal, table: &str) -> i64 {
    journal
        .store()
        .raw()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

#[test]
fn audit_failure_fails_the_operation() {
    let dir = tempfile::tempdir().unwrap();
    let journal = common::open(dir.path());
    let cause = Cause::new("t");
    let fiber = journal
        .open_fiber(&cause, "grant", &serde_json::json!({"name": "g"}), None)
        .unwrap();
    journal
        .store()
        .raw()
        .execute_batch(
            "CREATE TRIGGER audit_fails BEFORE INSERT ON audit
             BEGIN SELECT RAISE(ABORT, 'audit sink unavailable'); END;",
        )
        .unwrap();
    let effects_before = count(&journal, "effects");
    let err = journal
        .intent::<FileKind>(
            &cause,
            &fiber,
            "f",
            &FilePayload {
                item: Name::new("a").unwrap(),
            },
        )
        .unwrap_err();
    assert!(err.to_string().contains("audit sink unavailable"), "{err}");
    assert_eq!(
        count(&journal, "effects"),
        effects_before,
        "no intent row may remain"
    );
}

#[test]
fn full_disk_fails_the_operation() {
    let dir = tempfile::tempdir().unwrap();
    let journal = common::open(dir.path());
    let cause = Cause::new("t");
    let fiber = journal
        .open_fiber(&cause, "grant", &serde_json::json!({"name": "g"}), None)
        .unwrap();
    let (effects, audits) = (count(&journal, "effects"), count(&journal, "audit"));
    {
        let conn = journal.store().raw();
        let pages: i64 = conn
            .query_row("PRAGMA page_count", [], |r| r.get(0))
            .unwrap();
        conn.pragma_update(None, "max_page_count", pages).unwrap();
    }
    // A label big enough to need new pages.
    let label = "x".repeat(64 * 1024);
    let err = journal
        .intent::<FileKind>(
            &cause,
            &fiber,
            &label,
            &FilePayload {
                item: Name::new("a").unwrap(),
            },
        )
        .unwrap_err();
    assert!(err.to_string().to_lowercase().contains("full"), "{err}");
    assert_eq!(count(&journal, "effects"), effects);
    assert_eq!(count(&journal, "audit"), audits);
}

#[tokio::test]
async fn record_names_the_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let journal = common::open(dir.path());
    let rt = Runtime::new();
    let j = journal.clone();
    rt.ctx()
        .load(PluginSpec::new("alpha", move |ctx| {
            let j = j.clone();
            async move {
                j.open_fiber(
                    &Cause::from(&ctx),
                    "grant",
                    &serde_json::json!({"name": "g"}),
                    None,
                )?;
                Ok(())
            }
        }))
        .await
        .ready()
        .unwrap();
    let recs = records(journal.store()).unwrap();
    let open = recs
        .iter()
        .find(|r| r.action == "journal.fiber.open")
        .unwrap();
    assert_eq!(open.plugin, "alpha");
}

#[test]
fn tamper_breaks_the_chain() {
    let dir = tempfile::tempdir().unwrap();
    let journal = common::open(dir.path());
    let cause = Cause::new("t");
    for i in 0..3 {
        journal
            .open_fiber(
                &cause,
                "grant",
                &serde_json::json!({"name": format!("g{i}")}),
                None,
            )
            .unwrap();
    }
    assert_eq!(verify(journal.store()).unwrap(), Ok(3));
    {
        let conn = journal.store().raw();
        conn.execute_batch("DROP TRIGGER audit_no_update").unwrap();
        conn.execute(
            "UPDATE audit SET data = '{\"kind\":\"forged\"}' WHERE seq = 2",
            [],
        )
        .unwrap();
    }
    let broken = verify(journal.store()).unwrap().unwrap_err();
    assert_eq!(broken.seq, 2);
    assert!(journal.report().unwrap().audit_break.is_some());
}

#[test]
fn update_and_delete_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let journal = common::open(dir.path());
    journal
        .open_fiber(
            &Cause::new("t"),
            "grant",
            &serde_json::json!({"name": "g"}),
            None,
        )
        .unwrap();
    let conn = journal.store().raw();
    let update = conn
        .execute("UPDATE audit SET plugin = 'x'", [])
        .unwrap_err();
    assert!(update.to_string().contains("append-only"), "{update}");
    let delete = conn.execute("DELETE FROM audit", []).unwrap_err();
    assert!(delete.to_string().contains("append-only"), "{delete}");
}
