//! A fixture effect kind: a file under the `resources` root, named by the fiber record.

#![allow(
    dead_code,
    reason = "each test file that includes this module uses some of it"
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cylinder_core::{Compensation, EffectKind, Journal, Name, Roots, Store};
use serde::{Deserialize, Serialize};

/// Creates `<resources>/<fiber record name>/<item>`; the compensator deletes it.
pub struct FileKind;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilePayload {
    pub item: Name,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileHandle {
    pub token: String,
}

impl EffectKind for FileKind {
    const KIND: &'static str = "test.file";
    const VERSION: u32 = 2;
    type Payload = FilePayload;
    type Handle = FileHandle;

    fn upgrade(from: u32, payload: serde_json::Value) -> Result<serde_json::Value, String> {
        // Version 1 called the field `name`.
        match from {
            1 => Ok(serde_json::json!({ "item": payload["name"] })),
            _ => Err(format!("no upgrade from {from}")),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct GrantLike {
    pub name: Name,
}

pub fn target(roots: &Roots, record: &serde_json::Value, item: &Name) -> PathBuf {
    let rec: GrantLike = serde_json::from_value(record.clone()).expect("fiber record");
    roots
        .join("resources", &rec.name)
        .expect("root")
        .join(item.as_str())
}

pub fn roots(dir: &Path) -> Roots {
    Roots::new().with("resources", dir.join("resources"))
}

/// Registers the file compensator; counts calls and records the handles it saw.
pub fn register(
    journal: &Journal,
    calls: Arc<AtomicUsize>,
    handles: Arc<std::sync::Mutex<Vec<Option<String>>>>,
) {
    journal.register::<FileKind, _, _>(move |c: Compensation<FileKind>| {
        let calls = calls.clone();
        let handles = handles.clone();
        async move {
            calls.fetch_add(1, Ordering::SeqCst);
            handles.lock().unwrap().push(c.handle.map(|h| h.token));
            let path = target(&c.roots, &c.fiber.record, &c.payload.item);
            match std::fs::remove_file(&path) {
                Ok(()) => Ok(()),
                // Idempotent: already gone is success.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.into()),
            }
        }
    });
}

/// Issues one file effect: intent, create the file, commit.
pub fn issue_file(journal: &Journal, fiber: &str, roots: &Roots, item: &str) -> PathBuf {
    let cause = cylinder_core::Cause::new("fixture");
    let item = Name::new(item).unwrap();
    let intent = journal
        .intent::<FileKind>(&cause, fiber, "file", &FilePayload { item: item.clone() })
        .unwrap();
    let record = journal.fiber(fiber).unwrap().record;
    let path = target(roots, &record, &item);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "live").unwrap();
    journal
        .commit::<FileKind>(
            &cause,
            intent,
            &FileHandle {
                token: format!("tok-{}", item.as_str()),
            },
        )
        .unwrap();
    path
}

pub fn open(dir: &Path) -> Arc<Journal> {
    let store = Arc::new(Store::open(&dir.join("state.db")).unwrap());
    Arc::new(Journal::new(store, roots(dir)))
}
